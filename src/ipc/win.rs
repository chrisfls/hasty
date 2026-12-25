//! Windows: the tray owns a hidden message-only window; other processes
//! find it by class and post a command to it.

use std::sync::mpsc::Sender;
use std::sync::Mutex;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{dispatch, Command, TX};
use crate::worker::Msg;

const WM_HASTY: u32 = WM_APP + 20;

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

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_HASTY {
        if wp.0 == Command::ModelState as usize {
            return LRESULT(crate::remote::selected_state() as isize);
        }
        if wp.0 == Command::TakenShortcuts as usize {
            return LRESULT((super::TAKEN | crate::hotkey::taken()) as isize);
        }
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

/// The running instance's answer to `c`.
pub(super) fn answer(c: Command) -> Option<usize> {
    unsafe {
        let h = FindWindowExW(Some(HWND_MESSAGE), None, w!("hasty-ipc"), None).ok().filter(|h| !h.is_invalid())?;
        let mut answer = 0usize;
        SendMessageTimeoutW(h, WM_HASTY, WPARAM(c as usize), LPARAM(0), SMTO_ABORTIFHUNG, 200, Some(&mut answer));
        Some(answer)
    }
}

pub fn running() -> bool {
    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, w!("hasty-ipc"), None).is_ok_and(|h| !h.is_invalid()) }
}

#[cfg(test)]
mod tests {
    use super::super::{model_state, taken_shortcuts, ModelState};
    use super::*;

    #[test]
    #[ignore = "talks to a hasty that is running instead"]
    fn says_where_the_model_is() {
        assert_eq!(model_state(), None);
        std::thread::spawn(|| unsafe {
            listen(std::sync::mpsc::channel().0);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
        let began = std::time::Instant::now();
        while !running() && began.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(model_state(), Some(ModelState::Unloaded));
        assert_eq!(taken_shortcuts(), Some(0));
    }
}
