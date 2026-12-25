//! macOS Secure Input: while a password field, or a program that forgot to
//! turn it off, has it on, no program sees which keys others get. The
//! shortcuts registered with the system keep working, and so do modifiers
//! alone and mouse buttons. A key with one side's modifier, or with `fn`, is
//! watched for, and goes quiet. Meanwhile hasty registers those with either
//! side (hotkey/unix.rs), and says which program it is, as Handy does.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Handy's page on what to do about it.
pub const HELP: &str = "https://handy.computer/docs/troubleshooting#shortcuts-stopped-working-on-macos-secure-input";

/// A password field has it for a moment. This long is worth a word.
const LASTING: Duration = Duration::from_secs(3);

/// Who had it when this process first saw it on. The tray sees it from the
/// start; the panel, once it is open, is itself the program in front.
static SEEN: Mutex<Option<String>> = Mutex::new(None);

#[cfg(unix)]
pub fn seen() -> Option<String> {
    SEEN.lock().unwrap().clone()
}

/// Follows Secure Input; `look` about once a second.
#[derive(Default)]
pub struct Watch {
    since: Option<Instant>,
    /// The program that may have it on.
    pub holder: Option<String>,
}

impl Watch {
    pub fn look(&mut self) {
        if !on() {
            *self = Self::default();
            *SEEN.lock().unwrap() = None;
        } else if self.since.is_none() {
            self.since = Some(Instant::now());
            self.holder = holder().map(|h| h.1).or_else(crate::ipc::secure_holder);
            *SEEN.lock().unwrap() = self.holder.clone();
        }
    }

    pub fn is_on(&self) -> bool {
        self.since.is_some()
    }

    pub fn lasts(&self) -> bool {
        self.since.is_some_and(|t| t.elapsed() >= LASTING)
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn on() -> bool {
        false
    }

    pub fn holder() -> Option<(i32, String)> {
        None
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::msg_send;
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::NSString;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn IsSecureEventInputEnabled() -> u8;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        /// The caller owns what it returns.
        fn CGSessionCopyCurrentDictionary() -> *mut AnyObject;
    }

    pub fn on() -> bool {
        unsafe { IsSecureEventInputEnabled() != 0 }
    }

    /// The process that has it on and its name, as far as macOS tells: often
    /// the program that started it, and sometimes one long gone.
    pub fn holder() -> Option<(i32, String)> {
        let pid: i32 = unsafe {
            let session = Retained::from_raw(CGSessionCopyCurrentDictionary())?;
            let key = NSString::from_str("kCGSSessionSecureInputPID");
            let pid: Option<Retained<AnyObject>> = msg_send![&*session, objectForKey: &*key];
            msg_send![&*pid?, intValue]
        };
        // It names whatever is in front now and then, such as the panel, and
        // hasty never turns it on.
        let path = program(pid);
        if path.is_some() && path == program(std::process::id() as i32) {
            return None;
        }
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid).and_then(|a| a.localizedName());
        Some((pid, app.map(|n| n.to_string()).or_else(|| Some(path?.rsplit('/').next()?.to_string()))?))
    }

    /// Its executable.
    fn program(pid: i32) -> Option<String> {
        let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        path.truncate(usize::try_from(n).ok().filter(|n| *n > 0)?);
        Some(String::from_utf8_lossy(&path).into_owned())
    }
}

pub use imp::{holder, on};

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn EnableSecureEventInput() -> i32;
        fn DisableSecureEventInput() -> i32;
    }

    #[test]
    fn sees_who_has_it() {
        // Something else may have it on already, such as the locked screen.
        let before = on();
        unsafe { EnableSecureEventInput() };
        let mut w = Watch::default();
        w.look();
        let (seen, holder) = (w.is_on(), w.holder.clone());
        unsafe { DisableSecureEventInput() };
        assert!(seen && !w.lasts());
        assert!(holder.is_some_and(|h| !h.is_empty()));
        if !before {
            w.look();
            assert!(!w.is_on() && w.holder.is_none());
        }
    }
}
