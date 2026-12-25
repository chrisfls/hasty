//! Windows: a low-level keyboard hook, or RegisterHotKey. The hook only
//! compares a few integers and posts to a channel, so it never stalls typing.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::{send, Action, Combo, KeyEvent, ALT, BINDINGS, CTRL, HELD, HOOK, MODE, RECORDING, REFUSED, REGISTER, SHIFT, TX, WIN};

/// In `dwExtraInfo` of the keys hasty sends. Those of other programs, such as
/// a remapper's or a remote desktop's, are shortcuts like any other.
pub const OURS: usize = 0x6861_7374;

static INSTALLED: AtomicIsize = AtomicIsize::new(0);
/// The cancel key, from the press that cancelled until its release.
static CANCELLED: AtomicU32 = AtomicU32::new(0);

/// Installs the hook on the calling thread, which must pump messages.
pub fn install(tx: Sender<KeyEvent>) {
    let _ = TX.set(Mutex::new(tx));
    let h = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) }.expect("keyboard hook");
    INSTALLED.store(h.0 as isize, Ordering::Relaxed);
}

/// Installs the hook anew: Windows can drop it without a word around sleep and
/// a locked screen. On the thread that installed it.
pub fn reinstall() {
    if INSTALLED.load(Ordering::Relaxed) == 0 {
        return;
    }
    match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) } {
        Ok(h) => {
            let old = INSTALLED.swap(h.0 as isize, Ordering::Relaxed);
            let _ = unsafe { UnhookWindowsHookEx(HHOOK(old as *mut _)) };
            crate::log!("keyboard hook installed anew");
        }
        Err(e) => crate::log!("cannot install the keyboard hook anew: {e}"),
    }
    // The release of a key held before went to the other desktop.
    CANCELLED.store(0, Ordering::Relaxed);
    if HELD.lock().unwrap().take().is_some() {
        send(KeyEvent::Up(Instant::now()));
    }
}

/// An app that saw only Alt or Win go down and up opens its menu, or the Start
/// menu. A key that means nothing, in between, prevents that.
fn mask_modifiers() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY};
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), dwFlags: flags, dwExtraInfo: OURS, ..Default::default() } },
    };
    unsafe { SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], std::mem::size_of::<INPUT>() as i32) };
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

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        // Our own SendInput (the paste) must pass through untouched.
        if kb.dwExtraInfo != OURS && handle(kb.vkCode, wparam.0 as u32) {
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
    if let Some((hvk, _)) = *held {
        if hvk == vk {
            if up {
                *held = None;
                send(KeyEvent::Up(Instant::now()));
            }
            return true; // swallow auto-repeat and the release
        }
    }
    if CANCELLED.load(Ordering::Relaxed) == vk {
        if up {
            CANCELLED.store(0, Ordering::Relaxed);
        }
        return true;
    }
    if !down || MODE.load(Ordering::Relaxed) != HOOK {
        return false;
    }
    let b = BINDINGS.read().unwrap();
    let m = mods_now();
    let now = Combo { mods: m, vk };
    // Of two with the same keys, the translate shortcut gives way.
    let action = [(b.post, Action::PostProcess), (b.transcribe, Action::Transcribe), (b.translate, Action::Translate)]
        .into_iter()
        .find(|(c, _)| *c == now)
        .map(|(_, a)| a);
    if let Some(action) = action.filter(|_| !settings_focused()) {
        *held = Some((vk, action));
        send(KeyEvent::Down(action, Instant::now()));
        if m & (ALT | WIN) != 0 {
            mask_modifiers();
        }
        return true;
    }
    if RECORDING.load(Ordering::Relaxed) && now == b.cancel {
        CANCELLED.store(vk, Ordering::Relaxed);
        send(KeyEvent::Cancel);
        return true;
    }
    false
}

const ID_TRANSCRIBE: i32 = 1;
const ID_POST: i32 = 2;
const ID_CANCEL: i32 = 3;
const ID_TRANSLATE: i32 = 4;

/// In the register_hotkey mode, (re)registers the shortcuts on the calling
/// thread, which must be the one that pumps WM_HOTKEY. The cancel key is held
/// only while recording, like the hook does. Other modes unregister them all.
pub fn sync_registered(recording: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    };
    unsafe {
        for id in [ID_TRANSCRIBE, ID_POST, ID_CANCEL, ID_TRANSLATE] {
            let _ = UnregisterHotKey(None, id);
        }
    }
    REFUSED.store(0, Ordering::Relaxed);
    if MODE.load(Ordering::Relaxed) != REGISTER {
        return;
    }
    let b = BINDINGS.read().unwrap();
    let id_of = |a| match a {
        Action::Transcribe => ID_TRANSCRIBE,
        Action::PostProcess => ID_POST,
        Action::Translate => ID_TRANSLATE,
    };
    let mut wanted: Vec<(i32, Combo, u8)> = b.takes().map(|(c, a)| (id_of(a), c, 1 << a as u8)).collect();
    if recording && b.cancel.vk != 0 {
        wanted.push((ID_CANCEL, b.cancel, 0));
    }
    for (id, c, bit) in wanted {
        let mut m = MOD_NOREPEAT;
        for (held, flag) in [(CTRL, MOD_CONTROL), (SHIFT, MOD_SHIFT), (ALT, MOD_ALT), (WIN, MOD_WIN)] {
            if c.mods & held != 0 {
                m |= flag;
            }
        }
        if let Err(e) = unsafe { RegisterHotKey(None, id, m, c.vk) } {
            crate::log!("hotkeys: could not register shortcut {id}: {e} (another app may own it)");
            REFUSED.fetch_or(bit, Ordering::Relaxed);
        }
    }
}

/// A WM_HOTKEY from sync_registered's shortcuts. It says nothing of the
/// release, so a thread looks for that.
pub fn on_hotkey(id: usize) {
    let action = match id as i32 {
        ID_CANCEL => return send(KeyEvent::Cancel),
        ID_TRANSCRIBE => Action::Transcribe,
        ID_POST => Action::PostProcess,
        ID_TRANSLATE => Action::Translate,
        _ => return,
    };
    let Some((c, _)) = BINDINGS.read().unwrap().takes().find(|t| t.1 == action) else { return };
    if settings_focused() {
        return;
    }
    send(KeyEvent::Down(action, Instant::now()));
    std::thread::spawn(move || {
        while unsafe { GetAsyncKeyState(c.vk as i32) } as u16 & 0x8000 != 0 {
            std::thread::sleep(Duration::from_millis(15));
        }
        send(KeyEvent::Up(Instant::now()));
    });
}

/// True while the settings panel has focus, so you can record a new hotkey
/// there instead of starting a recording.
fn settings_focused() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};
    let mut buf = [0u16; 32];
    let n = unsafe { GetWindowTextW(GetForegroundWindow(), &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n]) == crate::settings::TITLE
}

