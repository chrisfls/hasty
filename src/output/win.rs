//! Windows: SendInput for the paste chord and for typing.

use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_CONTROL, VK_INSERT, VK_LWIN, VK_MENU,
    VK_RETURN, VK_RWIN, VK_SHIFT, VK_V,
};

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

pub fn type_text(text: &str, _tool: &str) -> Result<(), String> {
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
    Ok(())
}

/// Waits (up to 1.5 s) until the user lets go of shift/alt/win, so the
/// synthetic Ctrl+V is not read as Ctrl+Shift+V or Alt+V.
pub fn wait_for_modifiers() {
    let t = Instant::now();
    let held = || unsafe {
        [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|&k| GetAsyncKeyState(k.0 as i32) as u16 & 0x8000 != 0)
    };
    while held() && t.elapsed() < Duration::from_millis(1500) {
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Whether `process`'s process runs elevated.
unsafe fn elevated(process: windows::Win32::Foundation::HANDLE) -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::OpenProcessToken;
    let mut token = HANDLE::default();
    if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_err() {
        return false;
    }
    let mut e = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    let ok = GetTokenInformation(token, TokenElevation, Some(&mut e as *mut _ as _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len).is_ok();
    let _ = CloseHandle(token);
    ok && e.TokenIsElevated != 0
}

/// Windows drops synthetic input into an app running as administrator when
/// hasty does not, without any error; Handy reports it, and so do we.
pub fn target_is_elevated() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        if elevated(GetCurrentProcess()) {
            return false;
        }
        let w = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let r = elevated(h);
        let _ = CloseHandle(h);
        r
    }
}

pub fn paste_chord(method: &str) -> Result<(), String> {
    match method {
        "shift_insert" => chord(&[VK_SHIFT], VK_INSERT),
        "ctrl_shift_v" => chord(&[VK_CONTROL, VK_SHIFT], VK_V),
        _ => chord(&[VK_CONTROL], VK_V),
    }
    Ok(())
}

pub fn submit_key(key: &str) -> Result<(), String> {
    match key {
        "ctrl_enter" => chord(&[VK_CONTROL], VK_RETURN),
        "shift_enter" => chord(&[VK_SHIFT], VK_RETURN),
        "super_enter" => chord(&[VK_LWIN], VK_RETURN),
        _ => chord(&[], VK_RETURN),
    }
    Ok(())
}
