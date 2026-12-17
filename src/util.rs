//! Logging, single instance, console attach, autostart.

use std::io::Write;
use std::path::PathBuf;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows::Win32::System::Threading::CreateMutexW;

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::util::log_line(&format!($($t)*)) };
}

/// 0 = errors only, 1 = info, 2 = debug. Set from app.log_level.
pub static LOG_LEVEL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

static FORCED_DEBUG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// --debug: debug logging for this run, whatever the config says.
pub fn force_debug() {
    FORCED_DEBUG.store(true, std::sync::atomic::Ordering::Relaxed);
    LOG_LEVEL.store(2, std::sync::atomic::Ordering::Relaxed);
}

pub fn set_log_level(l: &str) {
    if FORCED_DEBUG.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let v = match l {
        "error" => 0,
        "debug" => 2,
        _ => 1,
    };
    LOG_LEVEL.store(v, std::sync::atomic::Ordering::Relaxed);
}

pub fn log_path() -> PathBuf {
    crate::config::Config::dir().join("hasty.log")
}

pub fn log_line(msg: &str) {
    let is_error = ["fail", "error", "cannot", "unavailable"].iter().any(|w| msg.contains(w));
    if LOG_LEVEL.load(std::sync::atomic::Ordering::Relaxed) == 0 && !is_error {
        return;
    }
    let line = format!("[{}] {msg}\n", now_string());
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    let path = log_path();
    // Keep the log small: start over past 256 KB.
    if std::fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Local time as "YYYY-MM-DD HH:MM:SS".
pub fn now_string() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

pub fn attach_console() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// False when another hasty already runs.
pub fn single_instance() -> bool {
    single_instance_named("hasty-single-instance")
}

pub fn single_instance_named(name: &str) -> bool {
    let wide: Vec<u16> = format!("Local\\{name}").encode_utf16().chain([0]).collect();
    unsafe {
        let h = CreateMutexW(None, true, PCWSTR(wide.as_ptr()));
        // The handle stays open for the process lifetime on purpose.
        h.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("hasty");

fn run_key(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<HKEY> {
    let mut key = HKEY::default();
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, access, &mut key).ok().ok()? };
    Some(key)
}

pub fn autostart_enabled() -> bool {
    let Some(key) = run_key(KEY_READ) else { return false };
    let ok = unsafe { RegQueryValueExW(key, RUN_VALUE, None, None, None, None).is_ok() };
    unsafe { let _ = RegCloseKey(key); }
    ok
}

pub fn set_autostart(on: bool) {
    let Some(key) = run_key(KEY_WRITE) else { return };
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let v = HSTRING::from(format!("\"{}\"", exe.display()));
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, (v.len() + 1) * 2);
            let _ = RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(key, RUN_VALUE);
        }
        let _ = RegCloseKey(key);
    }
}

/// A command that never flashes a console window (hasty is a GUI app).
pub fn quiet_command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// Reads a REG_SZ value under HKCU.
fn read_hkcu(path: &str, value: &str) -> Option<String> {
    let mut key = HKEY::default();
    let p = HSTRING::from(path);
    let v = HSTRING::from(value);
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(p.as_ptr()), None, KEY_READ, &mut key).ok().ok()?;
        let mut buf = [0u16; 64];
        let mut len = (buf.len() * 2) as u32;
        let r = RegQueryValueExW(key, PCWSTR(v.as_ptr()), None, None, Some(buf.as_mut_ptr() as *mut u8), Some(&mut len));
        let _ = RegCloseKey(key);
        r.ok().ok()?;
        let n = (len as usize / 2).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string())
    }
}

/// Whether Windows lets desktop apps use the microphone: both the global
/// switch and the "let desktop apps access" one. True when unknown.
pub fn microphone_allowed() -> bool {
    const BASE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone";
    let denied = |p: &str| read_hkcu(p, "Value").is_some_and(|v| v.eq_ignore_ascii_case("Deny"));
    !(denied(BASE) || denied(&format!("{BASE}\\NonPackaged")))
}

/// Opens Windows' microphone privacy page.
pub fn open_microphone_settings() {
    crate::update::open_url("ms-settings:privacy-microphone");
}

/// Expands %VAR% references, as cmd.exe does.
pub fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => {
                let name = &after[..j];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => out.push_str(&rest[i..i + j + 2]),
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Opens a file or folder with the desktop's default handler.
pub fn open_path(path: &std::path::Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer").arg(path).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

/// Starts the settings panel as its own process, so it frees all its memory
/// when closed.
pub fn launch_settings() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("settings").spawn();
    }
}

/// The settings panel, opened on `page`.
pub fn launch_settings_page(page: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(["settings", page]).spawn();
    }
}
