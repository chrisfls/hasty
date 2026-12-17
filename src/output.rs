//! Puts text into the focused app: clipboard + synthetic paste, typing, or
//! an external script.

use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_CONTROL, VK_INSERT, VK_LWIN, VK_MENU,
    VK_RETURN, VK_RWIN, VK_SHIFT, VK_V,
};

use crate::config::Config;
use crate::log;

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    }
}

fn chord(mods: &[VIRTUAL_KEY], k: VIRTUAL_KEY) {
    let mut v: Vec<INPUT> = mods.iter().map(|&m| key(m, false)).collect();
    v.push(key(k, false));
    v.push(key(k, true));
    v.extend(mods.iter().rev().map(|&m| key(m, true)));
    unsafe { SendInput(&v, std::mem::size_of::<INPUT>() as i32) };
}

fn type_text(text: &str) {
    let mut v = Vec::new();
    for u in text.encode_utf16() {
        for up in [false, true] {
            v.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wScan: u,
                        dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                        ..Default::default()
                    },
                },
            });
        }
    }
    unsafe { SendInput(&v, std::mem::size_of::<INPUT>() as i32) };
}

/// Waits (up to 1.5 s) until the user lets go of shift/alt/win, so the
/// synthetic Ctrl+V is not read as Ctrl+Shift+V or Alt+V.
fn wait_for_modifiers() {
    let t = Instant::now();
    let held = || unsafe {
        [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|&k| GetAsyncKeyState(k.0 as i32) as u16 & 0x8000 != 0)
    };
    while held() && t.elapsed() < Duration::from_millis(1500) {
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn run_script(script: &str, text: &str) {
    use std::os::windows::process::CommandExt;
    let path = crate::util::expand_env(script);
    let r = std::process::Command::new(&path)
        .arg(text)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .status();
    match r {
        Ok(s) if s.success() => {}
        Ok(s) => log!("paste script {path} exited with {s}"),
        Err(e) => log!("paste script {path}: {e}"),
    }
}

pub fn deliver(cfg: &Config, text: &str) {
    if text.is_empty() {
        return;
    }
    let o = &cfg.output;
    wait_for_modifiers();
    let before = Duration::from_millis(o.paste_delay_ms);
    let after = Duration::from_millis(o.paste_delay_after_ms);
    let keep_clipboard = o.clipboard != "copy";
    match o.paste_method.as_str() {
        "direct" | "type" => type_text(text),
        "external_script" => run_script(&o.script, text),
        "none" => {
            if !keep_clipboard {
                set_clipboard(text);
            }
        }
        m => {
            let mut cb = match arboard::Clipboard::new() {
                Ok(c) => c,
                Err(e) => return log!("clipboard: {e}"),
            };
            let previous = if keep_clipboard { cb.get_text().ok() } else { None };
            if let Err(e) = cb.set_text(text) {
                return log!("clipboard: {e}");
            }
            std::thread::sleep(before);
            match m {
                "shift_insert" => chord(&[VK_SHIFT], VK_INSERT),
                "ctrl_shift_v" => chord(&[VK_CONTROL, VK_SHIFT], VK_V),
                _ => chord(&[VK_CONTROL], VK_V),
            }
            if let Some(prev) = previous {
                // The target app reads the clipboard asynchronously; give it time.
                std::thread::sleep(after);
                let _ = cb.set_text(prev);
            }
        }
    }
    if o.auto_submit {
        std::thread::sleep(before);
        match o.auto_submit_key.as_str() {
            "ctrl_enter" => chord(&[VK_CONTROL], VK_RETURN),
            "shift_enter" => chord(&[VK_SHIFT], VK_RETURN),
            _ => chord(&[], VK_RETURN),
        }
    }
}

fn set_clipboard(text: &str) {
    if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.set_text(text);
    }
}
