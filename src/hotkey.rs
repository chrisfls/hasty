//! Global hotkeys, through one of Handy's three keyboard implementations:
//! `hook` (the default; it sees key releases, so hold-to-talk works),
//! `register_hotkey` (toggle only, for machines that block hooks), or `none`
//! (drive hasty with `hasty --toggle-transcription` or a signal). Windows uses
//! a low-level keyboard hook and RegisterHotKey (hotkey/win.rs); Linux (X11)
//! and macOS register the shortcuts with the system (hotkey/unix.rs).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Instant;

use crate::config::Hotkeys;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{install, on_hotkey, sync_registered};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{install, set_suspended, sync_registered};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Transcribe,
    PostProcess,
}

#[derive(Debug)]
pub enum KeyEvent {
    Down(Action, Instant),
    Up(Instant),
    /// From the CLI: starts a latched recording, or finishes the running one.
    Toggle(Action, Instant),
    Cancel,
}

pub(crate) const CTRL: u8 = 1;
pub(crate) const SHIFT: u8 = 2;
pub(crate) const ALT: u8 = 4;
pub(crate) const WIN: u8 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Combo {
    pub mods: u8,
    pub vk: u32,
}

#[derive(Default)]
pub(crate) struct Bindings {
    pub transcribe: Combo,
    pub post: Combo,
    pub cancel: Combo,
}

pub(crate) static BINDINGS: RwLock<Bindings> = RwLock::new(Bindings {
    transcribe: Combo { mods: 0, vk: 0 },
    post: Combo { mods: 0, vk: 0 },
    cancel: Combo { mods: 0, vk: 0 },
});
pub(crate) const HOOK: u8 = 0;
pub(crate) const REGISTER: u8 = 1;
pub(crate) const NONE: u8 = 2;
pub(crate) static MODE: AtomicU8 = AtomicU8::new(HOOK);

pub(crate) static TX: OnceLock<Mutex<Sender<KeyEvent>>> = OnceLock::new();
/// The worker sets this while a recording runs; only then is the cancel key
/// taken from other apps.
pub static RECORDING: AtomicBool = AtomicBool::new(false);
/// Which action's key is physically held, so its key-up is swallowed too.
pub(crate) static HELD: Mutex<Option<(u32, Action)>> = Mutex::new(None);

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

pub(crate) fn vk_of(k: &str) -> Option<u32> {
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

pub(crate) fn send(e: KeyEvent) {
    if let Some(tx) = TX.get() {
        let _ = tx.lock().unwrap().send(e);
    }
}

/// Turns a combo typed in the settings panel into the config spelling.
pub fn normalize(s: &str) -> Result<String, String> {
    parse(s).map(|_| s.to_lowercase().replace(' ', ""))
}
