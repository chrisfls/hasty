//! Puts text into the focused app: clipboard + synthetic paste, typing, or
//! an external script. The keystrokes are per system: SendInput on Windows
//! (output/win.rs), enigo and Handy's command-line tools on Linux and macOS
//! (output/unix.rs).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use crate::config::Config;
use crate::log;

#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as platform;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(target_os = "macos")]
pub mod mac;

pub use platform::target_is_elevated;
#[cfg(target_os = "linux")]
pub use platform::typing_tools;
use platform::{paste_chord, submit_key, type_text, wait_for_modifiers};

/// Why a paste failed, for the overlay notice.
pub const ELEVATED: &str = "elevated";

/// One clipboard for the life of the process: on X11 the clipboard's
/// contents live only as long as the app that set them keeps serving them.
static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

fn with_clipboard<T>(f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Result<T, String> {
    let mut g = CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(arboard::Clipboard::new().map_err(|e| format!("clipboard: {e}"))?);
    }
    f(g.as_mut().unwrap()).map_err(|e| format!("clipboard: {e}"))
}

/// What the plain paste puts back on the clipboard.
enum Saved {
    Text(String),
    Image(arboard::ImageData<'static>),
    /// Nothing, or something other than text and images.
    Nothing,
    /// It could not be read.
    Unknown,
}

fn get_clipboard() -> Saved {
    use arboard::Error::ContentNotAvailable;
    // Whether what is there is no `T`; other errors say nothing about it.
    let read = |r: Result<Saved, arboard::Error>| Ok(match r {
        Err(ContentNotAvailable) => Saved::Nothing,
        r => r?,
    });
    let text = with_clipboard(|c| read(c.get_text().map(Saved::Text)));
    #[cfg(target_os = "linux")]
    let text = if matches!(text, Ok(Saved::Text(_))) { text } else { wl_paste(false).map(Saved::Text).map_or(text, Ok) };
    match text {
        Ok(Saved::Text(t)) if !t.is_empty() => return Saved::Text(t),
        Err(_) => return Saved::Unknown,
        _ => {}
    }
    with_clipboard(|c| read(c.get_image().map(Saved::Image))).unwrap_or(Saved::Nothing)
}

fn put_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if unix::wayland() && wl_copy(text, false) {
        return Ok(());
    }
    with_clipboard(|c| c.set_text(text))
}

fn set_clipboard(text: &str) {
    let _ = put_clipboard(text);
}

/// wl-copy reaches compositors without the data-control protocol (GNOME),
/// which arboard needs. Its daemon inherits our stdio, so give it none.
#[cfg(target_os = "linux")]
fn wl_copy(text: &str, primary: bool) -> bool {
    let mut c = std::process::Command::new("wl-copy");
    if primary {
        c.arg("--primary");
    }
    c.arg("--").arg(text);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    c.status().is_ok_and(|s| s.success())
}

/// The text wl-paste reads, for compositors where arboard cannot. A program
/// that does not hand its selection over must not hold up the paste.
#[cfg(target_os = "linux")]
fn wl_paste(primary: bool) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    if !unix::wayland() {
        return None;
    }
    let mut c = Command::new("wl-paste");
    c.args(["--no-newline", "--type", "text"]);
    if primary {
        c.arg("--primary");
    }
    let mut c = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = c.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out.read_to_end(&mut s);
        let _ = tx.send(s);
    });
    let said = rx.recv_timeout(Duration::from_millis(500)).ok();
    if said.is_none() {
        let _ = c.kill();
    }
    let ok = c.wait().is_ok_and(|s| s.success());
    said.filter(|_| ok).and_then(|s| String::from_utf8(s).ok()).filter(|t| !t.is_empty())
}

/// The PRIMARY selection (middle click). Shift+Insert reads it in many
/// terminals, the clipboard in GUI apps, so that paste sets both (Handy does
/// the same). Returns what to put back.
#[cfg(target_os = "linux")]
mod primary {
    use arboard::{GetExtLinux, LinuxClipboardKind, SetExtLinux};

    pub fn get() -> Option<String> {
        let t = super::with_clipboard(|c| c.get().clipboard(LinuxClipboardKind::Primary).text()).ok();
        t.filter(|t| !t.is_empty()).or_else(|| super::wl_paste(true))
    }

    pub fn set(text: &str) -> Result<(), String> {
        if super::unix::wayland() && super::wl_copy(text, true) {
            return Ok(());
        }
        super::with_clipboard(|c| c.set().clipboard(LinuxClipboardKind::Primary).text(text.to_string()))
    }
}

fn run_script(script: &str, text: &str) -> Result<(), String> {
    let path = crate::util::expand_env(script);
    // No captured output: a clipboard helper the script starts (wl-copy)
    // may outlive it while holding the pipe.
    let r = crate::util::quiet_command(&path)
        .arg(text)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match r {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("paste script {path} exited with {s}")),
        Err(e) => Err(format!("paste script {path}: {e}")),
    }
}

/// How many times hasty is sending keys right now.
static TYPING: AtomicUsize = AtomicUsize::new(0);

/// Whether hasty is sending keys of its own, which start no shortcut.
pub fn typing() -> bool {
    TYPING.load(Ordering::Relaxed) > 0
}

/// Runs `f`, which sends keys: they start no shortcut, and none is kept from
/// the app they are for.
fn sending<T>(f: impl FnOnce() -> T) -> T {
    TYPING.fetch_add(1, Ordering::Relaxed);
    crate::hotkey::pass_keys();
    let r = f();
    // The last keys are still on their way.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(100));
        TYPING.fetch_sub(1, Ordering::Relaxed);
        crate::hotkey::pass_keys();
    });
    r
}

/// Puts `text` into the focused app. Err when it could not.
pub fn deliver(cfg: &Config, text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    let spaced = format!("{text} ");
    let text = if cfg.transcription.append_trailing_space { &spaced } else { text };
    let o = &cfg.output;
    crate::debug!("pasting {} characters with {}", text.chars().count(), o.paste_method);
    wait_for_modifiers();
    if !matches!(o.paste_method.as_str(), "none" | "external_script") && target_is_elevated() {
        if o.clipboard == "copy" {
            set_clipboard(text);
        }
        return Err(ELEVATED.into());
    }
    let before = Duration::from_millis(o.paste_delay_ms);
    let after = Duration::from_millis(o.paste_delay_after_ms);
    let keep_clipboard = o.clipboard != "copy";
    match o.paste_method.as_str() {
        method @ ("direct" | "type" | "external_script" | "none") => {
            match method {
                "none" => {}
                "external_script" => run_script(&o.script, text)?,
                _ => sending(|| type_text(text, &o.typing_tool))?,
            }
            if !keep_clipboard {
                set_clipboard(text);
            }
        }
        m => {
            #[cfg(any(windows, target_os = "macos"))]
            if o.reliable_paste {
                let key = o.auto_submit_key.clone();
                let submit: Option<Box<dyn Fn() + Send + Sync>> = o.auto_submit.then(|| {
                    Box::new(move || {
                        std::thread::sleep(before);
                        let _ = sending(|| submit_key(&key));
                    }) as Box<dyn Fn() + Send + Sync>
                });
                let mut pasted = Ok(());
                let chord = || {
                    std::thread::sleep(before);
                    pasted = sending(|| paste_chord(m));
                    pasted.is_ok()
                };
                match crate::paste_tx::paste(text, !keep_clipboard, chord, submit) {
                    // Auto-submit waits for the app's read, in paste_tx.
                    Ok(()) => return pasted,
                    Err(e) => log!("reliable paste unavailable ({e}); using the plain paste"),
                }
            }
            let previous = if keep_clipboard { get_clipboard() } else { Saved::Unknown };
            #[cfg(target_os = "linux")]
            let previous_primary = if m == "shift_insert" {
                let p = primary::get();
                primary::set(text).ok().map(|()| p)
            } else {
                None
            };
            put_clipboard(text)?;
            std::thread::sleep(before);
            let r = sending(|| paste_chord(m));
            if keep_clipboard {
                // The target app reads the clipboard asynchronously; give it time.
                std::thread::sleep(after);
                match previous {
                    Saved::Text(prev) => set_clipboard(&prev),
                    Saved::Image(prev) => {
                        let _ = with_clipboard(|c| c.set_image(prev));
                    }
                    // Nothing was there: don't leave the transcript behind.
                    Saved::Nothing => {
                        let _ = with_clipboard(|c| c.clear());
                    }
                    Saved::Unknown => {}
                }
            }
            #[cfg(target_os = "linux")]
            if let Some(p) = previous_primary {
                let _ = primary::set(p.as_deref().unwrap_or(""));
            }
            r?;
        }
    }
    // Nothing was put in the app with "none", so there is nothing to submit.
    if o.auto_submit && o.paste_method != "none" {
        std::thread::sleep(before);
        // The text is in place, so this is no failed paste.
        if let Err(e) = sending(|| submit_key(&o.auto_submit_key)) {
            log!("auto-submit failed: {e}");
        }
    }
    Ok(())
}
