//! The recording pill. overlay/view.rs lays it out; on Windows a layered,
//! never-focused popup shows it (overlay/win.rs), on Linux and macOS a small
//! egui window in a child process that exits a few seconds after it hides
//! (overlay/unix.rs). Either replaces Handy's second webview (38 MB).
//!
//! Styles (feedback.overlay_style), as in Handy: `minimal` shows the level
//! meter and what the work is; `live` also shows the words as a streaming
//! model hears them; `none` hides the pill. Errors show as a notice for a
//! few seconds whatever the style, unless the position is `none`.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::i18n::t;

pub(crate) mod raster;
pub(crate) mod view;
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
/// The live words of the take.
pub(crate) static TEXT: Mutex<String> = Mutex::new(String::new());
/// The notice: its title, and what to do about it.
pub(crate) static NOTICE: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));
/// When the microphone first heard the take; None until then.
static BEGAN: Mutex<Option<Instant>> = Mutex::new(None);

/// Shows a new take, whose microphone is not ready yet.
pub fn begin() {
    TEXT.lock().unwrap().clear();
    *BEGAN.lock().unwrap() = None;
    set(State::Recording);
}

/// The microphone hears the take.
pub fn ready() {
    *BEGAN.lock().unwrap() = Some(Instant::now());
    if state() == State::Recording {
        post();
    }
}

/// Seconds since the microphone was ready; None until it is.
pub(crate) fn seconds() -> Option<u32> {
    BEGAN.lock().unwrap().map(|b| b.elapsed().as_secs() as u32)
}

pub fn set(state: State) {
    if state == State::Hidden {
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

/// Shows `title` (English; translated here) for a few seconds, with what to
/// do about it.
pub fn notice(title: &str) {
    show_notice(t(title), advice(title));
}

pub fn notice_only(title: &str) {
    show_notice(t(title), String::new());
}

fn show_notice(title: String, advice: String) {
    *NOTICE.lock().unwrap() = (title, advice);
    STATE.store(State::Notice as u8, Ordering::Relaxed);
    post();
}

/// How long the notice stays: a second line takes longer to read.
pub(crate) fn notice_time() -> Duration {
    Duration::from_millis(if NOTICE.lock().unwrap().1.is_empty() { 4000 } else { 7000 })
}

pub fn advice(title: &str) -> String {
    match title {
        "Microphone Access Denied" => {
            #[cfg(windows)]
            return t("Enable microphone access in Settings → Privacy & security → Microphone (including desktop app access).");
            #[cfg(target_os = "macos")]
            return t("Grant microphone access in System Settings → Privacy & Security → Microphone.");
            #[cfg(all(unix, not(target_os = "macos")))]
            t("Grant microphone access in your system's sound or privacy settings.")
        }
        "No Microphone Found" => t("No audio input device was detected. Please connect a microphone or headset and try again."),
        "Microphone Is Silent" => t("Your microphone sent only silence. Check that it isn't muted, or choose a different microphone in Settings."),
        "Failed to Load Model" => t("hasty couldn't load this model. Try again or choose a different one."),
        "No Model Selected" => t("Download or select a model in Settings > Models."),
        "Failed to Paste Text" => t("Text could not be pasted into the active application."),
        "Can't Paste into Admin Apps" => t("The active application is running as administrator, so hasty can't paste into it. You can copy the transcript from History."),
        "Pasted Without Post-Processing" => t("Post Process didn't finish, so the transcript was pasted as is."),
        "Transcription Failed" => t("The recording is in History, where you can transcribe it again."),
        "This Model Can't Translate" => t("Choose one that can for the translate shortcut, in Settings > Experimental."),
        _ => String::new(),
    }
}

pub fn set_position(bottom: bool) {
    BOTTOM.store(bottom as u8, Ordering::Relaxed);
}

impl From<u8> for State {
    fn from(v: u8) -> State {
        match v {
            1 => State::Recording,
            2 => State::Transcribing,
            3 => State::PostProcessing,
            4 => State::LoadingModel,
            5 => State::Notice,
            _ => State::Hidden,
        }
    }
}

pub fn state() -> State {
    STATE.load(Ordering::Relaxed).into()
}

pub(crate) fn label(st: State) -> String {
    match st {
        State::PostProcessing => t("Processing..."),
        State::LoadingModel => t("Loading model..."),
        _ => t("Transcribing..."),
    }
}

