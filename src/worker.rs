//! Takes: a recorder thread turns shortcut events into recordings, and a
//! transcriber thread turns those into pasted text, one at a time and in
//! order. The next take can start while the last one is still transcribed.

use std::borrow::Cow;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::{self, Mic};
use crate::config::Config;
use crate::engine::{Output, SAMPLE_RATE};
use crate::hotkey::{Action, KeyEvent, RECORDING};
use crate::overlay::{self, State};
use crate::tray::Doing;
use crate::remote::{Error, Event, Remote};
use crate::notice::{self, Notice};
use crate::{history, log, mute, output, postprocess, sound};

/// Set on quit: the recorder ends at its next message.
static STOP: AtomicBool = AtomicBool::new(false);
/// A take is being recorded.
static LIVE: AtomicBool = AtomicBool::new(false);
/// Takes recorded but not yet pasted.
static WAITING: AtomicUsize = AtomicUsize::new(0);
/// The user holds a shortcut with modifiers, which would mix into a paste.
static HELD_MODIFIERS: AtomicBool = AtomicBool::new(false);
/// The cancel flag of the take being transcribed.
static CURRENT: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

/// How often a recording hands its new audio to the engine.
const FEED_EVERY: Duration = Duration::from_millis(100);
/// A press this soon after a release, or after the last press, is a bouncing
/// switch, as foot pedals have.
const BOUNCE: Duration = Duration::from_millis(30);
/// A take with no words shorter than this was an accidental press.
const WORTH_KEEPING: usize = SAMPLE_RATE;

/// How long quitting waits for the text under way.
pub const LAST_PASTE: Duration = Duration::from_secs(3);

pub fn stop(tx: &Sender<Msg>) {
    STOP.store(true, Ordering::SeqCst);
    // Wakes the recorder up.
    let _ = tx.send(Msg::UnloadNow);
}

fn stopping() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// Whether the take being transcribed was cancelled.
pub fn aborted() -> bool {
    CURRENT.lock().unwrap().as_ref().is_some_and(|c| c.load(Ordering::SeqCst))
}

pub enum Msg {
    Key(KeyEvent),
    Reload(Config),
    UnloadNow,
    /// From the transcriber: take n cannot go on, so stop recording it.
    Refused(usize),
}

struct Active {
    action: Action,
    since: Instant,
    /// Tapped: keeps recording until the next press.
    latched: bool,
}

/// The recording side of the take under way.
struct Recording {
    n: usize,
    audio: Sender<Audio>,
    cancelled: Arc<AtomicBool>,
    /// What was recorded, 16 kHz.
    pcm: Vec<f32>,
    /// The settings it started with.
    cfg: Config,
    action: Action,
    /// Since when it waits for the first sound; None once it came.
    waiting: Option<Instant>,
    /// When the start cue has played, to mute the speakers.
    mute_at: Option<Instant>,
}

impl Recording {
    /// The pill and the cue say "speak now", so they wait for the first
    /// sound, as in Handy.
    fn look(&mut self, m: &Mic) {
        let late = |t: Instant| t.elapsed() >= MIC_READY;
        if let Some(t) = self.waiting.take_if(|t| m.hears() || late(*t)) {
            crate::debug!("the microphone was ready after {} ms", t.elapsed().as_millis());
            if overlay_on(&self.cfg) {
                overlay::ready();
            }
            let f = &self.cfg.feedback;
            let cue = if f.sounds { sound::start(f, &self.cfg.audio.output_device) } else { Duration::ZERO };
            self.mute_at = self.cfg.audio.mute_while_recording.then(|| Instant::now() + cue);
        }
        if self.mute_at.take_if(|t| *t <= Instant::now()).is_some() {
            mute::mute();
        }
    }

    /// When to look again.
    fn wait(&self) -> Duration {
        let next = if self.waiting.is_some() { Duration::from_millis(5) } else { FEED_EVERY };
        self.mute_at.map_or(next, |t| next.min(t.saturating_duration_since(Instant::now())))
    }

    /// The microphone stopped: unmutes, and plays the cue if there was one at
    /// the start.
    fn stopped(cfg: &Config, heard: bool) {
        if cfg.audio.mute_while_recording {
            mute::restore();
        }
        if cfg.feedback.sounds && heard {
            sound::stop(&cfg.feedback, &cfg.audio.output_device);
        }
    }
}

enum Audio {
    Chunk(Vec<f32>),
    End(Recorded),
}

/// A take recorded to its end.
struct Recorded {
    pcm: Vec<f32>,
    /// Its entry in the history, when recordings are kept.
    entry: Option<String>,
}

/// What the recorder asks of the transcriber.
enum Work {
    Take(Job),
    Reload(Box<Config>),
    Unload,
}

struct Job {
    n: usize,
    cfg: Config,
    action: Action,
    audio: Receiver<Audio>,
    cancelled: Arc<AtomicBool>,
}

/// What a key event asks of the recording.
enum Step {
    Nothing,
    Start(Action, Instant, bool),
    Finish,
    /// Drops the recording.
    Cancel,
    /// Drops the takes that are not pasted yet.
    CancelWork,
}

fn step(cfg: &Config, active: &mut Option<Active>, ev: KeyEvent) -> Step {
    match (ev, active.as_mut()) {
        (KeyEvent::Cancel, Some(_)) => Step::Cancel,
        (KeyEvent::Cancel, None) => Step::CancelWork,
        (KeyEvent::Unplugged, Some(_)) => Step::Finish,
        (KeyEvent::Unplugged, None) => Step::Nothing,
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

/// Drops the presses and releases of a bouncing switch.
#[derive(Default)]
struct Bounce {
    pressed: Option<Instant>,
    /// A release waits here until it proves real.
    release: Option<Instant>,
}

impl Bounce {
    fn filter(&mut self, ev: KeyEvent) -> Option<KeyEvent> {
        match ev {
            KeyEvent::Down(_, at) => {
                let near = |t: Option<Instant>| t.is_some_and(|t| at.saturating_duration_since(t) < BOUNCE);
                if near(self.release.take()) || near(self.pressed) {
                    return None;
                }
                self.pressed = Some(at);
                Some(ev)
            }
            KeyEvent::Up(at) => {
                self.release = Some(at);
                None
            }
            ev => Some(ev),
        }
    }

    /// The release that has proven real by `now`.
    /// `next` is the event that already waits behind it.
    fn due(&mut self, now: Instant, next: Option<&Msg>) -> Option<KeyEvent> {
        if let (Some(Msg::Key(KeyEvent::Down(_, at))), Some(t)) = (next, self.release) {
            if at.saturating_duration_since(t) < BOUNCE {
                return None;
            }
        }
        self.release.take_if(|t| now.saturating_duration_since(*t) >= BOUNCE).map(KeyEvent::Up)
    }

    fn wait(&self, now: Instant) -> Option<Duration> {
        self.release.map(|t| BOUNCE.saturating_sub(now.saturating_duration_since(t)))
    }
}

/// Tells the cancel key, the tray and the pill what goes on.
fn sync_state() {
    let live = LIVE.load(Ordering::SeqCst);
    let busy = live || WAITING.load(Ordering::SeqCst) > 0;
    RECORDING.store(live, Ordering::Relaxed);
    crate::tray::set_doing(match (live, busy) {
        (true, _) => Doing::Recording,
        (_, true) => Doing::Transcribing,
        _ => Doing::Nothing,
    });
    if !busy && overlay::state() != State::Notice {
        overlay::set(State::Hidden);
    }
}

/// Shows what the transcriber does, unless a newer take is being recorded.
fn show(cfg: &Config, state: State) {
    if overlay_on(cfg) && !LIVE.load(Ordering::SeqCst) {
        overlay::set(state);
    }
}

pub fn run(mut cfg: Config, tx: Sender<Msg>, rx: Receiver<Msg>) {
    let (work, jobs) = mpsc::channel::<Work>();
    let first = cfg.clone();
    let transcriber = std::thread::Builder::new().name("transcriber".into()).spawn(move || transcriber(first, jobs, tx)).unwrap();
    let mut active: Option<Active> = None;
    let mut rec: Option<Recording> = None;
    let mut bounce = Bounce::default();
    // The cancel flags of the takes the transcriber still has.
    let mut flags: Vec<Arc<AtomicBool>> = Vec::new();
    // Open only while recording, unless audio.always_on.
    let mut mic: Option<Mic> = None;
    let _ = sync_mic(&cfg, &mut mic, false);
    let mut last_take = Instant::now();
    let mut n = 0;
    // Read ahead: opening the microphone can take longer than a bounce.
    let mut next: Option<Msg> = None;
    loop {
        if stopping() {
            // The take goes to the history, to be transcribed another time.
            if let Some(mut r) = rec {
                WAITING.fetch_add(1, Ordering::SeqCst);
                if let Some(m) = &mic {
                    feed(&mut r, m, true);
                }
                if r.cfg.audio.mute_while_recording {
                    mute::restore();
                }
                end(r);
            }
            drop(work);
            let t = Instant::now();
            while !transcriber.is_finished() && t.elapsed() < LAST_PASTE {
                std::thread::sleep(Duration::from_millis(20));
            }
            return;
        }
        let mut wait = rec.as_ref().map_or(Duration::from_secs(5), Recording::wait);
        if let Some(w) = bounce.wait(Instant::now()) {
            wait = wait.min(w);
        }
        let got = next.take().map_or_else(|| rx.recv_timeout(wait), Ok);
        next = rx.try_recv().ok();
        let ev = match got {
            Ok(Msg::Key(ev)) => bounce.filter(ev),
            Ok(Msg::Reload(c)) => {
                overlay::set_position(c.feedback.overlay_position == "bottom");
                let _ = work.send(Work::Reload(Box::new(c.clone())));
                cfg = c;
                if active.is_none() {
                    let _ = sync_mic(&cfg, &mut mic, false);
                }
                None
            }
            Ok(Msg::UnloadNow) => {
                let _ = work.send(Work::Unload);
                None
            }
            Ok(Msg::Refused(take)) => rec.as_ref().is_some_and(|r| r.n == take).then_some(KeyEvent::Cancel),
            Err(RecvTimeoutError::Timeout) => {
                if active.is_none() && mic.is_some() && !cfg.audio.always_on && last_take.elapsed() >= KEEP_OPEN {
                    mic = None;
                }
                None
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if let (Some(r), Some(m)) = (&mut rec, &mic) {
            feed(r, m, false);
            r.look(m);
            // A notice of the take before covers the pill for a while.
            if overlay_on(&r.cfg) && overlay::state() == State::Hidden {
                overlay::set(State::Recording);
            }
        }
        // An unplugged microphone ends the take; what it heard is transcribed.
        let unplugged = rec.is_some() && mic.as_ref().is_some_and(Mic::failed);
        let Some(ev) = ev.or_else(|| bounce.due(Instant::now(), next.as_ref())).or(unplugged.then_some(KeyEvent::Unplugged)) else { continue };
        crate::debug!("shortcut event: {ev:?}");
        match step(&cfg, &mut active, ev) {
            Step::Nothing => {}
            Step::Cancel => {
                active = None;
                if let Some(r) = rec.take() {
                    r.cancelled.store(true, Ordering::SeqCst);
                    if let Some(m) = &mic {
                        m.stop();
                    }
                    LIVE.store(false, Ordering::SeqCst);
                    HELD_MODIFIERS.store(false, Ordering::SeqCst);
                    Recording::stopped(&r.cfg, r.waiting.is_none());
                    let _ = sync_mic(&cfg, &mut mic, false);
                    last_take = Instant::now();
                    log!("recording cancelled");
                }
            }
            Step::CancelWork => flags.iter().for_each(|f| f.store(true, Ordering::SeqCst)),
            Step::Finish => {
                active = None;
                if let Some(mut r) = rec.take() {
                    WAITING.fetch_add(1, Ordering::SeqCst);
                    if r.cfg.audio.extra_buffer_ms > 0 && !unplugged {
                        std::thread::sleep(Duration::from_millis(r.cfg.audio.extra_buffer_ms));
                    }
                    if let Some(m) = &mic {
                        feed(&mut r, m, true);
                        m.stop();
                    }
                    LIVE.store(false, Ordering::SeqCst);
                    HELD_MODIFIERS.store(false, Ordering::SeqCst);
                    show(&r.cfg, State::Transcribing);
                    let (c, heard) = (r.cfg.clone(), r.waiting.is_none());
                    end(r);
                    let _ = sync_mic(&cfg, &mut mic, false);
                    Recording::stopped(&c, heard);
                    if unplugged {
                        failed(&c, "No Microphone Found", "");
                    }
                    last_take = Instant::now();
                }
            }
            Step::Start(action, at, latched) => {
                let c = settings_for(&cfg, action);
                if start(&c, &mut mic, action) {
                    n += 1;
                    let (audio, from) = mpsc::channel();
                    let cancelled = Arc::new(AtomicBool::new(false));
                    flags.retain(|f| Arc::strong_count(f) > 1);
                    flags.push(cancelled.clone());
                    let _ = work.send(Work::Take(Job { n, cfg: c.clone().into_owned(), action, audio: from, cancelled: cancelled.clone() }));
                    rec = Some(Recording { n, audio, cancelled, pcm: Vec::new(), cfg: c.into_owned(), action, waiting: Some(Instant::now()), mute_at: None });
                    active = Some(Active { action, since: at, latched });
                }
            }
        }
        let held = active.as_ref().is_some_and(|a| !a.latched && crate::hotkey::has_modifiers(a.action));
        HELD_MODIFIERS.store(held, Ordering::SeqCst);
        sync_state();
    }
}

/// Hands the transcriber what the microphone heard since the last time.
fn feed(r: &mut Recording, m: &Mic, last: bool) {
    let (chunk, _) = m.since(r.pcm.len(), last);
    if !chunk.is_empty() {
        r.pcm.extend_from_slice(&chunk);
        let _ = r.audio.send(Audio::Chunk(chunk));
    }
}

/// Hands over the whole take. It is in the history first, so that no crash
/// loses it, nor a quit while it waits for the take before.
fn end(r: Recording) {
    let entry = history::begin(&r.cfg.history, &r.pcm, r.action);
    let _ = r.audio.send(Audio::End(Recorded { pcm: r.pcm, entry }));
}

/// The settings a take of `action` runs with.
fn settings_for(cfg: &Config, action: Action) -> Cow<'_, Config> {
    match action {
        Action::Translate => Cow::Owned(cfg.translating()),
        _ => Cow::Borrowed(cfg),
    }
}

/// Says that a take went wrong, now in the pill and later in the tray and the
/// panel. `detail` is what only the code that failed knows.
fn failed(cfg: &Config, title: &str, detail: &str) {
    log!("{title}{}{detail}", if detail.is_empty() { "" } else { ": " });
    notice::keep(Notice { title: title.into(), advice: overlay::advice(title), detail: detail.into() });
    if cfg.feedback.overlay_position != "none" {
        overlay::notice(title);
    }
}

/// The same with no recording to go back to, so with no advice.
fn failed_for_good(cfg: &Config, title: &str, detail: &str) {
    log!("{title}: {detail}; no recording is kept (history.keep_recordings)");
    notice::keep(Notice { title: title.into(), advice: String::new(), detail: detail.into() });
    if cfg.feedback.overlay_position != "none" {
        overlay::notice_only(title);
    }
}

/// Opens the mic and starts recording; false when it cannot.
fn start(cfg: &Config, mic: &mut Option<Mic>, action: Action) -> bool {
    if action == Action::PostProcess && !cfg.post_process.enabled {
        return false;
    }
    if cfg.engine.model.is_empty() || !cfg.model_path().exists() {
        failed(cfg, "No Model Selected", "");
        return false;
    }
    // A pill that is not ready yet answers the shortcut at once: a microphone
    // can take seconds to open.
    LIVE.store(true, Ordering::SeqCst);
    if overlay_on(cfg) {
        overlay::begin();
    }
    sync_state();
    let opened = sync_mic(cfg, mic, true);
    let Some(m) = mic.as_ref() else {
        LIVE.store(false, Ordering::SeqCst);
        match opened {
            Err(audio::OpenError::Denied) => failed(cfg, "Microphone Access Denied", ""),
            _ if !crate::util::microphone_allowed() => failed(cfg, "Microphone Access Denied", ""),
            Err(audio::OpenError::Other(e)) => failed(cfg, "Failed to Start Recording", &e),
            _ => failed(cfg, "No Microphone Found", ""),
        }
        return false;
    };
    m.arm();
    if cfg.audio.airpods_mode {
        m.hold_headset();
    }
    true
}

fn overlay_on(cfg: &Config) -> bool {
    cfg.feedback.overlay_position != "none" && cfg.feedback.overlay_style != "none"
}

/// A model that takes this long to load is worth a word while you speak.
const SLOW_LOAD: Duration = Duration::from_secs(2);
/// How long to wait for a slow microphone before the cue.
const MIC_READY: Duration = Duration::from_secs(3);
const KEEP_OPEN: Duration = Duration::from_secs(30);

/// Opens the mic when needed (recording, or always_on) and closes it otherwise.
/// With keep_open, a mic left open after a take stays until the idle tick
/// closes it.
fn sync_mic(cfg: &Config, mic: &mut Option<Mic>, recording: bool) -> Result<(), audio::OpenError> {
    let want = recording || cfg.audio.always_on || (cfg.audio.keep_open && mic.is_some());
    let device = audio::wanted_device(&cfg.audio);
    if mic.as_ref().is_some_and(|m| m.stale() || m.device != device || m.channel != cfg.audio.channel) {
        *mic = None;
    }
    if want && mic.is_none() {
        match audio::open(&device, cfg.audio.channel) {
            Ok(m) => *mic = Some(m),
            Err(e) => {
                log!("cannot open microphone: {e}");
                return Err(e);
            }
        }
    } else if !want {
        *mic = None;
    }
    Ok(())
}

/// Transcribes the takes, each with its model loaded in an engine process.
/// The dictation and the translation model keep one each, so going from one
/// shortcut to the other loads nothing.
fn transcriber(mut cfg: Config, work: Receiver<Work>, back: Sender<Msg>) {
    let mut engines: Vec<Remote> = Vec::new();
    crate::remote::select(cfg.model_path());
    loop {
        match work.recv_timeout(Duration::from_secs(5)) {
            Ok(Work::Take(job)) => {
                *CURRENT.lock().unwrap() = Some(job.cancelled.clone());
                let used = engine_for(&mut engines, &cfg, &job.cfg);
                let mut recorded = None;
                take(&job, &mut engines[used], &back, &mut recorded);
                *CURRENT.lock().unwrap() = None;
                if job.cancelled.load(Ordering::SeqCst) {
                    log!("take cancelled");
                }
                if cfg.unload_after_secs() == Some(0) {
                    engines.clear();
                }
                if recorded.is_some() {
                    WAITING.fetch_sub(1, Ordering::SeqCst);
                }
                drop(job);
                sync_state();
                crate::util::trim_freed_memory();
            }
            Ok(Work::Reload(c)) => {
                if c.engine != cfg.engine {
                    crate::remote::trust_gpu();
                    engines.clear();
                }
                cfg = *c;
                crate::remote::select(cfg.model_path());
            }
            Ok(Work::Unload) => {
                crate::remote::trust_gpu();
                engines.clear();
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some(idle) = cfg.unload_after_secs() {
                    let had = engines.len();
                    engines.retain(|e| e.last_used.elapsed().as_secs() < idle);
                    if engines.len() < had {
                        crate::remote::trust_gpu();
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The engine for the model of `take`, among those of the shortcuts' models.
fn engine_for(engines: &mut Vec<Remote>, cfg: &Config, take: &Config) -> usize {
    let model = take.model_path();
    let ours = [cfg.model_path(), cfg.translating().model_path()];
    engines.retain(|e| e.model() == model || ours.iter().any(|m| m == e.model()));
    engines.iter().position(|e| e.model() == model).unwrap_or_else(|| {
        engines.push(Remote::new(model));
        engines.len() - 1
    })
}

/// Transcribes a take while it is recorded, post-processes it when asked,
/// and pastes it. Failures show Handy's notices. `recorded` gets the take
/// when it was recorded to its end.
fn take(job: &Job, engine: &mut Remote, back: &Sender<Msg>, recorded: &mut Option<Recorded>) {
    let (cfg, gone) = (&job.cfg, || job.cancelled.load(Ordering::SeqCst));
    let live_text = overlay_on(cfg) && cfg.feedback.overlay_style == "live";
    if let Err(e) = engine.begin(cfg, live_text) {
        log!("{e}");
    }
    let mut refused = false;
    // A model that hears you live looks deaf while it loads.
    let began = Instant::now();
    let streams = live_text && crate::catalog::selected(&cfg.engine.model).is_some_and(|e| e.caps.streaming);
    let mut says_loading = false;
    loop {
        match job.audio.recv_timeout(FEED_EVERY) {
            Ok(Audio::Chunk(c)) => engine.feed(c),
            Ok(Audio::End(r)) => {
                *recorded = Some(r);
                break;
            }
            // The recording was cancelled.
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        for e in engine.poll() {
            match e {
                Event::Loaded(i) if job.action == Action::Translate && !i.translate => refused = true,
                Event::Loaded(_) => notice::model_loaded(),
                Event::Text(heard) => {
                    let t = &cfg.transcription;
                    let language = Some(t.language.as_str()).filter(|l| *l != "auto");
                    overlay::set_text(&crate::chinese::convert(&heard, &t.chinese_script, language))
                }
                _ => {}
            }
        }
        let slow = streams && !engine.is_loaded() && began.elapsed() >= SLOW_LOAD;
        if slow != says_loading {
            says_loading = slow;
            overlay::set_text(&if slow { overlay::label(State::LoadingModel) } else { String::new() });
        }
        if refused {
            let _ = back.send(Msg::Refused(job.n));
            break;
        }
    }
    if refused {
        engine.cancel();
        // The recorder ends the recording, unless it just did.
        while let Ok(a) = job.audio.recv() {
            if let Audio::End(r) = a {
                *recorded = Some(r);
            }
        }
        if let Some(e) = recorded.as_ref().and_then(|r| r.entry.as_deref()) {
            history::delete(e);
        }
        failed(cfg, "This Model Can't Translate", "");
        return;
    }
    if says_loading {
        overlay::set_text("");
    }
    let Some(Recorded { pcm, entry }) = recorded.as_ref() else {
        engine.cancel();
        return;
    };
    if gone() {
        engine.cancel();
        entry.iter().for_each(|e| history::delete(e));
        return;
    }
    crate::debug!("take: {:.2}s, {:?}", pcm.len() as f32 / SAMPLE_RATE as f32, job.action);
    show(cfg, if engine.is_loaded() { State::Transcribing } else { State::LoadingModel });
    let discard = || entry.iter().for_each(|e| history::delete(e));
    // Left without text, for you to retry.
    let keep = || entry.iter().for_each(|e| history::give_up(&cfg.history, e));
    if stopping() {
        return keep();
    }
    let refused = Cell::new(false);
    let result = engine.finish(cfg, pcm, &|| gone() || refused.get(), &mut |e| {
        if let Event::Loaded(i) = e {
            refused.set(job.action == Action::Translate && !i.translate);
            notice::model_loaded();
            show(cfg, State::Transcribing);
        }
    });
    if refused.get() {
        failed(cfg, "This Model Can't Translate", "");
        return discard();
    }
    let raw = match result {
        Ok(Output { text, .. }) => text,
        Err(Error::Cancelled) => return discard(),
        // Both stay in the history, to be retried.
        Err(Error::Load(e)) => {
            keep();
            return failed(cfg, "Failed to Load Model", &e);
        }
        Err(Error::Run(e)) => {
            keep();
            // The advice is to try again from the history.
            return if entry.is_some() { failed(cfg, "Transcription Failed", &e) } else { failed_for_good(cfg, "Transcription Failed", &e) };
        }
    };
    if gone() {
        return discard();
    }
    if raw.trim().is_empty() {
        let silent = !pcm.is_empty() && pcm.iter().all(|s| *s == 0.0);
        if silent {
            failed(cfg, "Microphone Is Silent", "");
        }
        return if silent || pcm.len() < WORTH_KEEPING { discard() } else { keep() };
    }
    let mut out = raw.clone();
    let mut unprocessed = None;
    if job.action == Action::PostProcess && cfg.post_process.enabled {
        // Kept already, should this take long or hasty quit meanwhile.
        if let Some(e) = entry {
            history::set_text(e, &raw, None);
        }
        show(cfg, State::PostProcessing);
        match postprocess::run(cfg, &raw) {
            Ok(t) => out = t,
            Err(e) => unprocessed = Some(e),
        }
        if gone() {
            return discard();
        }
    }
    history::finish(&cfg.history, entry.as_deref(), &out, (out != raw).then_some(&raw), job.action);
    let out = postprocess::hook(&out);
    // The next take may be held with a shortcut whose modifiers would turn
    // the paste into another command.
    while HELD_MODIFIERS.load(Ordering::SeqCst) && !gone() {
        std::thread::sleep(Duration::from_millis(20));
    }
    if gone() {
        return;
    }
    match output::deliver(cfg, &out) {
        Err(e) if e == output::ELEVATED => failed(cfg, "Can't Paste into Admin Apps", ""),
        Err(e) => failed(cfg, "Failed to Paste Text", &e),
        Ok(()) => match unprocessed {
            Some(e) => failed(cfg, "Pasted Without Post-Processing", &e),
            None => notice::clear(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }

    #[test]
    fn a_bouncing_pedal_presses_once() {
        let t = Instant::now();
        let mut b = Bounce::default();
        let down = |ms| KeyEvent::Down(Action::Transcribe, at(t, ms));
        assert!(b.filter(down(0)).is_some());
        assert!(b.filter(KeyEvent::Up(at(t, 5))).is_none());
        assert!(b.filter(down(8)).is_none(), "the switch bounced on the way down");
        assert!(b.due(at(t, 500), None).is_none(), "still held");
        assert!(b.filter(KeyEvent::Up(at(t, 900))).is_none());
        assert!(b.filter(down(910)).is_none(), "and on the way up");
        assert!(b.filter(KeyEvent::Up(at(t, 915))).is_none());
        assert!(b.due(at(t, 930), None).is_none());
        assert!(matches!(b.due(at(t, 945), None), Some(KeyEvent::Up(u)) if u == at(t, 915)));
        assert!(b.filter(down(1100)).is_some(), "a real press");
        // The bounce is read late, after a slow microphone opened.
        assert!(b.filter(KeyEvent::Up(at(t, 1105))).is_none());
        assert!(b.due(at(t, 1400), Some(&Msg::Key(down(1108)))).is_none(), "the bounce is next");
        assert!(b.filter(down(1108)).is_none());
        assert!(b.filter(KeyEvent::Up(at(t, 1200))).is_none());
        assert!(b.due(at(t, 1400), Some(&Msg::Key(down(1300)))).is_some(), "a real release before a real press");
    }

    #[test]
    fn cancel_stops_the_recording_first_and_then_the_work() {
        let cfg = Config::default();
        let mut active = Some(Active { action: Action::Transcribe, since: Instant::now(), latched: true });
        assert!(matches!(step(&cfg, &mut active, KeyEvent::Cancel), Step::Cancel));
        assert!(matches!(step(&cfg, &mut None, KeyEvent::Cancel), Step::CancelWork));
    }

    #[test]
    fn both_shortcuts_keep_their_model() {
        let mut cfg = Config::default();
        cfg.engine.model = "/a.gguf".into();
        cfg.engine.translate_model = "/b.gguf".into();
        let mut e = Vec::new();
        assert_eq!(engine_for(&mut e, &cfg, &cfg), 0);
        assert_eq!(engine_for(&mut e, &cfg, &cfg.translating()), 1);
        assert_eq!(engine_for(&mut e, &cfg, &cfg), 0);
        assert_eq!(e.len(), 2);
        cfg.engine.model = "/c.gguf".into();
        engine_for(&mut e, &cfg, &cfg);
        assert_eq!(e.iter().map(|r| r.model().file_name().unwrap()).collect::<Vec<_>>(), ["b.gguf", "c.gguf"]);
    }
}
