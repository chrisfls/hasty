//! Global hotkeys, through one of Handy's three keyboard implementations:
//! a low-level keyboard hook (the default; it sees key releases, so
//! hold-to-talk works), RegisterHotKey (no hook, toggle only, for machines
//! that block hooks), or none (drive hasty with `hasty --toggle-transcription`).
//! The hook only compares a few integers and posts to a channel, so it never
//! stalls typing.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Instant;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::config::Hotkeys;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Transcribe,
    PostProcess,
}

#[derive(Debug)]
pub enum KeyEvent {
    Down(Action, Instant),
    Up(Action, Instant),
    /// From the CLI: starts a latched recording, or finishes the running one.
    Toggle(Action, Instant),
    Cancel,
}

const CTRL: u8 = 1;
const SHIFT: u8 = 2;
const ALT: u8 = 4;
const WIN: u8 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Combo {
    mods: u8,
    vk: u32,
}

#[derive(Default)]
struct Bindings {
    transcribe: Combo,
    post: Combo,
    cancel: Combo,
}

static BINDINGS: RwLock<Bindings> = RwLock::new(Bindings {
    transcribe: Combo { mods: 0, vk: 0 },
    post: Combo { mods: 0, vk: 0 },
    cancel: Combo { mods: 0, vk: 0 },
});
const HOOK: u8 = 0;
const REGISTER: u8 = 1;
const NONE: u8 = 2;
static MODE: AtomicU8 = AtomicU8::new(HOOK);

static TX: OnceLock<Mutex<Sender<KeyEvent>>> = OnceLock::new();
/// The worker sets this while a recording runs; only then is the cancel key
/// taken from other apps.
pub static RECORDING: AtomicBool = AtomicBool::new(false);
/// Which action's key is physically held, so its key-up is swallowed too.
static HELD: Mutex<Option<(u32, Action)>> = Mutex::new(None);

fn parse(s: &str) -> Result<Combo, String> {
    let mut c = Combo::default();
    for part in s.to_lowercase().split('+').map(str::trim) {
        match part {
            "ctrl" | "control" => c.mods |= CTRL,
            "shift" => c.mods |= SHIFT,
            "alt" => c.mods |= ALT,
            "win" | "super" | "meta" => c.mods |= WIN,
            k => c.vk = vk_of(k).ok_or_else(|| format!("unknown key '{k}' in '{s}'"))?,
        }
    }
    if c.vk == 0 {
        return Err(format!("no key in '{s}'"));
    }
    Ok(c)
}

fn vk_of(k: &str) -> Option<u32> {
    Some(match k {
        "space" => 0x20,
        "escape" | "esc" => 0x1B,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "backspace" => 0x08,
        "insert" => 0x2D,
        "delete" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "pause" => 0x13,
        "capslock" => 0x14,
        "scrolllock" => 0x91,
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.to_ascii_uppercase().as_bytes()[0] as u32,
        k if k.starts_with('f') => {
            let n: u32 = k[1..].parse().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            0x6F + n
        }
        _ => return None,
    })
}

pub fn set_bindings(h: &Hotkeys) -> Result<(), String> {
    let mode = match h.implementation.as_str() {
        "register_hotkey" => REGISTER,
        "none" => NONE,
        _ => HOOK,
    };
    MODE.store(mode, Ordering::Relaxed);
    let b = Bindings {
        transcribe: parse(&h.transcribe)?,
        post: parse(&h.transcribe_post_process)?,
        cancel: parse(&h.cancel)?,
    };
    *BINDINGS.write().unwrap() = b;
    Ok(())
}

/// Installs the hook on the calling thread, which must pump messages.
pub fn install(tx: Sender<KeyEvent>) {
    let _ = TX.set(Mutex::new(tx));
    unsafe {
        let _: HHOOK = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0).expect("keyboard hook");
    }
}

fn mods_now() -> u8 {
    let down = |vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe {
        GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000 != 0
    };
    let mut m = 0;
    if down(VK_CONTROL) {
        m |= CTRL;
    }
    if down(VK_SHIFT) {
        m |= SHIFT;
    }
    if down(VK_MENU) {
        m |= ALT;
    }
    if down(VK_LWIN) || down(VK_RWIN) {
        m |= WIN;
    }
    m
}

fn send(e: KeyEvent) {
    if let Some(tx) = TX.get() {
        let _ = tx.lock().unwrap().send(e);
    }
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        // Our own SendInput (the paste) must pass through untouched.
        if kb.flags & LLKHF_INJECTED == Default::default() && handle(kb.vkCode, wparam.0 as u32) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// True when the key is ours and must not reach the focused app.
fn handle(vk: u32, msg: u32) -> bool {
    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    let mut held = HELD.lock().unwrap();
    if let Some((hvk, action)) = *held {
        if hvk == vk {
            if up {
                *held = None;
                send(KeyEvent::Up(action, Instant::now()));
            }
            return true; // swallow auto-repeat and the release
        }
    }
    if !down || MODE.load(Ordering::Relaxed) != HOOK {
        return false;
    }
    let b = BINDINGS.read().unwrap();
    let m = mods_now();
    let now = Combo { mods: m, vk };
    if (now == b.transcribe || now == b.post) && !settings_focused() {
        let action = if now == b.post { Action::PostProcess } else { Action::Transcribe };
        *held = Some((vk, action));
        send(KeyEvent::Down(action, Instant::now()));
        return true;
    }
    if RECORDING.load(Ordering::Relaxed) && now == b.cancel {
        send(KeyEvent::Cancel);
        return true;
    }
    false
}

const ID_TRANSCRIBE: i32 = 1;
const ID_POST: i32 = 2;
const ID_CANCEL: i32 = 3;

/// In the register_hotkey mode, (re)registers the shortcuts on the calling
/// thread, which must be the one that pumps WM_HOTKEY. The cancel key is held
/// only while recording, like the hook does. Other modes unregister them all.
pub fn sync_registered(recording: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    };
    unsafe {
        for id in [ID_TRANSCRIBE, ID_POST, ID_CANCEL] {
            let _ = UnregisterHotKey(None, id);
        }
    }
    if MODE.load(Ordering::Relaxed) != REGISTER {
        return;
    }
    let b = BINDINGS.read().unwrap();
    let mut wanted = vec![(ID_TRANSCRIBE, b.transcribe)];
    if b.post != b.transcribe {
        wanted.push((ID_POST, b.post));
    }
    if recording {
        wanted.push((ID_CANCEL, b.cancel));
    }
    for (id, c) in wanted {
        let mut m = MOD_NOREPEAT;
        for (bit, flag) in [(CTRL, MOD_CONTROL), (SHIFT, MOD_SHIFT), (ALT, MOD_ALT), (WIN, MOD_WIN)] {
            if c.mods & bit != 0 {
                m |= flag;
            }
        }
        if let Err(e) = unsafe { RegisterHotKey(None, id, m, c.vk) } {
            crate::log!("hotkeys: could not register shortcut {id}: {e} (another app may own it)");
        }
    }
}

/// A WM_HOTKEY from sync_registered's shortcuts.
pub fn on_hotkey(id: usize) {
    match id as i32 {
        ID_CANCEL => send(KeyEvent::Cancel),
        ID_TRANSCRIBE if !settings_focused() => send(KeyEvent::Toggle(Action::Transcribe, Instant::now())),
        ID_POST if !settings_focused() => send(KeyEvent::Toggle(Action::PostProcess, Instant::now())),
        _ => {}
    }
}

/// True while the settings panel has focus, so you can record a new hotkey
/// there instead of starting a recording.
fn settings_focused() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};
    let mut buf = [0u16; 32];
    let n = unsafe { GetWindowTextW(GetForegroundWindow(), &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n]) == crate::settings::TITLE
}

/// Turns a combo typed in the settings panel into the config spelling.
pub fn normalize(s: &str) -> Result<String, String> {
    parse(s).map(|_| s.to_lowercase().replace(' ', ""))
}
