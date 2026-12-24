//! The shortcuts that the system cannot register: modifiers on their own, the
//! left or right one only, `fn`, media keys and mouse buttons. Handy's own
//! key library watches the keyboard for them: a hook on Windows, an event tap
//! on macOS (with the Accessibility permission) and /dev/input on Linux. On
//! Wayland, where nothing can be registered, it watches for every shortcut.
//! It runs only while one is set.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use handy_keys::{BlockingHotkeys, Hotkey, Key, KeyEvent as Raw, KeyboardListener, Modifiers};

use super::{send, Action, KeyEvent, Slot, HELD, HOOK, MODE};

#[derive(Default)]
struct Watch {
    takes: Vec<(Hotkey, Action)>,
    cancel: Option<Hotkey>,
    /// What to act on now: the takes, and cancel during one.
    now: Vec<(Hotkey, Slot)>,
    /// While a watcher runs, what it keeps from other programs.
    running: Option<BlockingHotkeys>,
    /// The last error, so that the log has it once.
    error: String,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
/// Set while the settings panel captures a new shortcut.
static SUSPENDED: AtomicBool = AtomicBool::new(false);

fn with<T>(f: impl FnOnce(&mut Watch) -> T) -> T {
    f(WATCH.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}

/// A shortcut in hasty's names or Handy's.
pub fn parse(s: &str) -> Result<Hotkey, String> {
    let names: Vec<String> = s.to_lowercase().split('+').map(|k| their_name(k.trim())).collect();
    let h: Hotkey = names.join("+").parse().map_err(|e| format!("'{s}': {e}"))?;
    Ok(if brings_fn(h.key) { Hotkey { modifiers: h.modifiers | Modifiers::FN, ..h } } else { h })
}

/// Whether macOS reports `fn` with this key though nobody holds it, as it
/// does for the function and navigation keys.
fn brings_fn(key: Option<Key>) -> bool {
    use Key::*;
    let of_macos = matches!(
        key,
        Some(F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12 | F13 | F14 | F15 | F16 | F17 | F18 | F19)
            | Some(LeftArrow | RightArrow | UpArrow | DownArrow | Home | End | PageUp | PageDown | ForwardDelete | Insert)
    );
    cfg!(target_os = "macos") && of_macos
}

/// `h` without the `fn` that its key brings along.
fn without_its_fn(h: Hotkey) -> Hotkey {
    if brings_fn(h.key) { Hotkey { modifiers: h.modifiers & !Modifiers::FN, ..h } } else { h }
}

/// Handy's library calls Backspace "delete", as Macs do.
fn their_name(k: &str) -> String {
    match k {
        "delete" => "forwarddelete",
        "arrowleft" => "left",
        "arrowup" => "up",
        "arrowright" => "right",
        "arrowdown" => "down",
        "plus" => "equal",
        "backquote" => "grave",
        "bracketleft" | "openbracket" => "leftbracket",
        "bracketright" | "closebracket" => "rightbracket",
        "numpadadd" => "keypadplus",
        "numpadsubtract" => "keypadminus",
        k => return k.replace("numpad", "keypad"),
    }
    .into()
}

/// The config's spelling of what the watcher saw.
fn our_name(h: Hotkey) -> String {
    let h = without_its_fn(h);
    let (mods, key) = match h.key {
        None => return h.to_handy_string(),
        Some(k) => (Hotkey { key: None, ..h }.to_handy_string(), k),
    };
    let key = match key {
        Key::Delete => "backspace".into(),
        Key::ForwardDelete => "delete".into(),
        k => k.to_string().to_lowercase().replace("keypad", "numpad"),
    };
    if mods.is_empty() { key } else { format!("{mods}+{key}") }
}

pub fn set(takes: Vec<(Hotkey, Action)>, cancel: Option<Hotkey>) {
    with(|w| (w.takes, w.cancel) = (takes, cancel));
}

/// Whether Secure Input hides `h` from the watcher: its keys do not come
/// then, while modifiers and mouse buttons do.
fn goes_quiet(h: &Hotkey) -> bool {
    h.key.is_some_and(|k| !k.to_string().to_lowercase().starts_with("mouse"))
}

pub fn quiet_under_secure_input(s: &str) -> bool {
    parse(s).is_ok_and(|h| goes_quiet(&h))
}

/// The shortcuts Secure Input hides, as near as the system can register
/// them: with either side's modifier. One with `fn` has no such form.
#[cfg(unix)]
pub fn stand_ins() -> Vec<(super::Combo, Slot)> {
    let near = |h: Hotkey| super::parse(&our_name(Hotkey { modifiers: either_side(h.modifiers), ..h })).ok();
    with(|w| {
        let all = w.takes.iter().map(|&(h, a)| (h, Slot::Action(a))).chain(w.cancel.map(|h| (h, Slot::Cancel)));
        all.map(|(h, s)| (without_its_fn(h), s)).filter(|(h, _)| goes_quiet(h) && !h.modifiers.contains(Modifiers::FN)).filter_map(|(h, s)| Some((near(h)?, s))).collect()
    })
}

pub fn has_modifiers(action: Action) -> bool {
    with(|w| w.takes.iter().any(|(h, a)| *a == action && !h.modifiers.is_empty()))
}

pub fn suspend(on: bool) {
    SUSPENDED.store(on, Ordering::Relaxed);
}

/// Starts or stops the watcher, and tells it what to act on.
pub fn sync(recording: bool) {
    with(|w| {
        w.now.clear();
        if MODE.load(Ordering::Relaxed) == HOOK && !SUSPENDED.load(Ordering::Relaxed) {
            w.now.extend(w.takes.iter().map(|&(h, a)| (h, Slot::Action(a))));
            if recording {
                w.now.extend(w.cancel.map(|h| (h, Slot::Cancel)));
            }
        }
        if w.running.is_none() && wanted(w) {
            start(w);
        }
        block(w);
    });
}

/// Keeps the shortcuts from other programs, except while hasty sends keys.
pub fn pass_keys() {
    with(|w| block(w));
}

fn block(w: &Watch) {
    if let Some(block) = &w.running {
        *block.lock().unwrap() = w.now.iter().map(|n| n.0).filter(|_| !crate::output::typing()).collect();
    }
}

/// Whether it is watching, so that nothing else has to take its shortcuts.
#[cfg(target_os = "linux")]
pub fn running() -> bool {
    with(|w| w.running.is_some())
}

fn wanted(w: &Watch) -> bool {
    MODE.load(Ordering::Relaxed) == HOOK && (!w.takes.is_empty() || w.cancel.is_some())
}

fn start(w: &mut Watch) {
    let block: BlockingHotkeys = Arc::new(Mutex::new(HashSet::new()));
    // On Linux keeping the keys from other programs needs /dev/uinput too.
    let listener = KeyboardListener::new_with_blocking(block.clone()).or_else(|e| {
        crate::debug!("hotkeys: other programs will see the shortcuts too: {e}");
        KeyboardListener::new()
    });
    match listener {
        Ok(l) => {
            w.running = Some(block);
            w.error.clear();
            std::thread::spawn(move || watch(l));
        }
        Err(e) => {
            let e = e.to_string();
            if w.error != e {
                crate::log!("hotkeys: cannot watch the keyboard: {e}");
                w.error = e;
            }
        }
    }
}

fn watch(l: KeyboardListener) {
    let mut down = Vec::new();
    loop {
        match l.recv_timeout(Duration::from_millis(500)) {
            Ok(e) => {
                let now = with(|w| w.now.clone());
                on_key(&e, &now, &mut down, crate::output::typing(), |slot, pressed| fire(slot, pressed));
            }
            Err(handy_keys::Error::Timeout) => {}
            // It died; the next sync starts another.
            Err(_) => {
                with(|w| w.running = None);
                break;
            }
        }
        let done = with(|w| {
            let done = !wanted(w);
            if done {
                w.running = None;
            }
            done
        });
        if done {
            break;
        }
    }
    // Nobody will see what is still held go up.
    for (_, slot) in down {
        fire(slot, false);
    }
}

/// Finds the shortcuts that `e` presses and releases. `ours` is true while
/// hasty itself is typing, which presses none.
fn on_key(e: &Raw, now: &[(Hotkey, Slot)], down: &mut Vec<(Hotkey, Slot)>, ours: bool, mut fire: impl FnMut(Slot, bool)) {
    if e.is_key_down {
        for &(h, slot) in now {
            let is_down = down.iter().any(|d| d.0 == h);
            if !ours && !is_down && h.key == e.key && h.modifiers.matches(e.modifiers) {
                down.push((h, slot));
                fire(slot, true);
            }
        }
        return;
    }
    down.retain(|&(h, slot)| {
        // Its key goes up, or one of its modifiers does.
        let up = if e.key.is_some() { h.key == e.key } else { !h.modifiers.matches(e.modifiers) };
        if up {
            fire(slot, false);
        }
        !up
    });
}

fn fire(slot: Slot, pressed: bool) {
    // No key code is this large.
    const ID: u32 = u32::MAX;
    match (slot, pressed) {
        (Slot::Cancel, true) => send(KeyEvent::Cancel),
        (Slot::Cancel, false) => {}
        (Slot::Action(a), true) => {
            *HELD.lock().unwrap() = Some((ID, a));
            send(KeyEvent::Down(a, Instant::now()));
        }
        (Slot::Action(a), false) => {
            let mut held = HELD.lock().unwrap();
            if *held == Some((ID, a)) {
                *held = None;
                send(KeyEvent::Up(Instant::now()));
            }
        }
    }
}

/// Watches for the shortcut you press in the settings panel, for those the
/// window's own key events do not show.
pub struct Capture {
    listener: KeyboardListener,
    /// The modifiers held so far, with no other key.
    mods: Modifiers,
    /// Whether to give only what the system can register.
    plain: bool,
}

impl Capture {
    pub fn new(plain: bool) -> Option<Capture> {
        KeyboardListener::new().ok().map(|listener| Capture { listener, mods: Modifiers::empty(), plain })
    }

    /// The shortcut, once it is complete.
    pub fn poll(&mut self) -> Option<String> {
        while let Some(e) = self.listener.try_recv() {
            if let Some(name) = capture(&mut self.mods, &e).map(our_name).filter(|n| !self.plain || super::parse(n).is_ok()) {
                return Some(name);
            }
        }
        None
    }
}

/// `m` with the other side of each modifier too.
fn either_side(m: Modifiers) -> Modifiers {
    [Modifiers::CMD, Modifiers::CTRL, Modifiers::OPT, Modifiers::SHIFT].into_iter().filter(|b| m.intersects(*b)).fold(m, |m, b| m | b)
}

fn capture(held: &mut Modifiers, e: &Raw) -> Option<Hotkey> {
    match (e.key, e.is_key_down) {
        (None, true) => {
            *held |= e.modifiers;
            None
        }
        // All of them let go, and no key in between.
        (None, false) if e.modifiers.is_empty() && !held.is_empty() => Hotkey::new(std::mem::replace(held, Modifiers::empty()), None).ok(),
        (Some(Key::MouseLeft | Key::MouseRight), _) => {
            *held = Modifiers::empty();
            None
        }
        (Some(_), true) => {
            *held = Modifiers::empty();
            let h = without_its_fn(e.as_hotkey().ok()?);
            let key = our_name(Hotkey { modifiers: Modifiers::empty(), ..h });
            if h.modifiers.contains(Modifiers::FN) || super::parse(&key).is_err() {
                return Some(h);
            }
            // The window sees the ordinary ones itself, but not the Windows
            // key, nor that a digit is the number pad's.
            let unseen = key.starts_with("numpad") || (cfg!(not(target_os = "macos")) && h.modifiers.intersects(Modifiers::CMD));
            unseen.then(|| Hotkey { modifiers: either_side(h.modifiers), ..h })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(m: Modifiers, key: Option<Key>, down: bool) -> Raw {
        Raw { modifiers: m, key, is_key_down: down, changed_modifier: None }
    }

    const NO: Modifiers = Modifiers::empty();

    #[test]
    fn a_modifier_alone_holds_and_releases() {
        let now = [(parse("alt_right").unwrap(), Slot::Action(Action::Transcribe))];
        let (mut down, mut got) = (Vec::new(), Vec::new());
        let mut run = |e, ours| on_key(&e, &now, &mut down, ours, |_, p| got.push(p));
        run(ev(Modifiers::OPT_LEFT, None, true), false);
        run(ev(NO, None, false), false);
        run(ev(Modifiers::OPT_RIGHT, None, true), true); // hasty's own typing
        run(ev(NO, None, false), false);
        run(ev(Modifiers::OPT_RIGHT, None, true), false);
        run(ev(Modifiers::OPT_RIGHT, None, true), false); // repeats
        run(ev(NO, None, false), false);
        assert_eq!(got, [true, false]);
    }

    #[test]
    fn captures_what_the_window_cannot() {
        let seen = |events: &[Raw]| {
            let mut held = NO;
            events.iter().find_map(|e| capture(&mut held, e)).map(our_name)
        };
        let ctrl = Modifiers::CTRL_RIGHT;
        assert_eq!(seen(&[ev(ctrl, None, true), ev(NO, None, false)]).as_deref(), Some("ctrl_right"));
        // With a key, the window has it.
        assert_eq!(seen(&[ev(ctrl, None, true), ev(ctrl, Some(Key::Space), true), ev(ctrl, Some(Key::Space), false), ev(NO, None, false)]), None);
        assert_eq!(seen(&[ev(NO, Some(Key::MouseLeft), true)]), None);
        assert_eq!(seen(&[ev(NO, Some(Key::MouseX1), true)]).as_deref(), Some("mousex1"));
        assert_eq!(seen(&[ev(NO, Some(Key::Keypad7), true)]).as_deref(), Some("numpad7"));
        assert_eq!(seen(&[ev(ctrl, Some(Key::Keypad7), true)]).as_deref(), Some("ctrl+numpad7"));
        #[cfg(not(target_os = "macos"))]
        assert!(super::super::parse(&seen(&[ev(Modifiers::CMD_LEFT, Some(Key::F9), true)]).unwrap()).is_ok_and(|c| c.mods == super::super::WIN));
    }

    #[cfg(unix)]
    #[test]
    fn secure_input_leaves_an_ordinary_shortcut() {
        use super::super::{parse as plain, ALT, SHIFT};
        let _one = super::super::TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let quiet: Vec<bool> = ["alt_right+e", "fn+space", "ctrl_right", "alt_left+mousex1"].iter().map(|s| quiet_under_secure_input(s)).collect();
        assert_eq!(quiet, [true, true, false, false]);
        let takes = [("alt_right+shift_left+e", Action::Transcribe), ("fn+space", Action::PostProcess), ("ctrl_right", Action::Translate)];
        set(takes.map(|(s, a)| (parse(s).unwrap(), a)).into(), parse("ctrl_left+escape").ok());
        let got = stand_ins();
        set(Vec::new(), None);
        assert_eq!(got.len(), 2);
        assert!(got[0].1 == Slot::Action(Action::Transcribe) && got[0].0.mods == ALT | SHIFT && got[0].0.vk == plain("e").unwrap().vk);
        assert!(got[1].1 == Slot::Cancel && got[1].0 == plain("ctrl+escape").unwrap());
        set(vec![(parse("alt_right+f5").unwrap(), Action::Transcribe)], None);
        assert!(stand_ins()[0].0 == plain("alt+f5").unwrap());
        set(Vec::new(), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn function_keys_bring_fn() {
        // As the event tap gives them.
        let f19 = ev(Modifiers::OPT_RIGHT | Modifiers::FN, Some(Key::F19), true);
        let now = [(parse("option_right+f19").unwrap(), Slot::Action(Action::Transcribe))];
        let (mut down, mut got) = (Vec::new(), Vec::new());
        on_key(&f19, &now, &mut down, false, |_, p| got.push(p));
        assert_eq!(got, [true]);
        assert_eq!(parse("fn+option_right+f19").unwrap(), now[0].0);
        assert_eq!(our_name(now[0].0), "option_right+f19");
        // An ordinary one is the window's, and is registered.
        assert!(capture(&mut Modifiers::empty(), &ev(Modifiers::FN, Some(Key::F5), true)).is_none());
        assert_eq!(capture(&mut Modifiers::empty(), &ev(Modifiers::FN, Some(Key::Space), true)).map(our_name).as_deref(), Some("fn+space"));
    }

    #[test]
    fn names_go_both_ways() {
        for s in ["ctrl_left+delete", "alt_right+backspace", "mousex2", "shift_right+numpad7"] {
            #[cfg(target_os = "macos")]
            let s = &s.replace("alt", "option");
            assert_eq!(our_name(parse(s).unwrap()), *s);
        }
        assert_eq!(parse("delete").unwrap().key, Some(Key::ForwardDelete));
        assert!(parse("banana").is_err() && parse("").is_err());
    }

    /// Presses the right Ctrl for real and hears it. Linux needs access to
    /// /dev/input and /dev/uinput, so CI runs it as root, and macOS the
    /// Accessibility permission.
    #[test]
    #[ignore = "presses a real key"]
    fn hears_the_keyboard() {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = super::super::TX.set(Mutex::new(tx));
        let mut press = keyboard();
        set(vec![(parse("ctrl_right").unwrap(), Action::Translate)], None);
        sync(false);
        assert!(with(|w| w.running.is_some()), "{}", with(|w| w.error.clone()));
        let wait = Duration::from_secs(3);
        std::thread::sleep(Duration::from_secs(1));
        press(true);
        assert!(matches!(rx.recv_timeout(wait), Ok(KeyEvent::Down(Action::Translate, _))));
        press(false);
        assert!(matches!(rx.recv_timeout(wait), Ok(KeyEvent::Up(_))));
        suspend(true);
        sync(false);
        press(true);
        press(false);
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        suspend(false);
        set(Vec::new(), None);
        sync(false);
        std::thread::sleep(Duration::from_secs(1));
        assert!(with(|w| w.running.is_none()));
    }

    #[cfg(target_os = "macos")]
    fn keyboard() -> impl FnMut(bool) {
        use enigo::{Direction, Enigo, Keyboard, Settings};
        let mut e = Enigo::new(&Settings::default()).unwrap();
        // kVK_RightControl
        move |down| e.raw(62, if down { Direction::Press } else { Direction::Release }).unwrap()
    }

    #[cfg(target_os = "linux")]
    fn keyboard() -> impl FnMut(bool) {
        use evdev::{uinput::VirtualDevice, AttributeSet, EventType, InputEvent, KeyCode};
        // Enough keys to pass for a keyboard.
        let keys: AttributeSet<KeyCode> = (1..120).map(KeyCode::new).collect();
        let mut d = VirtualDevice::builder().unwrap().name("hasty test keyboard").with_keys(&keys).unwrap().build().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        move |down| d.emit(&[InputEvent::new(EventType::KEY.0, KeyCode::KEY_RIGHTCTRL.0, down as i32)]).unwrap()
    }

    #[cfg(windows)]
    fn keyboard() -> impl FnMut(bool) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VK_RCONTROL};
        |down| unsafe { keybd_event(VK_RCONTROL.0 as u8, 0x1d, KEYEVENTF_EXTENDEDKEY | if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP }, 0) }
    }
}
