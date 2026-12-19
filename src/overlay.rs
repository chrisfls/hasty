//! Recording pill: on Windows a GDI layered, click-through, never-focused
//! popup (overlay/win.rs); on Linux and macOS a small egui window in a child
//! process that exits a few seconds after it hides (overlay/unix.rs). Either
//! replaces Handy's second webview (38 MB).
//!
//! Styles (feedback.overlay_style), as in Handy: `minimal` shows the level
//! meter and the work label; `live` also shows the words as a streaming
//! model hears them; `none` hides the pill. Errors show as a notice for a
//! few seconds whatever the style, unless the position is `none`.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

use crate::i18n::t;

#[cfg(windows)]
mod win;
#[cfg(windows)]
use win::post;
#[cfg(windows)]
pub use win::{create, shutdown};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix::post;
#[cfg(unix)]
pub use unix::{child_main, create, shutdown};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum State {
    Hidden = 0,
    Recording = 1,
    Transcribing = 2,
    PostProcessing = 3,
    LoadingModel = 4,
    Notice = 5,
}

pub(crate) static STATE: AtomicU8 = AtomicU8::new(0);
pub(crate) static BOTTOM: AtomicU8 = AtomicU8::new(0);
/// Live words while recording, or the notice title.
pub(crate) static TEXT: Mutex<String> = Mutex::new(String::new());

pub fn set(state: State) {
    if state == State::Recording || state == State::Hidden {
        TEXT.lock().unwrap().clear();
    }
    STATE.store(state as u8, Ordering::Relaxed);
    post();
}

/// The words heard so far (live style, streaming models only).
pub fn set_text(text: &str) {
    let mut g = TEXT.lock().unwrap();
    if *g != text {
        *g = text.to_string();
        drop(g);
        if state() == State::Recording {
            post();
        }
    }
}

/// Shows `title` (English; translated here) for a few seconds.
pub fn notice(title: &str) {
    *TEXT.lock().unwrap() = t(title);
    STATE.store(State::Notice as u8, Ordering::Relaxed);
    post();
}

pub fn set_position(bottom: bool) {
    BOTTOM.store(bottom as u8, Ordering::Relaxed);
}

pub(crate) fn state() -> State {
    match STATE.load(Ordering::Relaxed) {
        1 => State::Recording,
        2 => State::Transcribing,
        3 => State::PostProcessing,
        4 => State::LoadingModel,
        5 => State::Notice,
        _ => State::Hidden,
    }
}

pub(crate) fn label(st: State) -> String {
    match st {
        State::PostProcessing => t("Processing..."),
        State::LoadingModel => t("Loading model..."),
        _ => t("Transcribing..."),
    }
}

