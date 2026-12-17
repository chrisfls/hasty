//! Post-processing through any CLI or script: prompt on stdin, result on
//! stdout. Runs with CREATE_NO_WINDOW so no console window flashes, also for
//! .cmd shims (npm's claude.cmd) and PowerShell scripts.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::{Config, Provider};
use crate::log;
use crate::util::expand_env;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Returns the processed text, or `text` unchanged on any failure.
pub fn run(cfg: &Config, text: &str) -> String {
    let pp = &cfg.post_process;
    let Some(p) = pp.providers.iter().find(|t| t.name == pp.provider) else {
        return text.to_string();
    };
    if text.trim().is_empty() {
        return text.to_string();
    }
    let t = Instant::now();
    let prompt = cfg.prompt().replace("${output}", text);
    let r = match p.kind.as_str() {
        "openai" | "anthropic" => http(p, &prompt, pp.timeout_secs),
        _ if p.command.is_empty() => Err("empty command".into()),
        _ => exec(&p.command, &prompt, text, pp.timeout_secs),
    };
    match r {
        Ok(out) if !out.trim().is_empty() => {
            log!("post-process '{}' took {} ms", p.name, t.elapsed().as_millis());
            out.trim().to_string()
        }
        Ok(_) => {
            log!("post-process '{}' printed nothing; keeping the transcript", p.name);
            text.to_string()
        }
        Err(e) => {
            log!("post-process '{}' failed: {e}", p.name);
            text.to_string()
        }
    }
}

/// Chat request to an OpenAI-compatible or Anthropic API through curl, which
/// ships with Windows 10+, macOS and Linux; no HTTP/TLS stack in hasty.
fn http(p: &Provider, prompt: &str, timeout: u64) -> Result<String, String> {
    let base = p.base_url.trim_end_matches('/');
    let key = expand_env(&p.api_key);
    let anthropic = p.kind == "anthropic";
    let (url, body) = if anthropic {
        (
            format!("{base}/messages"),
            serde_json::json!({"model": p.model, "max_tokens": 4096,
                "messages": [{"role": "user", "content": prompt}]}),
        )
    } else {
        (
            format!("{base}/chat/completions"),
            serde_json::json!({"model": p.model, "messages": [{"role": "user", "content": prompt}]}),
        )
    };
    let mut argv: Vec<String> = ["curl", "-sS", "--fail-with-body", "-X", "POST", "-H", "content-type: application/json", "--data-binary", "@-"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut hdr = |h: String| {
        argv.push("-H".into());
        argv.push(h);
    };
    if anthropic {
        hdr(format!("x-api-key: {key}"));
        hdr("anthropic-version: 2023-06-01".into());
    } else if !key.is_empty() {
        hdr(format!("authorization: Bearer {key}"));
    }
    argv.push(url);
    let out = exec(&argv, &body.to_string(), "", timeout)?;
    let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| format!("bad response: {e}"))?;
    let text = if anthropic { &v["content"][0]["text"] } else { &v["choices"][0]["message"]["content"] };
    text.as_str().map(String::from).ok_or_else(|| format!("unexpected response: {out}"))
}

/// The model ids the provider offers (GET {base_url}/models).
pub fn list_models(p: &Provider) -> Result<Vec<String>, String> {
    let key = expand_env(&p.api_key);
    let mut argv: Vec<String> = vec!["curl".into(), "-sS".into(), "--fail-with-body".into()];
    if p.kind == "anthropic" {
        argv.extend(["-H".into(), format!("x-api-key: {key}"), "-H".into(), "anthropic-version: 2023-06-01".into()]);
    } else if !key.is_empty() {
        argv.extend(["-H".into(), format!("authorization: Bearer {key}")]);
    }
    argv.push(format!("{}/models", p.base_url.trim_end_matches('/')));
    let out = exec(&argv, "", "", 20)?;
    let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| format!("bad response: {e}"))?;
    let mut ids: Vec<String> = v["data"]
        .as_array()
        .or(v["models"].as_array())
        .ok_or_else(|| "the reply has no model list".to_string())?
        .iter()
        .filter_map(|m| m["id"].as_str().or(m["name"].as_str()).map(String::from))
        .collect();
    ids.sort();
    Ok(ids)
}

fn exec(argv: &[String], stdin: &str, transcript: &str, timeout: u64) -> Result<String, String> {
    let argv: Vec<String> = argv.iter().map(|a| expand_env(a)).collect();
    let program = resolve(&argv[0]).ok_or_else(|| format!("'{}' not found in PATH", argv[0]))?;
    let mut child = Command::new(&program)
        .args(&argv[1..])
        .env("HASTY_TRANSCRIPT", transcript)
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
