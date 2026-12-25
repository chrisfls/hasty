//! On Windows, links the prebuilt transcribe.cpp in vendor/transcribe and
//! copies its DLLs next to the built exe (see .cargo/config.toml). Other
//! systems build transcribe.cpp from source in transcribe-cpp-sys. On Macs
//! with Apple Silicon it also builds the Apple Intelligence program.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // hasty is no .app bundle. macOS reads this from the program instead,
        // and ends one that opens the microphone without saying why.
        println!("cargo:rerun-if-changed=assets/Info.plist");
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}/assets/Info.plist", std::env::var("CARGO_MANIFEST_DIR").unwrap());
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
            apple_intelligence();
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let vendor = root.join("vendor").join("transcribe");
    println!("cargo:rerun-if-changed={}", vendor.display());
    println!("cargo:rustc-link-search=native={}", vendor.join("lib").display());
    println!("cargo:rustc-link-lib=dylib=transcribe");
    stage_dlls(&vendor.join("bin"));
}

/// target/<profile>, where cargo puts the program.
fn profile_dir() -> Option<PathBuf> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    // OUT_DIR is target/<profile>/build/hasty-<hash>/out.
    out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")).and_then(Path::parent).map(Path::to_path_buf)
}

/// Builds swift/apple-intelligence.swift next to hasty. It takes the macOS 26
/// SDK; without that, hasty builds the same and lacks only this provider.
fn apple_intelligence() {
    println!("cargo:rerun-if-changed=swift/apple-intelligence.swift");
    let Some(dir) = profile_dir() else { return };
    let built = std::process::Command::new("xcrun")
        .args(["swiftc", "-O", "-parse-as-library", "-suppress-warnings", "-target", "arm64-apple-macosx26.0", "swift/apple-intelligence.swift", "-o"])
        .arg(dir.join("apple-intelligence"))
        .output();
    let why = match built {
        Ok(o) if o.status.success() => return,
        Ok(o) => String::from_utf8_lossy(&o.stderr).lines().find(|l| l.contains("error")).unwrap_or("swiftc failed").to_string(),
        Err(e) => e.to_string(),
    };
    println!("cargo:warning=building without Apple Intelligence: {why}");
}

/// Copies the DLLs next to hasty.exe.
fn stage_dlls(bin: &Path) {
    let Some(profile) = profile_dir() else { return };
    let Ok(entries) = std::fs::read_dir(bin) else {
        println!("cargo:warning=no transcribe.cpp DLLs in {}", bin.display());
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "dll") {
            let dest = profile.join(e.file_name());
            let fresh = std::fs::metadata(&dest).and_then(|m| m.modified()).ok() >= std::fs::metadata(&p).and_then(|m| m.modified()).ok();
            if !fresh || !dest.exists() {
                let _ = std::fs::copy(&p, &dest);
            }
        }
    }
}
