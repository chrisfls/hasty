//! Post-processing through any CLI or script: prompt on stdin, result on
//! stdout. Runs with CREATE_NO_WINDOW so no console window flashes, also for
//! .cmd shims (npm's claude.cmd) and PowerShell scripts.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::log;
use crate::util::expand_env;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Returns the processed text, or `text` unchanged on any failure.
pub fn run(cfg: &Config, text: &str) -> String {
    let pp = &cfg.post_process;
    let Some(tool) = pp.tools.iter().find(|t| t.name == pp.tool) else {
        return text.to_string();
    };
    if text.trim().is_empty() || tool.command.is_empty() {
        return text.to_string();
    }
    let t = Instant::now();
    match exec(&tool.command, &pp.prompt.replace("${output}", text), text, pp.timeout_secs) {
        Ok(out) if !out.trim().is_empty() => {
            log!("post-process '{}' took {} ms", tool.name, t.elapsed().as_millis());
            out.trim().to_string()
        }
        Ok(_) => {
            log!("post-process '{}' printed nothing; keeping the transcript", tool.name);
            text.to_string()
        }
        Err(e) => {
            log!("post-process '{}' failed: {e}", tool.name);
            text.to_string()
        }
    }
}

fn exec(argv: &[String], stdin: &str, transcript: &str, timeout: u64) -> Result<String, String> {
    let argv: Vec<String> = argv.iter().map(|a| expand_env(a)).collect();
    let program = resolve(&argv[0]).ok_or_else(|| format!("'{}' not found in PATH", argv[0]))?;
    let mut child = Command::new(&program)
        .args(&argv[1..])
        .env("LESTO_TRANSCRIPT", transcript)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("{}: {e}", program.display()))?;

    let mut sin = child.stdin.take().unwrap();
    let input = stdin.to_string();
    std::thread::spawn(move || {
        let _ = sin.write_all(input.as_bytes());
    });
    let mut sout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = sout.read_to_end(&mut v);
        v
    });
    let mut serr = child.stderr.take().unwrap();
    let err_reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = serr.read_to_end(&mut v);
        v
    });

    let deadline = Instant::now() + Duration::from_secs(timeout.max(1));
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            return Err(format!("timed out after {timeout}s"));
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let out = String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned();
    if !status.success() {
        let err = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
        return Err(format!("exit {status}: {}", err.trim()));
    }
    Ok(out)
}

/// Finds a program like cmd.exe does, so "claude" finds claude.exe or the
/// claude.cmd shim npm installs.
fn resolve(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name);
    if p.is_absolute() || name.contains(['\\', '/']) {
        return p.exists().then_some(p);
    }
    let exts = ["exe", "cmd", "bat", "com"];
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for ext in exts {
            let f = dir.join(format!("{name}.{ext}"));
            if f.is_file() {
                return Some(f);
            }
        }
    }
    None
}
