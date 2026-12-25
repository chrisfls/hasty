//! On Windows, links the prebuilt transcribe.cpp in vendor/transcribe and
//! copies its DLLs next to the built exe (see .cargo/config.toml). Other
//! systems build transcribe.cpp from source in transcribe-cpp-sys.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // hasty is no .app bundle. macOS reads this from the program instead,
        // and ends one that opens the microphone without saying why.
        println!("cargo:rerun-if-changed=assets/Info.plist");
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}/assets/Info.plist", std::env::var("CARGO_MANIFEST_DIR").unwrap());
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

/// Copies the DLLs into target/<profile>, where cargo puts hasty.exe.
fn stage_dlls(bin: &Path) {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    // OUT_DIR is target/<profile>/build/hasty-<hash>/out.
    let Some(profile) = out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")).and_then(Path::parent) else {
        return;
    };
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
