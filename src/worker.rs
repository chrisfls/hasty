//! The one thread that records, transcribes and pastes. Owns the model.

use std::borrow::Cow;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::audio::{self, Mic};
use crate::config::Config;
use crate::engine::{self, Engine};
use crate::hotkey::{Action, KeyEvent, RECORDING};
use crate::overlay::{self, State};
use crate::{history, log, mute, output, postprocess, sound};

/// Set when hasty quits: the worker drops the model and the microphone and
/// returns. Metal asserts at exit while a model is still loaded.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn stop(tx: &std::sync::mpsc::Sender<Msg>) {
    STOP.store(true, std::sync::atomic::Ordering::SeqCst);
    // Wakes the worker up.
    let _ = tx.send(Msg::UnloadNow);
}

fn stopping() -> bool {
    STOP.load(std::sync::atomic::Ordering::SeqCst)
}

/// Stops the work on the current take from any thread: a running
/// transcription ends early, a post-processing command is killed, and
/// nothing is pasted. While recording, the Cancel event does the rest.
pub fn abort() {
    engine::cancel_token().cancel();
    if matches!(overlay::state(), State::Transcribing | State::PostProcessing | State::LoadingModel) {
        overlay::set(State::Hidden);
    }
}

pub fn aborted() -> bool {
    engine::cancel_token().is_cancelled()
}

pub enum Msg {
    Key(KeyEvent),
    Reload(Config),
    UnloadNow,
}

struct Active {
    action: Action,
    since: Instant,
    /// Tapped: keeps recording until the next press.
    latched: bool,
}

/// What a key event asks of the recording.
enum Step {
    Nothing,
    Start(Action, Instant, bool),
    Finish,
    Cancel,
}

fn step(cfg: &Config, active: &mut Option<Active>, ev: KeyEvent) -> Step {
    match (ev, active.as_mut()) {
        (KeyEvent::Cancel, Some(_)) => Step::Cancel,
        (KeyEvent::Cancel, None) => Step::Nothing,
        (KeyEvent::Down(action, at), None) => Step::Start(action, at, cfg.hotkeys.mode == "toggle"),
        (KeyEvent::Down(..), Some(a)) if a.latched => Step::Finish,
        (KeyEvent::Down(..), Some(_)) => Step::Nothing,
        (KeyEvent::Toggle(action, at), None) => Step::Start(action, at, true),
        (KeyEvent::Toggle(..), Some(_)) => Step::Finish,
        (KeyEvent::Up(..), None) => Step::Nothing,
        (KeyEvent::Up(at), Some(a)) => {
            if a.latched {
                return Step::Nothing;
            }
            let held = at.duration_since(a.since).as_millis() as u64;
            if cfg.hotkeys.mode == "hold" || held >= cfg.hotkeys.hold_threshold_ms {
                Step::Finish
            } else {
                a.latched = true;
                Step::Nothing
            }
        }
    }
}

pub fn run(mut cfg: Config, rx: Receiver<Msg>) {
    let mut engine = Engine::new();
    let mut active: Option<Active> = None;
    // Open only while recording, unless audio.always_on.
    let mut mic: Option<Mic> = None;
    sync_mic(&cfg, &mut mic, false);
    let mut last_take = Instant::now();
    loop {
        if stopping() {
            engine.unload();
            return;
        }
        let msg = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => {
                if active.is_none() && mic.is_some() && !cfg.audio.always_on && last_take.elapsed() >= KEEP_OPEN {
                    mic = None;
                }
                let idle = cfg.unload_after_secs();
                if idle.is_some_and(|i| active.is_none() && engine.is_loaded() && engine.last_used.elapsed().as_secs() >= i) {
                    engine.unload();
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let ev = match msg {
            Msg::Reload(c) => {
                reload(&mut cfg, c, &mut engine);
                if active.is_none() {
                    sync_mic(&cfg, &mut mic, false);
                }
                continue;
            }
            Msg::UnloadNow => {
                engine.unload();
                continue;
            }
            Msg::Key(ev) => ev,
        };
        crate::debug!("shortcut event: {ev:?}");
        match step(&cfg, &mut active, ev) {
            Step::Nothing => {}
            Step::Cancel => {
                active = None;
                cancel(&cfg, &mut mic);
                last_take = Instant::now();
            }
            Step::Finish => {
                let a = active.take().unwrap();
                finish(&settings_for(&cfg, a.action), &mut engine, &mut mic, a, None);
                crate::util::trim_freed_memory();
                last_take = Instant::now();
                drain_keys(&rx, &mut cfg, &mut engine);
            }
            Step::Start(action, at, latched) => {
                active = start(&settings_for(&cfg, action), &mut engine, &mut mic, action, at, latched);
                crate::tray::set_busy(active.is_some());
                if active.is_some() && action != Action::Translate && engine.streams() {
                    // Streaming models transcribe while the user speaks.
                    match record_live(&mut cfg, &mut engine, &mic, &rx, &mut active) {
                        Live::Cancelled => cancel(&cfg, &mut mic),
                        Live::Finished(a, streamed) => {
                            finish(&cfg, &mut engine, &mut mic, a, streamed);
                            crate::util::trim_freed_memory();
                            drain_keys(&rx, &mut cfg, &mut engine);
                        }
                    }
                    active = None;
                    last_take = Instant::now();
                }
            }
        }
        if active.is_none() {
            crate::tray::set_busy(false);
        }
    }
}

/// The settings a take of `action` runs with.
fn settings_for(cfg: &Config, action: Action) -> Cow<'_, Config> {
    match action {
        Action::Translate => Cow::Owned(cfg.translating()),
        _ => Cow::Borrowed(cfg),
    }
}

fn reload(cfg: &mut Config, c: Config, engine: &mut Engine) {
    let engine_changed = c.engine != cfg.engine;
    *cfg = c;
    overlay::set_position(cfg.feedback.overlay_position == "bottom");
    if engine_changed {
        engine.unload();
    }
}

enum Live {
    Cancelled,
    /// The take, and the streamed transcript (None when the stream failed,
    /// so the take is transcribed whole instead).
    Finished(Active, Option<String>),
}

/// Records with a live stream open, feeding it every 100 ms and showing its
/// text in the overlay, until a key finishes or cancels the take.
fn record_live(cfg: &mut Config, engine: &mut Engine, mic: &Option<Mic>, rx: &Receiver<Msg>, active: &mut Option<Active>) -> Live {
    let Some(m) = mic.as_ref() else { return Live::Cancelled };
    let live_text = overlay_on(cfg) && cfg.feedback.overlay_style == "live";
    let mut pending: Option<Config> = None;
    let current = cfg.clone();
    let r = engine.with_stream(&current, |stream, language, info| {
        let mut pos = 0;
        let mut ok = true;
        let mut feed = |last: bool, ok: &mut bool| {
            let (chunk, next) = m.since(pos, last);
            pos = next;
            if *ok && !chunk.is_empty() {
                match stream.feed(&chunk) {
                    Ok(_) if live_text => overlay::set_text(&stream.text().display()),
                    Ok(_) => {}
                    Err(e) => {
                        log!("live transcription stopped: {e}");
                        *ok = false;
                    }
                }
            }
        };
        let finished = loop {
            if stopping() {
                break false;
            }
            let ev = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Msg::Key(ev)) => ev,
                Ok(Msg::Reload(c)) => {
                    pending = Some(c);
                    continue;
                }
                Ok(Msg::UnloadNow) => continue,
                Err(RecvTimeoutError::Timeout) => {
                    feed(false, &mut ok);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break false,
            };
            match step(&current, active, ev) {
                Step::Finish => break true,
                Step::Cancel => break false,
                _ => {}
            }
        };
        if !finished {
            return None;
        }
        if current.audio.extra_buffer_ms > 0 {
            std::thread::sleep(Duration::from_millis(current.audio.extra_buffer_ms));
        }
        feed(true, &mut ok);
        if ok {
            if let Err(e) = stream.finalize() {
                log!("live transcription failed at the end: {e}");
                ok = false;
            }
        }
        // Nothing heard live: the whole take gets a second try, as in Handy.
        Some(ok.then(|| engine::finish_text(&current, &stream.text().display(), language, info)).filter(|t| !t.is_empty()))
    });
    if let Some(c) = pending {
        reload(cfg, c, engine);
    }
    let a = active.take();
    match (r, a) {
        (Ok(Some(text)), Some(a)) => Live::Finished(a, text),
        (Ok(None), _) => Live::Cancelled,
        (Err(e), Some(a)) => {
            log!("cannot stream: {e}");
            Live::Finished(a, None)
        }
        (_, None) => Live::Cancelled,
    }
}

fn notice(cfg: &Config, title: &str) {
    log!("{title}");
    if cfg.feedback.overlay_position != "none" {
        overlay::notice(title);
    }
}

/// Opens the mic, plays the cue and starts a take. None when it cannot record.
fn start(cfg: &Config, engine: &mut Engine, mic: &mut Option<Mic>, action: Action, at: Instant, latched: bool) -> Option<Active> {
    if action == Action::PostProcess && !cfg.post_process.enabled {
        return None;
    }
    if cfg.engine.model.is_empty() || !cfg.model_path().exists() {
        notice(cfg, "No Model Selected");
        return None;
    }
    sync_mic(cfg, mic, true);
    let Some(m) = mic.as_ref() else {
        notice(cfg, "No Microphone Found");
        return None;
    };
    engine::cancel_token().reset();
    // Before the cue and its pause, so the first words are not lost.
    m.arm();
    if cfg.audio.airpods_mode {
        m.hold_headset();
    }
    RECORDING.store(true, Ordering::Relaxed);
    if cfg.feedback.sounds {
        sound::start(&cfg.feedback, &cfg.audio.output_device);
    }
    if cfg.audio.mute_while_recording {
        // Let the start cue play first.
        std::thread::sleep(Duration::from_millis(if cfg.feedback.sounds { 250 } else { 0 }));
        mute::mute();
    }
    if overlay_on(cfg) {
        overlay::set(State::Recording);
    }
    // Load while the user speaks.
    let failed = match engine.load(cfg) {
        Err(e) => {
            log!("{e}");
            Some("Failed to Load Model")
        }
        Ok(()) if action == Action::Translate && !engine.info().is_some_and(|i| i.translate) => Some("This Model Can't Translate"),
        Ok(()) => None,
    };
    if let Some(why) = failed {
        drop(m.take());
        RECORDING.store(false, Ordering::Relaxed);
        if cfg.audio.mute_while_recording {
            mute::restore();
        }
        notice(cfg, why);
        return None;
    }
    Some(Active { action, since: at, latched })
}

fn overlay_on(cfg: &Config) -> bool {
    cfg.feedback.overlay_position != "none" && cfg.feedback.overlay_style != "none"
}

const KEEP_OPEN: Duration = Duration::from_secs(30);

/// Opens the mic when needed (recording, or always_on) and closes it otherwise.
/// With keep_open, a mic left open after a take stays until the idle tick
/// closes it.
fn sync_mic(cfg: &Config, mic: &mut Option<Mic>, recording: bool) {
    let want = recording || cfg.audio.always_on || (cfg.audio.keep_open && mic.is_some());
    let device = audio::wanted_device(&cfg.audio);
    if mic.as_ref().is_some_and(|m| m.failed() || m.device != device || m.channel != cfg.audio.channel) {
        *mic = None;
    }
    if want && mic.is_none() {
        match audio::open(&device, cfg.audio.channel) {
            Ok(m) => *mic = Some(m),
            Err(e) => log!("cannot open microphone: {e}"),
        }
    } else if !want {
        *mic = None;
    }
}

/// The microphone stopped: unmutes and plays the cue.
fn stopped(cfg: &Config) {
    if cfg.audio.mute_while_recording {
        mute::restore();
    }
    if cfg.feedback.sounds {
        sound::stop(&cfg.feedback, &cfg.audio.output_device);
    }
}

fn cancel(cfg: &Config, mic: &mut Option<Mic>) {
    if let Some(m) = mic.as_ref() {
        drop(m.take());
    }
    RECORDING.store(false, Ordering::Relaxed);
    stopped(cfg);
    overlay::set(State::Hidden);
    sync_mic(cfg, mic, false);
    log!("recording cancelled");
}

/// Turns the take into pasted text. The cancel key works until it is done.
fn finish(cfg: &Config, engine: &mut Engine, mic: &mut Option<Mic>, a: Active, streamed: Option<String>) {
    transcribe_and_paste(cfg, engine, mic, a, streamed);
    RECORDING.store(false, Ordering::Relaxed);
    if aborted() {
        overlay::set(State::Hidden);
        log!("transcription cancelled");
    }
    if cfg.unload_after_secs() == Some(0) {
        engine.unload();
    }
}

/// Transcribes the take (unless the stream already did), post-processes it
/// when asked, and pastes it. Failures show Handy's notices.
fn transcribe_and_paste(cfg: &Config, engine: &mut Engine, mic: &mut Option<Mic>, a: Active, streamed: Option<String>) {
    if streamed.is_none() && cfg.audio.extra_buffer_ms > 0 {
        std::thread::sleep(Duration::from_millis(cfg.audio.extra_buffer_ms));
    }
    let pcm = mic.as_ref().map(|m| m.take()).unwrap_or_default();
    sync_mic(cfg, mic, false);
    stopped(cfg);
    crate::debug!("take: {:.2}s, streamed: {}, post-process: {:?}", pcm.len() as f32 / engine::SAMPLE_RATE as f32, streamed.is_some(), a.action);
    let show = overlay_on(cfg);
    let post = a.action == Action::PostProcess && cfg.post_process.enabled;
    let raw = match streamed {
        Some(t) => Ok(t),
        None => {
            if !engine.is_loaded() && show {
                overlay::set(State::LoadingModel);
            }
            match engine.load(cfg) {
                Err(e) => {
                    log!("{e}");
                    history::push(&cfg.history, "", &pcm, a.action);
                    notice(cfg, "Failed to Load Model");
                    return;
                }
                Ok(()) => {
                    if show {
                        overlay::set(State::Transcribing);
                    }
                    engine.transcribe(cfg, &pcm)
                }
            }
        }
    };
    if aborted() {
        return;
    }
    let mut out = match raw {
        Ok(t) => t,
        Err(e) => {
            log!("transcription failed: {e}");
            // Kept without text, so it can be retried from the history.
            history::push(&cfg.history, "", &pcm, a.action);
            notice(cfg, "Transcription Failed");
            return;
        }
    };
    if out.trim().is_empty() {
        overlay::set(State::Hidden);
        if !pcm.is_empty() && pcm.iter().all(|s| *s == 0.0) {
            notice(cfg, "Microphone Is Silent");
        }
        return;
    }
    let mut unprocessed = false;
    if post {
        if show {
            overlay::set(State::PostProcessing);
        }
        match postprocess::run(cfg, &out) {
            Ok(t) => out = t,
            Err(_) => unprocessed = true,
        }
        if aborted() {
            return;
        }
    }
    overlay::set(State::Hidden);
    history::push(&cfg.history, &out, &pcm, a.action);
    let out = postprocess::hook(&out);
    match output::deliver(cfg, &out) {
        Err(e) if e == output::ELEVATED => notice(cfg, "Can't Paste into Admin Apps"),
        Err(e) => {
            log!("paste failed: {e}");
            notice(cfg, "Failed to Paste Text");
        }
        Ok(()) if unprocessed => notice(cfg, "Pasted Without Post-Processing"),
        Ok(()) => {}
    }
}

/// Key presses made while transcribing are dropped, so a press during a
/// long transcription does not start a stray recording afterwards.
fn drain_keys(rx: &Receiver<Msg>, cfg: &mut Config, engine: &mut Engine) {
    while let Ok(m) = rx.try_recv() {
        if let Msg::Reload(c) = m {
            reload(cfg, c, engine);
        }
    }
}
