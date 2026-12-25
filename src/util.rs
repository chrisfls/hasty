//! Logging, single instance, console attach, autostart. The system parts
//! live in util/win.rs and util/unix.rs.

use std::io::Write;
use std::path::PathBuf;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::util::log_line(&format!($($t)*)) };
}

/// For --debug and log_level = "debug" or "trace" only.
#[macro_export]
macro_rules! debug {
    ($($t:tt)*) => {
        if $crate::util::LOG_LEVEL.load(std::sync::atomic::Ordering::Relaxed) >= 3 {
            $crate::util::log_line(&format!("debug: {}", format!($($t)*)))
        }
    };
}

/// 0 = errors only, 1 = warnings too, 2 = info, 3 = debug, 4 = trace, which
/// adds what the speech engine's libraries print. Set from app.log_level.
pub static LOG_LEVEL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);

pub fn tracing() -> bool {
    LOG_LEVEL.load(std::sync::atomic::Ordering::Relaxed) >= 4
}

static FORCED_DEBUG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// --debug: debug logging for this run, whatever the config says.
pub fn force_debug() {
    FORCED_DEBUG.store(true, std::sync::atomic::Ordering::Relaxed);
    LOG_LEVEL.store(3, std::sync::atomic::Ordering::Relaxed);
}

pub fn set_log_level(l: &str) {
    if FORCED_DEBUG.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let v = match l {
        "error" => 0,
        "warn" => 1,
        "debug" => 3,
        "trace" => 4,
        _ => 2,
    };
    LOG_LEVEL.store(v, std::sync::atomic::Ordering::Relaxed);
}

pub fn log_path() -> PathBuf {
    crate::config::Config::dir().join("hasty.log")
}

pub fn log_line(msg: &str) {
    let lower = msg.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    // 0 for an error, 1 for a warning, 2 for the rest.
    let kind = if says(&["fail", "error", "cannot", "could not", "crash"]) {
        0
    } else if says(&["unavailable", "not found", "timed out", "out of use", "no ", "denied"]) {
        1
    } else {
        2
    };
    if LOG_LEVEL.load(std::sync::atomic::Ordering::Relaxed).min(2) < kind {
        return;
    }
    let line = format!("[{}] {msg}\n", now_string());
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    // The tests must not write to the log of an installed hasty.
    if cfg!(test) {
        return;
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

/// Linux with glibc, as in Handy: big transient buffers (the recording, the
/// model's scratch) stay on the mmap path, so freeing them gives the memory
/// back instead of leaving it cached in malloc's arenas after each take.
pub fn init_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
}

/// ALSA prints "Unknown PCM pipewire" and the like to stderr for every
/// device config it cannot load while listing microphones. hasty logs its
/// own audio errors, so drop those.
pub fn quiet_alsa() {
    #[cfg(target_os = "linux")]
    unsafe extern "C" fn ignore(_: *const libc::c_char, _: libc::c_int, _: *const libc::c_char, _: libc::c_int, _: *const libc::c_char) {}
    // The handler is C-variadic; a function that ignores the extra
    // arguments is safe to call that way on the x86_64 and aarch64 ABIs.
    #[cfg(target_os = "linux")]
    unsafe {
        let h: alsa_sys::snd_lib_error_handler_t = std::mem::transmute(ignore as unsafe extern "C" fn(_, _, _, _, _));
        alsa_sys::snd_lib_error_set_handler(h);
    }
}

/// Returns freed but cached malloc memory to the system (glibc only).
pub fn trim_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// False when another hasty already runs.
pub fn single_instance() -> bool {
    single_instance_named("hasty-single-instance")
}

/// A command that never flashes a console window (hasty is a GUI app).
pub fn quiet_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// Expands %VAR% references, as cmd.exe does, and on Linux and macOS also
/// $VAR, ${VAR} and a leading ~.
pub fn expand_env(s: &str) -> String {
    let s = &expand_percent(s);
    #[cfg(unix)]
    return expand_dollar(s);
    #[cfg(not(unix))]
    s.to_string()
}

#[cfg(unix)]
fn expand_dollar(s: &str) -> String {
    let mut s = s.to_string();
    if s == "~" || s.starts_with("~/") {
        if let Some(h) = std::env::var_os("HOME") {
            s = format!("{}{}", h.to_string_lossy(), &s[1..]);
        }
    }
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        let braced = chars.peek() == Some(&'{');
        if braced {
            chars.next();
        }
        let mut name = String::new();
        while let Some(&n) = chars.peek() {
            if n.is_ascii_alphanumeric() || n == '_' {
                name.push(n);
                chars.next();
            } else {
                break;
            }
        }
        if braced && chars.peek() == Some(&'}') {
            chars.next();
        }
        match std::env::var(&name) {
            Ok(v) if !name.is_empty() => out.push_str(&v),
            _ if name.is_empty() => out.push('$'),
            _ => {}
        }
    }
    out
}

fn expand_percent(s: &str) -> String {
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
/// Makes curl give up on a server that does not answer, or that sends nearly
/// nothing for a minute. Without this it waits for ever.
pub const CURL_STALLS: [&str; 6] = ["--connect-timeout", "15", "--speed-limit", "1024", "--speed-time", "60"];

/// Points the start with the system at this hasty when the one it names is
/// gone, as after a move. Another copy that is still there keeps its place.
pub fn renew_autostart() {
    if autostart_enabled() && autostart_broken() {
        crate::log!("the start with the system named a hasty that is gone; it starts this one now");
        set_autostart(true);
    }
}

/// Writes `text` to `path` whole or not at all, readable by this user only.
/// A link, as dotfiles use, stays one.
pub fn write_whole(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut new = path.clone().into_os_string();
    new.push(format!(".{}.new", std::process::id()));
    let new = std::path::PathBuf::from(new);
    let mut o = std::fs::OpenOptions::new();
    o.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let r = o.open(&new).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&new, &path)
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    r
}

/// Waits for the lock file at `path` and holds it until dropped.
pub fn lock_file(path: &std::path::Path) -> Option<std::fs::File> {
    crate::config::Config::make_dir();
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
    f.lock().ok()?;
    Some(f)
}

