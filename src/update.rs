//! Release checks against GitHub (through curl, like the rest of hasty's
//! network use) and the "what's new" page after an update.

use crate::config::Config;
use crate::log;

pub const REPO: &str = "chrisfls/hasty";

pub struct Release {
    pub version: String,
    pub url: String,
}

/// The newest release when it is newer than this build; None when this
/// build is current.
pub fn check() -> Result<Option<Release>, String> {
    let out = std::process::Command::new("curl")
        .args(["-sSL", "--fail", "--max-time", "15", "-H", "accept: application/vnd.github+json"])
        .arg(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if err.contains("404") {
            return Err(format!("no release is published at github.com/{REPO} yet"));
        }
        return Err(err);
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("the reply has no tag_name")?;
    let url = v["html_url"].as_str().unwrap_or_default().to_string();
    let version = tag.trim_start_matches('v').to_string();
    Ok(newer(&version, env!("CARGO_PKG_VERSION")).then_some(Release { version, url }))
}

/// Whether version `a` is newer than `b` (dotted numbers; a pre-release
/// suffix sorts before its release).
pub fn newer(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> (Vec<u64>, bool) {
        let (core, pre) = s.split_once('-').map(|(c, _)| (c, true)).unwrap_or((s, false));
        (core.split('.').map(|p| p.parse().unwrap_or(0)).collect(), pre)
    };
    let (av, ap) = parse(a);
    let (bv, bp) = parse(b);
    match av.cmp(&bv) {
        std::cmp::Ordering::Equal => bp && !ap,
        o => o == std::cmp::Ordering::Greater,
    }
}

pub fn releases_url() -> String {
    format!("https://github.com/{REPO}/releases")
}

fn stamp_path() -> std::path::PathBuf {
    Config::dir().join("last_version.txt")
}

/// True once after this build replaced an older one; records the version.
pub fn just_updated() -> bool {
    let now = env!("CARGO_PKG_VERSION");
    let last = std::fs::read_to_string(stamp_path()).unwrap_or_default();
    let last = last.trim().to_string();
    if last != now {
        let _ = std::fs::write(stamp_path(), now);
    }
    !last.is_empty() && newer(now, &last)
}

/// Opens the release notes of this version.
pub fn show_whats_new() {
    let url = format!("https://github.com/{REPO}/releases/tag/v{}", env!("CARGO_PKG_VERSION"));
    log!("updated to {}; opening the release notes", env!("CARGO_PKG_VERSION"));
    open_url(&url);
}

pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn compares_versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("1.0.0", "1.0.0-rc1"));
        assert!(!newer("1.0.0-rc1", "1.0.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(newer("0.10.0", "0.9.3"));
    }
}
