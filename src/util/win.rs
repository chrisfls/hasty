//! Windows: local time, the single-instance mutex, the Run key, the
//! microphone privacy switch.

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows::Win32::System::Threading::CreateMutexW;

/// Local time as "YYYY-MM-DD HH:MM:SS".
pub fn now_string() -> String {
    written(unsafe { windows::Win32::System::SystemInformation::GetLocalTime() })
}

/// Seconds since 1970 as "YYYY-MM-DD HH:MM:SS", local.
pub fn local_time(secs: i64) -> String {
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // In 100 ns since 1601.
    let n = (secs * 10_000_000 + 116_444_736_000_000_000) as u64;
    let f = windows::Win32::Foundation::FILETIME { dwLowDateTime: n as u32, dwHighDateTime: (n >> 32) as u32 };
    let (mut utc, mut local) = Default::default();
    unsafe {
        let _ = FileTimeToSystemTime(&f, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut local);
    }
    written(local)
}

fn written(t: windows::Win32::Foundation::SYSTEMTIME) -> String {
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

pub fn single_instance_named(name: &str) -> bool {
    let wide: Vec<u16> = format!("Local\\{name}").encode_utf16().chain([0]).collect();
    unsafe {
        let Ok(h) = CreateMutexW(None, true, PCWSTR(wide.as_ptr())) else { return false };
        // The handle stays open for the process lifetime on purpose. One to
        // another process's mutex would keep that alive after it ends.
        let got = GetLastError() != ERROR_ALREADY_EXISTS;
        if !got {
            let _ = CloseHandle(h);
        }
        got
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

/// Whether the entry starts a file that is no longer there.
pub fn autostart_broken() -> bool {
    let v = read_hkcu("Software\\Microsoft\\Windows\\CurrentVersion\\Run", "hasty");
    v.is_some_and(|v| !std::path::Path::new(v.trim_matches('"')).exists())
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

/// Reads a REG_SZ value under HKCU.
pub fn read_hkcu(path: &str, value: &str) -> Option<String> {
    let mut key = HKEY::default();
    let p = HSTRING::from(path);
    let v = HSTRING::from(value);
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(p.as_ptr()), None, KEY_READ, &mut key).ok().ok()?;
        let mut buf = [0u16; 4096];
        let mut len = (buf.len() * 2) as u32;
        let r = RegQueryValueExW(key, PCWSTR(v.as_ptr()), None, None, Some(buf.as_mut_ptr() as *mut u8), Some(&mut len));
        let _ = RegCloseKey(key);
        r.ok().ok()?;
        let n = (len as usize / 2).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string())
    }
}

/// Reads a REG_DWORD value under HKCU.
pub fn read_hkcu_number(path: &str, value: &str) -> Option<u32> {
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_DWORD};
    let (mut v, mut len) = (0u32, 4u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(path), &HSTRING::from(value), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as _), Some(&mut len)) };
    r.is_ok().then_some(v)
}

/// Whether Windows shows apps in light colours.
pub fn system_is_light() -> bool {
    read_hkcu_number("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "AppsUseLightTheme") == Some(1)
}

/// Whether Windows lets desktop apps use the microphone: both the global
/// switch and the "let desktop apps access" one. True when unknown.
pub fn microphone_allowed() -> bool {
    const BASE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone";
    let denied = |p: &str| read_hkcu(p, "Value").is_some_and(|v| v.eq_ignore_ascii_case("Deny"));
    !(denied(BASE) || denied(&format!("{BASE}\\NonPackaged")))
}

/// Windows has no prompt for desktop apps, only its settings page.
pub fn microphone_can_ask() -> bool {
    false
}

/// Opens Windows' microphone privacy page.
pub fn ask_microphone() {
    crate::update::open_url("ms-settings:privacy-microphone");
}

pub fn accessibility_allowed() -> bool {
    true
}

pub fn ask_accessibility() {}

/// The real stdout, for the engine's frames; from here on whatever native
/// code prints goes to stderr. Native code writes through the C runtime's
/// file 1, so that is the one to redirect.
pub fn take_stdout() -> std::io::Result<std::fs::File> {
    use std::os::windows::io::FromRawHandle;
    unsafe {
        let fd = libc::dup(1);
        if fd < 0 || libc::dup2(2, 1) < 0 {
            return Err(std::io::Error::last_os_error());
        }
        match libc::get_osfhandle(fd) {
            -1 => Err(std::io::Error::last_os_error()),
            h => Ok(std::fs::File::from_raw_handle(h as _)),
        }
    }
}

pub fn ignore_signals() {}

/// Ends the process at once, with no destructors.
pub fn exit_now(code: i32) -> ! {
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), code as u32);
    }
    std::process::abort()
}
