//! The one thread that records, transcribes and pastes. Owns the model.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::audio::{self, Recording};
use crate::config::Config;
use crate::engine::Engine;
use crate::hotkey::{Action, KeyEvent, RECORDING};
use crate::overlay::{self, State};
use crate::{history, log, output, postprocess, sound, text};

pub enum Msg {
    Key(KeyEvent),
    Reload(Config),
    UnloadNow,
}

struct Active {
    rec: Recording,
    action: Action,
    since: Instant,
    /// Tapped: keeps recording until the next press.
    latched: bool,
}

pub fn run(mut cfg: Config, rx: Receiver<Msg>) {
    let mut engine = Engine::new();
    let mut active: Option<Active> = None;
    loop {
        let msg = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => {
                let idle = cfg.engine.unload_after_secs;
                if idle > 0 && active.is_none() && engine.is_loaded() && engine.last_used.elapsed().as_secs() >= idle {
                    engine.unload();
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match msg {
            Msg::Reload(c) => {
                cfg = c;
                overlay::set_position(cfg.feedback.overlay_position == "bottom");
                engine.unload(); // model or device may have changed
            }
            Msg::UnloadNow => engine.unload(),
            Msg::Key(KeyEvent::Cancel) => {
                if let Some(a) = active.take() {
                    drop(a.rec.finish());
                    stopped(&cfg);
                    log!("recording cancelled");
                }
            }
            Msg::Key(KeyEvent::Down(action, at)) => match &mut active {
                None => {
                    match audio::start(&cfg.audio.microphone) {
                        Ok(rec) => {
                            RECORDING.store(true, Ordering::Relaxed);
                            if cfg.feedback.sounds {
                                sound::start();
                            }
                            if cfg.feedback.overlay {
                                overlay::set(State::Recording);
                            }
                            active = Some(Active { rec, action, since: at, latched: cfg.hotkeys.mode == "toggle" });
                            // Load while the user speaks.
                            if let Err(e) = engine.load(&cfg) {
                                log!("{e}");
                            }
                        }
                        Err(e) => log!("cannot record: {e}"),
                    }
                }
                Some(a) if a.latched => {
                    let a = active.take().unwrap();
                    finish(&cfg, &mut engine, a);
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
                        finish(&cfg, &mut engine, a);
                        drain_keys(&rx, &mut cfg);
                    } else {
                        a.latched = true;
                    }
                }
            }
        }
    }
}

fn stopped(cfg: &Config) {
    RECORDING.store(false, Ordering::Relaxed);
    if cfg.feedback.sounds {
        sound::stop();
    }
}

fn finish(cfg: &Config, engine: &mut Engine, a: Active) {
    let pcm = a.rec.finish();
    stopped(cfg);
    if cfg.feedback.overlay {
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
    if a.action == Action::PostProcess && !cfg.post_process.tool.is_empty() && !out.is_empty() {
        if cfg.feedback.overlay {
            overlay::set(State::PostProcessing);
        }
        out = postprocess::run(cfg, &out);
    }
    overlay::set(State::Hidden);
    if !out.is_empty() {
        history::push(cfg.history.limit, &out);
        output::deliver(cfg, &out);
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
