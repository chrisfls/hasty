//! Linux and macOS: local time, the single-instance lock, autostart (an XDG
//! autostart entry on Linux, a LaunchAgent on macOS).

use std::os::fd::IntoRawFd;
use std::path::PathBuf;

/// Local time as "YYYY-MM-DD HH:MM:SS".
pub fn now_string() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

/// A terminal app already has its console.
pub fn attach_console() {}

/// Takes an exclusive lock on `<data dir>/<name>.lock`; false when another
/// process holds it. The lock lasts as long as the process.
pub fn single_instance_named(name: &str) -> bool {
    let dir = crate::config::Config::dir();
    let _ = std::fs::create_dir_all(&dir);
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(format!("{name}.lock"))) else {
        return true;
    };
    let fd = f.into_raw_fd();
    unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn autostart_file() -> PathBuf {
    home().join("Library/LaunchAgents/io.github.chrisfls.hasty.plist")
}

#[cfg(not(target_os = "macos"))]
fn autostart_file() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
    config.join("autostart/hasty.desktop")
}

pub fn autostart_enabled() -> bool {
    autostart_file().exists()
}

pub fn set_autostart(on: bool) {
    let file = autostart_file();
    if !on {
        let _ = std::fs::remove_file(&file);
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    #[cfg(target_os = "macos")]
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>io.github.chrisfls.hasty</string>
  <key>ProgramArguments</key><array><string>{}</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#,
        exe.display()
    );
    #[cfg(not(target_os = "macos"))]
    let body = format!(
        "[Desktop Entry]\nType=Application\nName=hasty\nComment=Local push-to-talk dictation\nExec=\"{}\"\nIcon=audio-input-microphone\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exe.display()
    );
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&file, body) {
        crate::log!("cannot write {}: {e}", file.display());
    }
}

/// macOS asks for the microphone itself on first use; Linux has no switch.
pub fn microphone_allowed() -> bool {
    true
}

pub fn open_microphone_settings() {
    #[cfg(target_os = "macos")]
    crate::update::open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone");
}

/// The real stdout, for the engine's frames; from here on whatever native
/// code prints goes to stderr.
pub fn take_stdout() -> std::io::Result<std::fs::File> {
    use std::os::fd::FromRawFd;
    unsafe {
        let fd = libc::dup(libc::STDOUT_FILENO);
        if fd < 0 || libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(std::fs::File::from_raw_fd(fd))
    }
}

/// `pkill -USR2 hasty` reaches the engine too; only the tray acts on it.
pub fn ignore_signals() {
    unsafe {
        libc::signal(libc::SIGUSR1, libc::SIG_IGN);
        libc::signal(libc::SIGUSR2, libc::SIG_IGN);
    }
}

/// Ends the process at once, with no destructors.
pub fn exit_now(code: i32) -> ! {
    unsafe { libc::_exit(code) }
}
