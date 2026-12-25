//! Linux (X11) and macOS: the shortcuts are registered with the system through
//! global-hotkey (XGrabKey on X11, Carbon hot keys on macOS). Both report the
//! press and the release, so hold-to-talk works.
//! Every call here runs on the main thread, which macOS requires.

use std::cell::RefCell;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::Instant;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use super::{send, Combo, KeyEvent, Slot, ALT, BINDINGS, CTRL, HELD, HOOK, MODE, NONE, REFUSED, SHIFT, TX, WIN};

thread_local! {
    static MANAGER: RefCell<Option<GlobalHotKeyManager>> = const { RefCell::new(None) };
    static REGISTERED: RefCell<Vec<HotKey>> = const { RefCell::new(Vec::new()) };
}

/// Hot key id to what it does, read by the event handler's thread.
static SLOTS: Mutex<Vec<(u32, Slot)>> = Mutex::new(Vec::new());
/// Set while the settings panel captures a new shortcut, so the combo reaches it.
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// Set while macOS keeps the keys from the watcher (secure_input.rs), so its
/// shortcuts are registered here as far as they can be.
static STAND_IN: AtomicBool = AtomicBool::new(false);

pub fn install(tx: Sender<KeyEvent>) {
    let _ = TX.set(Mutex::new(tx));
    match GlobalHotKeyManager::new() {
        Ok(m) => MANAGER.with(|c| *c.borrow_mut() = Some(m)),
        Err(e) => {
            crate::log!("hotkeys: {e}; use `hasty --toggle-transcription` or SIGUSR2 instead");
            return;
        }
    }
    GlobalHotKeyEvent::set_event_handler(Some(on_event));
}

fn on_event(e: GlobalHotKeyEvent) {
    let slot = SLOTS.lock().unwrap().iter().find(|(id, _)| *id == e.id()).map(|(_, s)| *s);
    let Some(slot) = slot else { return };
    match (slot, e.state()) {
        (Slot::Cancel, HotKeyState::Pressed) => send(KeyEvent::Cancel),
        (Slot::Action(a), HotKeyState::Pressed) => {
            *HELD.lock().unwrap() = Some((e.id(), a));
            send(KeyEvent::Down(a, Instant::now()));
        }
        (Slot::Action(_), HotKeyState::Released) => {
            let mut held = HELD.lock().unwrap();
            if held.is_some_and(|(id, _)| id == e.id()) {
                *held = None;
                send(KeyEvent::Up(Instant::now()));
            }
        }
        _ => {}
    }
}

pub fn suspend(on: bool) {
    SUSPENDED.store(on, Ordering::Relaxed);
}

/// Whether to stand in for the watcher. One in use goes on until it is let
/// go, or its release would be missed.
#[cfg(target_os = "macos")]
pub fn stand_in(on: bool, recording: bool) {
    if (on || HELD.lock().unwrap().is_none()) && STAND_IN.swap(on, Ordering::Relaxed) != on {
        crate::log!("hotkeys: Secure Input is {}", if on { "on; registering the shortcuts it hides with either side's modifier" } else { "off" });
        sync_registered(recording);
    }
}

fn hotkey_of(c: Combo) -> Option<HotKey> {
    let mut m = Modifiers::empty();
    for (bit, flag) in [(CTRL, Modifiers::CONTROL), (SHIFT, Modifiers::SHIFT), (ALT, Modifiers::ALT), (WIN, Modifiers::SUPER)] {
        if c.mods & bit != 0 {
            m |= flag;
        }
    }
    let name = match c.vk {
        0x20 => "Space".to_string(),
        0x1B => "Escape".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x08 => "Backspace".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x13 => "Pause".into(),
        0x14 => "CapsLock".into(),
        0x91 => "ScrollLock".into(),
        0x90 => "NumLock".into(),
        0x2C => "PrintScreen".into(),
        0x25 => "ArrowLeft".into(),
        0x26 => "ArrowUp".into(),
        0x27 => "ArrowRight".into(),
        0x28 => "ArrowDown".into(),
        0xBA => "Semicolon".into(),
        0xBB => "Equal".into(),
        0xBC => "Comma".into(),
        0xBD => "Minus".into(),
        0xBE => "Period".into(),
        0xBF => "Slash".into(),
        0xC0 => "Backquote".into(),
        0xDB => "BracketLeft".into(),
        0xDC => "Backslash".into(),
        0xDD => "BracketRight".into(),
        0xDE => "Quote".into(),
        0x6A => "NumpadMultiply".into(),
        0x6B => "NumpadAdd".into(),
        0x6D => "NumpadSubtract".into(),
        0x6E => "NumpadDecimal".into(),
        0x6F => "NumpadDivide".into(),
        v @ 0x60..=0x69 => format!("Numpad{}", v - 0x60),
        v @ 0x30..=0x39 => format!("Digit{}", v - 0x30),
        v @ 0x41..=0x5A => format!("Key{}", v as u8 as char),
        v @ 0x70..=0x87 => format!("F{}", v - 0x6F),
        _ => return None,
    };
    Code::from_str(&name).ok().map(|k| HotKey::new(Some(m), k))
}

/// Registers the shortcuts the mode and state call for: those that start a
/// take always, cancel only while recording, none in the `none` mode or while the
/// panel captures a shortcut. Leaves those that stay alone: one registered
/// again while it is held would miss its release.
pub fn sync_registered(recording: bool) {
    MANAGER.with(|mgr| {
        let mgr = mgr.borrow();
        let Some(mgr) = mgr.as_ref() else { return };
        let mut wanted = Vec::new();
        if MODE.load(Ordering::Relaxed) != NONE && !SUSPENDED.load(Ordering::Relaxed) && !watched_instead() {
            let b = BINDINGS.read().unwrap();
            wanted.extend(b.takes().map(|(c, a)| (c, Slot::Action(a))));
            if recording {
                wanted.push((b.cancel, Slot::Cancel));
            }
            if STAND_IN.load(Ordering::Relaxed) && MODE.load(Ordering::Relaxed) == HOOK {
                for (c, slot) in super::keys::stand_ins() {
                    if (recording || slot != Slot::Cancel) && wanted.iter().all(|w| w.0 != c) {
                        wanted.push((c, slot));
                    }
                }
            }
        }
        // An empty or disabled shortcut has no key.
        let wanted: Vec<(HotKey, Slot)> = wanted.into_iter().filter_map(|(c, slot)| Some((hotkey_of(c)?, slot))).collect();
        REGISTERED.with(|reg| {
            let mut reg = reg.borrow_mut();
            reg.retain(|hk| {
                let stays = wanted.iter().any(|(w, _)| w.id() == hk.id());
                if !stays {
                    let _ = mgr.unregister(*hk);
                }
                stays
            });
            *SLOTS.lock().unwrap() = wanted.iter().map(|(hk, slot)| (hk.id(), *slot)).collect();
            if !SUSPENDED.load(Ordering::Relaxed) {
                REFUSED.store(0, Ordering::Relaxed);
            }
            for (hk, slot) in wanted {
                if reg.iter().any(|r| r.id() == hk.id()) {
                    continue;
                }
                match mgr.register(hk) {
                    Ok(()) => reg.push(hk),
                    Err(e) => {
                        crate::log!("hotkeys: could not register {}: {e} (another app may own it)", hk.into_string());
                        if let Slot::Action(a) = slot {
                            REFUSED.fetch_or(1 << a as u8, Ordering::Relaxed);
                        }
                    }
                }
            }
        });
    });
}

/// On Wayland the watcher has every shortcut. X11 would see them a second
/// time while one of its programs has the focus.
fn watched_instead() -> bool {
    #[cfg(target_os = "linux")]
    return std::env::var_os("WAYLAND_DISPLAY").is_some() && super::keys::running();
    #[cfg(not(target_os = "linux"))]
    false
}
