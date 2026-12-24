//! Remote control of the running tray instance, like Handy's single-instance
//! arguments: `hasty --toggle-transcription` and friends post a command to it.
//! Windows uses a message-only window (ipc/win.rs); Linux and macOS a Unix
//! socket, plus SIGUSR2 and SIGUSR1 as in Handy (ipc/unix.rs).

use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::hotkey::{Action, KeyEvent};
use crate::worker::Msg;

#[cfg(windows)]
mod win;
/// Asks the running hasty which program had Secure Input on.
#[cfg(not(target_os = "macos"))]
pub fn secure_holder() -> Option<String> {
    None
}
#[cfg(target_os = "macos")]
pub use unix::secure_holder;
#[cfg(windows)]
pub use win::{listen, model_state, running, send};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{listen, model_state, running, send};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Command {
    ToggleTranscription = 1,
    TogglePostProcess = 2,
    Cancel = 3,
    Settings = 4,
    Quit = 5,
    /// Sent by the settings panel when it closes.
    PanelClosed = 6,
    /// From the settings panel while it captures a shortcut (Linux, macOS):
    /// release the global shortcuts so the combo reaches the panel.
    Suspend = 7,
    Resume = 8,
    ToggleTranslate = 9,
    /// From the settings panel: where the selected model is. It has an
    /// answer; see `model_state`.
    ModelState = 10,
    /// The same, on macOS: which program had Secure Input on. See
    /// `secure_holder`.
    SecureHolder = 11,
}

/// Whether the selected model is in memory. No value is 1, which hasty 0.2.0
/// answers to everything on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ModelState {
    Unloaded = 2,
    Loading = 3,
    Loaded = 4,
}

impl ModelState {
    fn from(v: usize) -> Option<ModelState> {
        [ModelState::Unloaded, ModelState::Loading, ModelState::Loaded].into_iter().find(|s| *s as usize == v)
    }
}

impl Command {
    pub(crate) fn from(v: usize) -> Option<Command> {
        Some(match v {
            1 => Command::ToggleTranscription,
            2 => Command::TogglePostProcess,
            3 => Command::Cancel,
            4 => Command::Settings,
            5 => Command::Quit,
            6 => Command::PanelClosed,
            7 => Command::Suspend,
            8 => Command::Resume,
            9 => Command::ToggleTranslate,
            10 => Command::ModelState,
            11 => Command::SecureHolder,
            _ => return None,
        })
    }

    /// The argument a fresh instance takes to run this right after start.
    pub fn flag(self) -> &'static str {
        match self {
            Command::ToggleTranscription => "--toggle-transcription",
            Command::TogglePostProcess => "--toggle-post-process",
            Command::ToggleTranslate => "--toggle-translate",
            Command::Cancel => "--cancel",
            Command::Settings => "settings",
            Command::Quit => "--quit",
            Command::PanelClosed | Command::Suspend | Command::Resume | Command::ModelState | Command::SecureHolder => "",
        }
    }
}

pub(crate) static TX: OnceLock<Mutex<Sender<Msg>>> = OnceLock::new();

/// Runs a command in this process (from another process, or at start).
pub fn dispatch(c: Command) {
    let send = |m: Msg| {
        if let Some(tx) = TX.get() {
            let _ = tx.lock().unwrap().send(m);
        }
    };
    match c {
        Command::ToggleTranscription => send(Msg::Key(KeyEvent::Toggle(Action::Transcribe, Instant::now()))),
        Command::TogglePostProcess => send(Msg::Key(KeyEvent::Toggle(Action::PostProcess, Instant::now()))),
        Command::ToggleTranslate => send(Msg::Key(KeyEvent::Toggle(Action::Translate, Instant::now()))),
        Command::Cancel => send(Msg::Key(KeyEvent::Cancel)),
        Command::Settings => crate::util::launch_settings(),
        Command::Quit => crate::tray::quit(),
        Command::PanelClosed => crate::tray::panel_closed(),
        Command::Suspend => crate::tray::post(crate::tray::Main::Suspend(true)),
        Command::Resume => crate::tray::post(crate::tray::Main::Suspend(false)),
        // The listener answered it.
        Command::ModelState | Command::SecureHolder => {}
    }
}

