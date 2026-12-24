//! Handy's keyboard diagnostic: for a few seconds, counts the keyboard and
//! mouse events that reach hasty: a low-level hook on Windows, an event tap on
//! macOS and /dev/input on Linux. Only counts are kept, never which keys were
//! pressed. No key events while you type means something (an elevated window,
//! security software, a remote session, macOS Secure Input) keeps programs
//! from seeing input, so the shortcuts hasty watches for cannot work either.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use crate::secure_input;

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
/// Why the last run failed.
static ERROR: Mutex<Option<String>> = Mutex::new(None);
/// Whether Secure Input was on at either end of the last run, and through
/// which process.
static SECURE: Mutex<(bool, Option<(i32, String)>)> = Mutex::new((false, None));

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

pub fn error() -> Option<String> {
    ERROR.lock().unwrap().clone()
}

pub fn secure() -> (bool, Option<(i32, String)>) {
    SECURE.lock().unwrap().clone()
}

/// One run in the calling thread.
fn count(secs: u64) -> Result<(), String> {
    for c in [&KEY_DOWN, &KEY_UP, &MODS, &MOUSE] {
        c.store(0, Ordering::Relaxed);
    }
    *ERROR.lock().unwrap() = None;
    let before = secure_input::on();
    let r = listen(Duration::from_secs(secs));
    let on = before || secure_input::on();
    *SECURE.lock().unwrap() = (on, if on { secure_input::holder() } else { None });
    *ERROR.lock().unwrap() = r.clone().err();
    RUNNING.store(false, Ordering::SeqCst);
    r
}

/// Starts a run of `secs` on its own thread. Returns false when one runs.
pub fn start(secs: u64) -> bool {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    std::thread::spawn(move || {
        if let Err(e) = count(secs) {
            crate::log!("keyboard diagnostic failed: {e}");
        }
    });
    true
}

/// Runs in the calling thread and returns the counts.
pub fn run(secs: u64) -> Result<Counts, String> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("a diagnostic is already running".into());
    }
    count(secs).map(|_| counts())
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
fn listen(d: Duration) -> Result<(), String> {
    let listener = handy_keys::KeyboardListener::new().map_err(|e| e.to_string())?;
    let end = std::time::Instant::now() + d;
    while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
        match listener.recv_timeout(left) {
            Ok(e) => {
                let count = match e.key {
                    Some(k) if k.to_string().to_lowercase().starts_with("mouse") => &MOUSE,
                    Some(_) if e.is_key_down => &KEY_DOWN,
                    Some(_) => &KEY_UP,
                    None => &MODS,
                };
                count.fetch_add(1, Ordering::Relaxed);
            }
            Err(handy_keys::Error::Timeout) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}
