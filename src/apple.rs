//! Apple Intelligence as a post-processing provider (kind = "apple"), through
//! a small program of its own, swift/apple-intelligence.swift.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::i18n::t;
use crate::postprocess::exec;

/// Only Macs with Apple Silicon have it.
pub const OFFERED: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));

/// Beside the exe, where build.rs puts it, or in ../share/hasty.
fn helper() -> Option<PathBuf> {
    let dir = crate::engine::exe_dir();
    let name = "apple-intelligence";
    [dir.join(name), dir.join("../share/hasty").join(name)].into_iter().find(|p| OFFERED && p.is_file())
}

/// Whether this macOS has the framework. On one without it the helper would
/// crash each time.
#[cfg(target_os = "macos")]
fn has_framework() -> bool {
    objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion().majorVersion >= 26
}
#[cfg(not(target_os = "macos"))]
fn has_framework() -> bool {
    false
}

fn run(args: &[&str], stdin: &str, until: Instant) -> Result<String, String> {
    if !has_framework() {
        return Err("not_eligible".into());
    }
    let helper = helper().ok_or("this hasty has no Apple Intelligence program")?;
    let argv: Vec<String> = std::iter::once(helper.to_string_lossy().into_owned()).chain(args.iter().map(|a| a.to_string())).collect();
    exec(&argv, stdin, "", until)
}

/// What to do about a state of the model that the helper tells, if anything.
fn advice(state: &str) -> Option<String> {
    match state {
        "available" => None,
        "not_enabled" => Some(t("Turn on Apple Intelligence in System Settings")),
        "not_ready" => Some(t("Apple Intelligence is still downloading its model")),
        _ => Some(t("Apple Intelligence is not available on this device. Requires an Apple Silicon Mac running macOS Tahoe (26.0) or later with Apple Intelligence enabled in System Settings.")),
    }
}

/// The text the model makes of `text`, told what to do by `instructions`.
pub fn ask(instructions: &str, text: &str, until: Instant) -> Result<String, String> {
    let request = serde_json::json!({ "instructions": instructions, "text": text }).to_string();
    run(&[], &request, until).map_err(|e| match e.rsplit(' ').next() {
        Some(s @ ("not_enabled" | "not_ready" | "not_eligible" | "unavailable")) => advice(s).unwrap_or_default(),
        _ => e,
    })
}

/// What keeps the model from working, as last seen; it looks again in the
/// background every few seconds.
pub fn problem() -> Option<String> {
    static SEEN: Mutex<(Option<Instant>, String)> = Mutex::new((None, String::new()));
    static LOOKING: AtomicBool = AtomicBool::new(false);
    if !OFFERED {
        return advice("not_eligible");
    }
    let (at, state) = SEEN.lock().unwrap().clone();
    if at.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) && !LOOKING.swap(true, Ordering::SeqCst) {
        std::thread::spawn(|| {
            let state = run(&["check"], "", Instant::now() + Duration::from_secs(10));
            *SEEN.lock().unwrap() = (Some(Instant::now()), state.unwrap_or_else(|e| e).trim().into());
            LOOKING.store(false, Ordering::SeqCst);
        });
    }
    // Nothing to say before the first look.
    at.and_then(|_| advice(&state))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// Goes through the real helper. Without Apple Intelligence on, or before
    /// macOS 26, it has to say so instead.
    #[test]
    #[ignore = "needs the helper, which build.rs only makes with the macOS 26 SDK"]
    fn answers_or_says_why_not() {
        // The test program is somewhere under target/<profile>, by the
        // version of cargo, and the helper right in it.
        let dir = crate::engine::exe_dir();
        let name = "apple-intelligence";
        let built = dir.ancestors().skip(1).map(|d| d.join(name)).find(|p| p.is_file()).expect("the helper");
        std::fs::copy(built, dir.join(name)).unwrap();
        let until = Instant::now() + Duration::from_secs(60);
        let state = run(&["check"], "", until).unwrap_or_else(|e| e);
        let r = ask("Fix the spelling. Reply with the text only.", "helo wrld", until);
        eprintln!("{}: {r:?}", state.trim());
        assert!(["available", "not_enabled", "not_ready", "not_eligible", "unavailable"].contains(&state.trim()), "{state}");
        match advice(state.trim()) {
            Some(a) => assert_eq!(r, Err(a)),
            None => assert!(r.unwrap().to_lowercase().contains("hello")),
        }
    }
}
