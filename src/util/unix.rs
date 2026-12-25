//! Linux and macOS: local time, the single-instance lock, autostart (an XDG
//! autostart entry on Linux, a LaunchAgent on macOS).

use std::os::fd::{AsRawFd, IntoRawFd};
use std::path::PathBuf;

/// Local time as "YYYY-MM-DD HH:MM:SS".
pub fn now_string() -> String {
    local_time(unsafe { libc::time(std::ptr::null_mut()) } as i64)
}

/// Seconds since 1970 as "YYYY-MM-DD HH:MM:SS", local.
pub fn local_time(secs: i64) -> String {
    unsafe {
        let t = secs as libc::time_t;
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
    let got = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 };
    if got {
        let _ = f.into_raw_fd();
    }
    got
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

/// Whether the entry starts a file that is no longer there.
pub fn autostart_broken() -> bool {
    let body = std::fs::read_to_string(autostart_file()).unwrap_or_default();
    let (from, to) = if cfg!(target_os = "macos") { ("<array><string>", "</string>") } else { ("Exec=\"", "\"") };
    let exe = body.split_once(from).and_then(|(_, rest)| rest.split_once(to)).map(|(exe, _)| exe);
    exe.is_some_and(|e| !std::path::Path::new(e).exists())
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

#[cfg(not(target_os = "macos"))]
mod permissions {
    /// Linux has no switch for either.
    pub fn microphone_allowed() -> bool {
        true
    }

    pub fn microphone_can_ask() -> bool {
        false
    }

    pub fn ask_microphone() {}

    pub fn accessibility_allowed() -> bool {
        true
    }

    pub fn ask_accessibility() {}
}

/// What macOS lets this program do. A program that a terminal started has the
/// terminal's permissions.
#[cfg(target_os = "macos")]
mod permissions {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXIsProcessTrustedWithOptions(options: *const AnyObject) -> bool;
    }

    #[link(name = "AVFoundation", kind = "framework")]
    extern "C" {
        static AVMediaTypeAudio: *const NSString;
    }

    const NOT_ASKED: isize = 0;
    const ALLOWED: isize = 3;

    fn microphone() -> isize {
        unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio] }
    }

    pub fn microphone_allowed() -> bool {
        microphone() == ALLOWED
    }

    /// macOS asks once; after a no, only its settings change it.
    pub fn microphone_can_ask() -> bool {
        microphone() == NOT_ASKED
    }

    pub fn ask_microphone() {
        if !microphone_can_ask() {
            return crate::update::open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone");
        }
        // Opening the microphone brings up the question.
        std::thread::spawn(|| match crate::audio::open("", 0) {
            Ok(mic) => {
                std::thread::sleep(std::time::Duration::from_secs(1));
                mic.stop();
            }
            Err(_) => crate::log!("cannot open the microphone to ask for it"),
        });
    }

    pub fn accessibility_allowed() -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    /// Adds hasty to the list in System Settings and offers to open it.
    pub fn ask_accessibility() {
        let key = NSString::from_str("AXTrustedCheckOptionPrompt");
        unsafe {
            let yes: *mut AnyObject = msg_send![class!(NSNumber), numberWithBool: true];
            let options: *mut AnyObject = msg_send![class!(NSDictionary), dictionaryWithObject: yes, forKey: &*key];
            AXIsProcessTrustedWithOptions(options);
        }
    }
}

pub use permissions::*;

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
