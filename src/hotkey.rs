//! Global hotkeys, through one of Handy's three keyboard implementations:
//! `hook` (the default; it sees key releases, so hold-to-talk works),
//! `register_hotkey` (for machines that block hooks), or `none`
//! (drive hasty with `hasty --toggle-transcription` or a signal). Windows uses
//! a low-level keyboard hook and RegisterHotKey (hotkey/win.rs); Linux (X11)
//! and macOS register the shortcuts with the system (hotkey/unix.rs). The
//! `hook` mode also takes modifiers on their own and other keys that cannot
//! be registered (hotkey/keys.rs).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Instant;

use crate::config::Config;

mod keys;
#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as platform;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;

pub use keys::Capture;
#[cfg(target_os = "macos")]
pub use unix::stand_in;
pub use platform::install;
#[cfg(windows)]
pub use win::{on_hotkey, reinstall, OURS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Transcribe,
    PostProcess,
    /// To English, through `engine.translate_model`.
    Translate,
}

/// What a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Action(Action),
    Cancel,
}

#[derive(Debug)]
pub enum KeyEvent {
    Down(Action, Instant),
    Up(Instant),
    /// From the CLI: starts a latched recording, or finishes the running one.
    Toggle(Action, Instant),
    Cancel,
    /// The microphone went away during a take.
    Unplugged,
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
    pub translate: Combo,
    pub cancel: Combo,
}

impl Bindings {
    /// The shortcuts to register that start a take. Of two with the same
    /// keys, the first wins; an empty or disabled one has no key.
    pub fn takes(&self) -> impl Iterator<Item = (Combo, Action)> {
        let all = [(self.transcribe, Action::Transcribe), (self.post, Action::PostProcess), (self.translate, Action::Translate)];
        (0..all.len()).filter(move |&i| all[i].0.vk != 0 && all[..i].iter().all(|x| x.0 != all[i].0)).map(move |i| all[i])
    }
}

pub(crate) static BINDINGS: RwLock<Bindings> = RwLock::new(Bindings {
    transcribe: Combo { mods: 0, vk: 0 },
    post: Combo { mods: 0, vk: 0 },
    translate: Combo { mods: 0, vk: 0 },
    cancel: Combo { mods: 0, vk: 0 },
});
pub(crate) const HOOK: u8 = 0;
pub(crate) const REGISTER: u8 = 1;
pub(crate) const NONE: u8 = 2;
pub(crate) static MODE: AtomicU8 = AtomicU8::new(HOOK);

pub(crate) static TX: OnceLock<Mutex<Sender<KeyEvent>>> = OnceLock::new();
/// The worker sets this while it records; only then is the cancel key taken
/// from other apps, as in Handy.
pub static RECORDING: AtomicBool = AtomicBool::new(false);
/// Which action's key is physically held, so its key-up is swallowed too.
pub(crate) static HELD: Mutex<Option<(u32, Action)>> = Mutex::new(None);

/// The actions whose shortcut the system refused, which another app has, as
/// bits of `1 << action`.
static REFUSED: AtomicU8 = AtomicU8::new(0);

pub fn taken() -> u8 {
    REFUSED.load(Ordering::Relaxed)
}

/// Whether two shortcuts are the same keys, so only one of them works.
pub fn same(a: &str, b: &str) -> bool {
    match (parse(a), parse(b)) {
        (Ok(a), Ok(b)) => a == b,
        (Err(_), Err(_)) => matches!((keys::parse(a), keys::parse(b)), (Ok(a), Ok(b)) if a == b),
        _ => false,
    }
}

/// The shortcuts are global; tests that set them take turns.
#[cfg(test)]
static TESTS: Mutex<()> = Mutex::new(());

fn parse(s: &str) -> Result<Combo, String> {
    let mut c = Combo::default();
    for part in s.to_lowercase().split('+').map(str::trim) {
        match part {
            "ctrl" | "control" => c.mods |= CTRL,
            "shift" => c.mods |= SHIFT,
            "alt" | "option" | "opt" => c.mods |= ALT,
            "win" | "windows" | "super" | "meta" | "cmd" | "command" => c.mods |= WIN,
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
        "numlock" => 0x90,
        "printscreen" => 0x2C,
        "left" | "arrowleft" => 0x25,
        "up" | "arrowup" => 0x26,
        "right" | "arrowright" => 0x27,
        "down" | "arrowdown" => 0x28,
        // The US layout's punctuation keys, by symbol or by name.
        ";" | "semicolon" => 0xBA,
        "=" | "equal" | "equals" | "plus" => 0xBB,
        "," | "comma" => 0xBC,
        "-" | "minus" => 0xBD,
        "." | "period" => 0xBE,
        "/" | "slash" => 0xBF,
        "`" | "backquote" | "backtick" | "grave" => 0xC0,
        "[" | "bracketleft" | "openbracket" => 0xDB,
        "\\" | "backslash" => 0xDC,
        "]" | "bracketright" | "closebracket" => 0xDD,
        "'" | "quote" => 0xDE,
        "numpadmultiply" => 0x6A,
        "numpadadd" => 0x6B,
        "numpadsubtract" => 0x6D,
        "numpaddecimal" => 0x6E,
        "numpaddivide" => 0x6F,
        k if k.strip_prefix("numpad").is_some_and(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit()) => {
            0x60 + (k.as_bytes()[6] - b'0') as u32
        }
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

/// Applies the shortcuts. One that does not parse is left out, and the
/// others keep working. The post-processing one is taken from other apps
/// only while post-processing is on.
pub fn set_bindings(cfg: &Config) {
    let h = &cfg.hotkeys;
    let mode = match h.implementation.as_str() {
        "register_hotkey" => REGISTER,
        "none" => NONE,
        _ => HOOK,
    };
    MODE.store(mode, Ordering::Relaxed);
    // On Wayland nothing can be registered, so the watcher has them all.
    #[cfg(target_os = "linux")]
    let watch_all = std::env::var_os("WAYLAND_DISPLAY").is_some();
    #[cfg(not(target_os = "linux"))]
    let watch_all = false;
    let mut watched = Vec::new();
    let mut combo = |s: &str, slot: Slot| {
        if s.trim().is_empty() {
            return Combo::default();
        }
        let plain = parse(s);
        if watch_all || plain.is_err() {
            if let Ok(k) = keys::parse(s) {
                if !watched.iter().any(|(w, _)| *w == k) {
                    watched.push((k, slot));
                }
            }
        }
        plain.unwrap_or_else(|e| {
            if !watched.iter().any(|w| w.1 == slot) {
                crate::log!("hotkeys: {e}");
            }
            Combo::default()
        })
    };
    let b = Bindings {
        transcribe: combo(&h.transcribe, Slot::Action(Action::Transcribe)),
        post: if cfg.post_process.enabled { combo(&h.transcribe_post_process, Slot::Action(Action::PostProcess)) } else { Combo::default() },
        translate: combo(&h.transcribe_translate, Slot::Action(Action::Translate)),
        cancel: combo(&h.cancel, Slot::Cancel),
    };
    *BINDINGS.write().unwrap() = b;
    let cancel = watched.iter().find(|w| w.1 == Slot::Cancel).map(|w| w.0);
    let takes = watched.iter().filter_map(|&(k, s)| match s {
        Slot::Action(a) => Some((k, a)),
        Slot::Cancel => None,
    });
    keys::set(takes.collect(), cancel);
}

/// Registers the shortcuts the mode and state call for, on the main thread.
/// The cancel key is taken only while recording.
pub fn sync_registered(recording: bool) {
    keys::sync(recording);
    platform::sync_registered(recording);
}

/// Lets hasty's own keys through while it sends some.
pub fn pass_keys() {
    keys::pass_keys();
}

/// Holds the settings panel's capture: true releases every shortcut.
pub fn set_suspended(on: bool) {
    keys::suspend(on);
    #[cfg(unix)]
    unix::suspend(on);
    sync_registered(RECORDING.load(Ordering::Relaxed));
}

pub(crate) fn send(e: KeyEvent) {
    if let Some(tx) = TX.get() {
        let _ = tx.lock().unwrap().send(e);
    }
}

/// Whether the shortcut of `action` holds a modifier down with its key.
pub fn has_modifiers(action: Action) -> bool {
    let b = BINDINGS.read().unwrap();
    let c = match action {
        Action::Transcribe => b.transcribe,
        Action::PostProcess => b.post,
        Action::Translate => b.translate,
    };
    c.mods != 0 || keys::has_modifiers(action)
}

/// Whether only the `hook` implementation can take this shortcut.
pub fn needs_hook(s: &str) -> bool {
    parse(s).is_err() && keys::parse(s).is_ok()
}

/// How many of the shortcuts macOS Secure Input keeps from hasty, or leaves
/// it only with either side's modifier.
pub fn quiet_under_secure_input(cfg: &Config) -> usize {
    let h = &cfg.hotkeys;
    if !matches!(h.implementation.as_str(), "register_hotkey" | "none") {
        let post = if cfg.post_process.enabled { h.transcribe_post_process.as_str() } else { "" };
        let hidden = |s: &&str| parse(s).is_err() && keys::quiet_under_secure_input(s);
        return [h.transcribe.as_str(), post, h.transcribe_translate.as_str()].iter().filter(|s| hidden(s)).count();
    }
    0
}

/// Turns a combo typed in the settings panel into the config spelling.
pub fn normalize(s: &str) -> Result<String, String> {
    parse(s).map(drop).or_else(|e| keys::parse(s).map(drop).map_err(|_| e))?;
    Ok(s.to_lowercase().replace(' ', ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_what_secure_input_hides() {
        let mut c = Config::default();
        c.hotkeys.implementation = "hook".into();
        c.hotkeys.transcribe = "ctrl+space".into();
        c.hotkeys.transcribe_post_process = "alt_right+e".into();
        c.hotkeys.transcribe_translate = "fn+space".into();
        c.post_process.enabled = false;
        assert_eq!(quiet_under_secure_input(&c), 1);
        c.post_process.enabled = true;
        assert_eq!(quiet_under_secure_input(&c), 2);
        c.hotkeys.implementation = "register_hotkey".into();
        assert_eq!(quiet_under_secure_input(&c), 0);
    }

    fn combo(s: &str) -> (u8, u32) {
        parse(s).map(|c| (c.mods, c.vk)).unwrap()
    }

    #[test]
    fn handys_key_names() {
        assert_eq!(combo("option+space"), (ALT, 0x20));
        assert_eq!(combo("Command + Shift + ,"), (WIN | SHIFT, 0xBC));
        assert_eq!(combo("ctrl+numpad7"), (CTRL, 0x67));
        assert_eq!(combo("ctrl+left"), (CTRL, 0x25));
        assert_eq!(combo("f24"), (0, 0x87));
        assert!(parse("ctrl").is_err());
        assert!(parse("numpad").is_err());
        assert!(parse("ctrl+banana").is_err());
    }

    #[test]
    fn a_bad_shortcut_leaves_the_others() {
        let _one = TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = Config::default();
        c.hotkeys.transcribe = "f22".into();
        c.hotkeys.transcribe_post_process = "banana".into();
        c.post_process.enabled = true;
        set_bindings(&c);
        assert_eq!(BINDINGS.read().unwrap().transcribe.vk, 0x85);
        assert_eq!(BINDINGS.read().unwrap().post.vk, 0);
        c.hotkeys.transcribe_post_process = "ctrl_right".into();
        set_bindings(&c);
        assert_eq!(BINDINGS.read().unwrap().post.vk, 0);
        assert!(has_modifiers(Action::PostProcess) && !has_modifiers(Action::Transcribe));
        c.hotkeys.transcribe_post_process = "f23".into();
        set_bindings(&c);
        assert_eq!(BINDINGS.read().unwrap().post.vk, 0x86);
        c.post_process.enabled = false;
        set_bindings(&c);
        assert_eq!(BINDINGS.read().unwrap().post.vk, 0);
    }

    #[test]
    fn tells_equal_shortcuts() {
        assert!(same("ctrl+space", "Control + Space") && same("ctrl_right", "ctrl_right"));
        assert!(!same("ctrl+space", "shift+space") && !same("ctrl_right", "ctrl_left") && !same("", "") && !same("f22", "ctrl_right"));
    }

    #[test]
    fn equal_shortcuts_register_once() {
        let key = |vk| Combo { mods: 0, vk };
        let b = Bindings { transcribe: key(1), post: key(2), translate: key(1), cancel: key(3) };
        assert_eq!(b.takes().map(|(c, a)| (c.vk, a)).collect::<Vec<_>>(), [(1, Action::Transcribe), (2, Action::PostProcess)]);
        let b = Bindings { transcribe: key(1), ..Default::default() };
        assert_eq!(b.takes().map(|(_, a)| a).collect::<Vec<_>>(), [Action::Transcribe]);
    }
}
