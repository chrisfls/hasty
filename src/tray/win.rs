//! Windows: the Win32 message loop on the main thread. The keyboard hook,
//! RegisterHotKey, the overlay window and the IPC window all need it.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Receiver;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostThreadMessageW, TranslateMessage, MSG, WM_APP, WM_HOTKEY,
};

pub use super::muda_menu::Tray;
use super::{drain, App, Main};

const WM_WAKE: u32 = WM_APP + 10;
static MAIN_TID: AtomicU32 = AtomicU32::new(0);

pub fn init() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    MAIN_TID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
}

pub fn wake() {
    let tid = MAIN_TID.load(Ordering::Relaxed);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn run_loop(mut app: App, rx: Receiver<Main>) {
    if !drain(&mut app, &rx) {
        return;
    }
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd.is_invalid() {
                match msg.message {
                    WM_WAKE => {
                        if !drain(&mut app, &rx) {
                            return;
                        }
                    }
                    WM_HOTKEY => crate::hotkey::on_hotkey(msg.wParam.0),
                    _ => {}
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
