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
#[cfg(windows)]
use win::answer;
#[cfg(windows)]
pub use win::{listen, running, send};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix::answer;
#[cfg(unix)]
pub use unix::{listen, running, send};
#[cfg(target_os = "macos")]
pub use unix::secure_holder;

/// Only macOS has Secure Input.
#[cfg(not(target_os = "macos"))]
pub fn secure_holder() -> Option<String> {
    None
}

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
    /// From the settings panel: you dismissed the last dictation's failure.
    DismissNotice = 12,
    /// From the settings panel: which shortcuts another app has. It has an
    /// answer; see `taken_shortcuts`.
    TakenShortcuts = 13,
}

/// In the answer to `TakenShortcuts`, so that no other answer passes for it.
pub(crate) const TAKEN: u8 = 0x80;

/// The actions whose shortcut another app has, as bits of `1 << action`. None
/// when no hasty runs, or it is too old to say.
pub fn taken_shortcuts() -> Option<u8> {
    answer(Command::TakenShortcuts).filter(|a| a & TAKEN as usize != 0 && *a < 0x100).map(|a| a as u8 & !TAKEN)
}

/// Asks the running instance where its model is. None when none runs, or it is
/// too old to say.
pub fn model_state() -> Option<ModelState> {
    ModelState::from(answer(Command::ModelState)?)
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
            12 => Command::DismissNotice,
            13 => Command::TakenShortcuts,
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
            Command::PanelClosed | Command::Suspend | Command::Resume | Command::ModelState | Command::SecureHolder | Command::DismissNotice | Command::TakenShortcuts => "",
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
        Command::DismissNotice => crate::notice::clear(),
        // The listener answered it.
        Command::ModelState | Command::SecureHolder | Command::TakenShortcuts => {}
    }
}

