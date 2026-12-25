//! Release checks against GitHub (through curl, like the rest of hasty's
//! network use) and the "what's new" page after an update.

use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::log;

pub const REPO: &str = "chrisfls/hasty";

pub struct Release {
    pub version: String,
    pub url: String,
    /// Bytes of the file for this system, 0 when unknown.
    size: u64,
}

/// The newest release when it is newer than this build; None when this
/// build is current.
pub fn check() -> Result<Option<Release>, String> {
    let r = latest()?;
    Ok(newer(&r.version, env!("CARGO_PKG_VERSION")).then_some(r))
}

pub fn latest() -> Result<Release, String> {
    let out = crate::util::quiet_command("curl")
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
    let file = asset(&version);
    let size = v["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == file.as_str())).and_then(|a| a["size"].as_u64()).unwrap_or(0);
    Ok(Release { version, url, size })
}

/// The release file for this system.
fn asset(version: &str) -> String {
    let (os, end) = match std::env::consts::OS {
        "windows" => ("windows", "zip"),
        "macos" => ("macos", "tar.gz"),
        os => (os, "tar.gz"),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        a => a,
    };
    format!("hasty-v{version}-{os}-{arch}.{end}")
}

/// The folder hasty is installed in, when it can update itself there: where
/// an installer put it. A portable copy and a build of your own cannot, as in
/// Handy.
pub fn installed_in() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.canonicalize().ok()?.parent()?.to_path_buf();
    if Config::portable() {
        return None;
    }
    if cfg!(windows) {
        return (!dir.join("../../Cargo.toml").exists()).then_some(dir);
    }
    let prefix = dir.parent()?.to_path_buf();
    (dir.ends_with("bin") && prefix.join("share/hasty").is_dir()).then_some(prefix)
}

/// Downloads `r`, puts it in the place of this copy and restarts the hasty
/// that ran from there. `on` gets the percent downloaded. On Windows the
/// installer ends this process too, so there it returns only after a failure,
/// or when this process is not the installed copy.
pub fn install(r: &Release, on: &dyn Fn(u8)) -> Result<(), String> {
    let to = installed_in().ok_or("this copy of hasty was not put here by an installer")?;
    // Beside the old files, so that a rename puts each new one in place whole.
    let tmp = if cfg!(windows) { std::env::temp_dir() } else { to.join("share/hasty") }.join(format!("hasty-update-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let done = download(r, &tmp, on).and_then(|file| put_in_place(r, &file, &tmp, &to));
    let _ = std::fs::remove_dir_all(&tmp);
    done
}

/// The release file, checked, in `dir`.
fn download(r: &Release, dir: &Path, on: &dyn Fn(u8)) -> Result<PathBuf, String> {
    let name = asset(&r.version);
    let url = format!("https://github.com/{REPO}/releases/download/v{}/{name}", r.version);
    let (file, sum) = (dir.join(&name), dir.join(format!("{name}.sha256")));
    curl(&format!("{url}.sha256"), &sum, &|_| {})?;
    curl(&url, &file, &|got| {
        if r.size > 0 {
            on((got * 100 / r.size).min(100) as u8);
        }
    })?;
    on(100);
    let want = std::fs::read_to_string(&sum).map_err(|e| e.to_string())?;
    if want.split_whitespace().next() != Some(crate::catalog::sha256_file(&file)?.as_str()) {
        return Err("the download is damaged; its checksum differs".into());
    }
    Ok(file)
}

/// Downloads `url` to `to`; `on` gets the bytes so far.
fn curl(url: &str, to: &Path, on: &dyn Fn(u64)) -> Result<(), String> {
    let mut c = crate::util::quiet_command("curl")
        .args(["-sSL", "--fail", "--retry", "2"])
        .args(crate::util::CURL_STALLS)
        .arg("-o")
        .arg(to)
        .arg(url)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    loop {
        if let Some(s) = c.try_wait().map_err(|e| e.to_string())? {
            if s.success() {
                return Ok(());
            }
            let err = c.wait_with_output().map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string()).unwrap_or_default();
            return Err(if err.is_empty() { format!("curl failed ({s})") } else { err });
        }
        on(std::fs::metadata(to).map(|m| m.len()).unwrap_or(0));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[cfg(unix)]
fn put_in_place(r: &Release, file: &Path, tmp: &Path, prefix: &Path) -> Result<(), String> {
    if !std::process::Command::new("tar").arg("-xzf").arg(file).arg("-C").arg(tmp).status().is_ok_and(|s| s.success()) {
        return Err("cannot unpack the download".into());
    }
    let new = tmp.join("bin/hasty");
    if !std::process::Command::new(&new).arg("version").output().is_ok_and(|o| o.status.success()) {
        return Err("the new version does not start on this system".into());
    }
    let put = |from: &Path, to: PathBuf| std::fs::rename(from, &to).map_err(|e| format!("{}: {e}", to.display()));
    for f in std::fs::read_dir(tmp.join("share/hasty")).map_err(|e| e.to_string())?.flatten() {
        put(&f.path(), prefix.join("share/hasty").join(f.file_name()))?;
    }
    let exe = prefix.join("bin/hasty");
    put(&new, exe.clone())?;
    log!("updated {} to {}", prefix.display(), r.version);
    if crate::ipc::running() {
        crate::ipc::send(crate::ipc::Command::Quit);
        for _ in 0..100 {
            if !crate::ipc::running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = std::process::Command::new(exe).arg("--start-hidden").spawn();
    }
    Ok(())
}

/// The installer this build came with, run on the folder hasty is in: it ends
/// every hasty there and starts the new one.
#[cfg(windows)]
fn put_in_place(r: &Release, file: &Path, _tmp: &Path, dir: &Path) -> Result<(), String> {
    // PowerShell does not take the \\?\ that canonicalize adds.
    let dir = dir.display().to_string().trim_start_matches(r"\\?\").to_string();
    // With the output in a file: this process ends while the script runs, and
    // a write to its closed pipe would stop the script half way.
    let script = std::env::temp_dir().join("hasty-update.ps1");
    let said = std::env::temp_dir().join("hasty-update.log");
    std::fs::write(&script, include_str!("../install.ps1")).map_err(|e| e.to_string())?;
    let out = std::fs::File::create(&said).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    log!("updating {dir} to {}", r.version);
    let ok = crate::util::quiet_command("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-Zip")
        .arg(file)
        .args(["-Dir", &dir, "-NoPath", "-NoShortcut"])
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err)
        .status()
        .map_err(|e| format!("powershell: {e}"))?
        .success();
    if ok {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&std::fs::read(&said).unwrap_or_default()).trim().to_string();
    Err(said.lines().last().unwrap_or("the installer failed").to_string())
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
        // What an update on Windows leaves: it ends the hasty that ran it.
        for f in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
            if cfg!(windows) && f.file_name().to_string_lossy().starts_with("hasty-update-") {
                let _ = std::fs::remove_dir_all(f.path());
            }
        }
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
    fn names_the_release_file() {
        let name = super::asset("1.2.3");
        assert!(name.starts_with("hasty-v1.2.3-") && !name.contains("x86_64") && !name.contains("aarch64"), "{name}");
    }

    #[test]
    fn compares_versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("1.0.0", "1.0.0-rc1"));
        assert!(!newer("1.0.0-rc1", "1.0.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(newer("0.10.0", "0.9.3"));
    }
}
