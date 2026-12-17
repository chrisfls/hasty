//! The one thread that records, transcribes and pastes. Owns the model.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::audio::{self, Mic};
use crate::config::Config;
use crate::engine::Engine;
use crate::hotkey::{Action, KeyEvent, RECORDING};
use crate::overlay::{self, State};
use crate::{history, log, mute, output, postprocess, sound, text};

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

pub fn run(mut cfg: Config, rx: Receiver<Msg>) {
    let mut engine = Engine::new();
    let mut active: Option<Active> = None;
    // Open only while recording, unless audio.always_on.
    let mut mic: Option<Mic> = None;
    sync_mic(&cfg, &mut mic, false);
    let mut last_take = Instant::now();
    loop {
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
        match msg {
            Msg::Reload(c) => {
                let engine_changed = c.engine != cfg.engine;
                cfg = c;
                overlay::set_position(cfg.feedback.overlay_position == "bottom");
                if engine_changed {
                    engine.unload();
                }
                if active.is_none() {
                    sync_mic(&cfg, &mut mic, false);
                }
            }
            Msg::UnloadNow => engine.unload(),
            Msg::Key(KeyEvent::Cancel) => {
                if active.take().is_some() {
                    if let Some(m) = &mic {
                        drop(m.take());
                    }
                    stopped(&cfg);
                    sync_mic(&cfg, &mut mic, false);
                    last_take = Instant::now();
                    log!("recording cancelled");
                }
            }
            Msg::Key(KeyEvent::Down(action, at)) => match &mut active {
                None => {
                    if action == Action::PostProcess && !cfg.post_process.enabled {
                        continue;
                    }
                    sync_mic(&cfg, &mut mic, true);
                    match &mic {
                        Some(m) => {
                            if cfg.feedback.sounds {
                                sound::start(&cfg.feedback);
                            }
                            if cfg.audio.mute_while_recording {
                                // Let the start cue play first.
                                std::thread::sleep(Duration::from_millis(if cfg.feedback.sounds { 250 } else { 0 }));
                                mute::mute();
                            }
                            m.arm();
                            RECORDING.store(true, Ordering::Relaxed);
                            if overlay_on(&cfg) {
                                overlay::set(State::Recording);
                            }
                            active = Some(Active { action, since: at, latched: cfg.hotkeys.mode == "toggle" });
                            // Load while the user speaks.
                            if let Err(e) = engine.load(&cfg) {
                                log!("{e}");
                            }
                        }
                        None => log!("cannot record: no microphone"),
                    }
                }
                Some(a) if a.latched => {
                    let a = active.take().unwrap();
                    finish(&cfg, &mut engine, &mut mic, a);
                    last_take = Instant::now();
                    drain_keys(&rx, &mut cfg);
                }
                Some(_) => {}
            },
            Msg::Key(KeyEvent::Up(_, at)) => {
                if let Some(a) = &mut active {
                    if a.latched {
                        continue;
                    }
                    let held = at.duration_since(a.since).as_millis() as u64;
                    let hold = cfg.hotkeys.mode == "hold" || held >= cfg.hotkeys.hold_threshold_ms;
                    if hold {
                        let a = active.take().unwrap();
                        finish(&cfg, &mut engine, &mut mic, a);
                        last_take = Instant::now();
                        drain_keys(&rx, &mut cfg);
                    } else {
                        a.latched = true;
                    }
                }
            }
        }
    }
}

fn overlay_on(cfg: &Config) -> bool {
    cfg.feedback.overlay_position != "none"
}

const KEEP_OPEN: Duration = Duration::from_secs(30);

/// Opens the mic when needed (recording, or always_on) and closes it otherwise.
/// With keep_open, a mic left open after a take stays until the idle tick
/// closes it.
fn sync_mic(cfg: &Config, mic: &mut Option<Mic>, recording: bool) {
    let want = recording || cfg.audio.always_on || (cfg.audio.keep_open && mic.is_some());
    if mic.as_ref().is_some_and(|m| m.device != cfg.audio.microphone) {
        *mic = None;
    }
    if want && mic.is_none() {
        match audio::open(&cfg.audio.microphone) {
            Ok(m) => *mic = Some(m),
            Err(e) => log!("cannot open microphone: {e}"),
        }
    } else if !want {
        *mic = None;
    }
}

fn stopped(cfg: &Config) {
    RECORDING.store(false, Ordering::Relaxed);
    if cfg.audio.mute_while_recording {
        mute::restore();
    }
    if cfg.feedback.sounds {
        sound::stop(&cfg.feedback);
    }
}

fn finish(cfg: &Config, engine: &mut Engine, mic: &mut Option<Mic>, a: Active) {
    if cfg.audio.extra_buffer_ms > 0 {
        std::thread::sleep(Duration::from_millis(cfg.audio.extra_buffer_ms));
    }
    let pcm = mic.as_ref().map(|m| m.take()).unwrap_or_default();
    sync_mic(cfg, mic, false);
    stopped(cfg);
    if overlay_on(cfg) {
        overlay::set(State::Transcribing);
    }
    let result = engine.transcribe(cfg, &pcm);
    let mut out = match result {
        Ok(t) => text::clean(&t, cfg),
        Err(e) => {
            log!("transcription failed: {e}");
            String::new()
        }
    };
    if a.action == Action::PostProcess && cfg.post_process.enabled && !out.is_empty() {
        if overlay_on(cfg) {
            overlay::set(State::PostProcessing);
        }
        out = postprocess::run(cfg, &out);
    }
    overlay::set(State::Hidden);
    if !out.is_empty() {
        history::push(&cfg.history, &out, &pcm);
        output::deliver(cfg, &out);
    }
    if cfg.unload_after_secs() == Some(0) {
        engine.unload();
    }
}

/// Key presses made while transcribing are dropped, so a press during a
/// long transcription does not start a stray recording afterwards.
fn drain_keys(rx: &Receiver<Msg>, cfg: &mut Config) {
    while let Ok(m) = rx.try_recv() {
        if let Msg::Reload(c) = m {
            *cfg = c;
        }
    }
}
