//! Remote control of the running tray instance. The tray owns a hidden
//! message-only window; `hasty --toggle-transcription` and friends find it
//! and post a command to it, like Handy's single-instance arguments.

use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::hotkey::{Action, KeyEvent};
use crate::worker::Msg;

const WM_HASTY: u32 = WM_APP + 20;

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
}

impl Command {
    fn from(v: usize) -> Option<Command> {
        Some(match v {
            1 => Command::ToggleTranscription,
            2 => Command::TogglePostProcess,
            3 => Command::Cancel,
            4 => Command::Settings,
            5 => Command::Quit,
            6 => Command::PanelClosed,
            _ => return None,
        })
    }

    /// The argument a fresh instance takes to run this right after start.
    pub fn flag(self) -> &'static str {
        match self {
            Command::ToggleTranscription => "--toggle-transcription",
            Command::TogglePostProcess => "--toggle-post-process",
            Command::Cancel => "--cancel",
            Command::Settings => "settings",
            Command::Quit => "--quit",
            Command::PanelClosed => "",
        }
    }
}

static TX: OnceLock<Mutex<Sender<Msg>>> = OnceLock::new();

/// Creates the command window on the calling, message-pumping thread.
pub fn listen(tx: Sender<Msg>) {
    let _ = TX.set(Mutex::new(tx));
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("hasty-ipc"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        if let Err(e) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("hasty-ipc"),
            w!("hasty"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        ) {
            crate::log!("cannot create the command window: {e}");
        }
    }
}

/// Runs a command in this process (used by the window and at start).
pub fn dispatch(c: Command) {
    let send = |m: Msg| {
        if let Some(tx) = TX.get() {
            let _ = tx.lock().unwrap().send(m);
        }
    };
    match c {
        Command::ToggleTranscription => send(Msg::Key(KeyEvent::Toggle(Action::Transcribe, Instant::now()))),
        Command::TogglePostProcess => send(Msg::Key(KeyEvent::Toggle(Action::PostProcess, Instant::now()))),
        Command::Cancel => send(Msg::Key(KeyEvent::Cancel)),
        Command::Settings => crate::util::launch_settings(),
        Command::Quit => unsafe { PostQuitMessage(0) },
        Command::PanelClosed => crate::tray::panel_closed(),
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_HASTY {
        if let Some(c) = Command::from(wp.0) {
            crate::log!("remote command {c:?}");
            dispatch(c);
        }
        return LRESULT(1);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Sends a command to the running instance. False when none runs.
pub fn send(c: Command) -> bool {
    unsafe {
        match FindWindowExW(Some(HWND_MESSAGE), None, w!("hasty-ipc"), None) {
            Ok(h) if !h.is_invalid() => PostMessageW(Some(h), WM_HASTY, WPARAM(c as usize), LPARAM(0)).is_ok(),
            _ => false,
        }
    }
}

pub fn running() -> bool {
    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, w!("hasty-ipc"), None).is_ok_and(|h| !h.is_invalid()) }
}
