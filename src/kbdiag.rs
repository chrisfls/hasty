//! Handy's keyboard diagnostic: for a few seconds, counts the keyboard and
//! mouse events a low-level hook receives. Only counts are kept, never which
//! keys were pressed. No key events while you type means something (an
//! elevated window, security software, a remote session) keeps hooks from
//! seeing input, so hasty's shortcuts cannot work either.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub key_down: u32,
    pub key_up: u32,
    pub modifiers: u32,
    pub mouse: u32,
}

impl Counts {
    /// Handy's verdict: true when key events arrived.
    pub fn ok(&self) -> bool {
        self.key_down > 0 && self.key_up > 0
    }

    pub fn none(&self) -> bool {
        self.key_down + self.key_up + self.modifiers + self.mouse == 0
    }
}

static KEY_DOWN: AtomicU32 = AtomicU32::new(0);
static KEY_UP: AtomicU32 = AtomicU32::new(0);
static MODS: AtomicU32 = AtomicU32::new(0);
static MOUSE: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The counts so far (live while a run is going).
pub fn counts() -> Counts {
    Counts {
        key_down: KEY_DOWN.load(Ordering::Relaxed),
        key_up: KEY_UP.load(Ordering::Relaxed),
        modifiers: MODS.load(Ordering::Relaxed),
        mouse: MOUSE.load(Ordering::Relaxed),
    }
}

pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

/// Starts a run of `secs` on its own thread. Returns false when one runs.
pub fn start(secs: u64) -> bool {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    for c in [&KEY_DOWN, &KEY_UP, &MODS, &MOUSE] {
        c.store(0, Ordering::Relaxed);
    }
    std::thread::spawn(move || {
        if let Err(e) = listen(Duration::from_secs(secs)) {
            crate::log!("keyboard diagnostic failed: {e}");
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
    true
}

/// Runs in the calling thread and returns the counts.
pub fn run(secs: u64) -> Result<Counts, String> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("a diagnostic is already running".into());
    }
    for c in [&KEY_DOWN, &KEY_UP, &MODS, &MOUSE] {
        c.store(0, Ordering::Relaxed);
    }
    let r = listen(Duration::from_secs(secs));
    RUNNING.store(false, Ordering::SeqCst);
    r.map(|_| counts())
}

#[cfg(windows)]
fn listen(d: Duration) -> Result<(), String> {
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn kb(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 {
            let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
            let is_mod = matches!(k.vkCode, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5);
            match w.0 as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN if is_mod => MODS.fetch_add(1, Ordering::Relaxed),
                WM_KEYUP | WM_SYSKEYUP if is_mod => MODS.fetch_add(1, Ordering::Relaxed),
                WM_KEYDOWN | WM_SYSKEYDOWN => KEY_DOWN.fetch_add(1, Ordering::Relaxed),
                WM_KEYUP | WM_SYSKEYUP => KEY_UP.fetch_add(1, Ordering::Relaxed),
                _ => 0,
            };
        }
        CallNextHookEx(None, code, w, l)
    }
    unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 && w.0 as u32 != WM_MOUSEMOVE {
            MOUSE.fetch_add(1, Ordering::Relaxed);
        }
        CallNextHookEx(None, code, w, l)
    }

    unsafe {
        let k = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb), None, 0).map_err(|e| e.to_string())?;
        let m = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), None, 0).ok();
        use std::time::Instant;
        let end = Instant::now() + d;
        let mut msg = MSG::default();
        while Instant::now() < end {
            // Hooks run inside this thread's message wait.
            let left = end.saturating_duration_since(Instant::now()).as_millis().min(100) as u32;
            let _ = windows::Win32::UI::WindowsAndMessaging::MsgWaitForMultipleObjects(None, false, left, QS_ALLINPUT);
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = UnhookWindowsHookEx(k);
        if let Some(m) = m {
            let _ = UnhookWindowsHookEx(m);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn listen(_d: Duration) -> Result<(), String> {
    Err("the keyboard diagnostic runs on Windows only".into())
}
