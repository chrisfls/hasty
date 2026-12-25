//! Post-processing through any CLI or script: prompt on stdin, result on
//! stdout. On Windows it runs with CREATE_NO_WINDOW so no console window
//! flashes, also for .cmd shims (npm's claude.cmd) and PowerShell scripts.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::{Config, Provider};
use crate::log;
use crate::util::expand_env;

/// The processed text. Err (with the reason) when the provider failed;
/// the caller then keeps the transcript, as Handy does.
pub fn run(cfg: &Config, text: &str) -> Result<String, String> {
    let pp = &cfg.post_process;
    if text.trim().is_empty() {
        return Ok(text.to_string());
    }
    let p = pp
        .providers
        .iter()
        .find(|t| t.name == pp.provider)
        .ok_or_else(|| format!("no provider named '{}'", pp.provider))?;
    let t = Instant::now();
    let prompt = cfg.prompt().replace("${output}", text);
    // For everything it takes, second tries included.
    let until = t + Duration::from_secs(pp.timeout_secs.max(1));
    let r = match p.kind.as_str() {
        "openai" if p.structured_output => structured(p, &cfg.prompt(), text, until).or_else(|e| {
            if Instant::now() >= until || crate::worker::aborted() {
                return Err(e);
            }
            log!("structured output failed ({e}); asking again as plain text");
            http(p, &prompt, until)
        }),
        "openai" | "anthropic" => http(p, &prompt, until),
        "apple" => crate::apple::ask(cfg.prompt().replace("${output}", "").trim(), text, until),
        _ if p.command.is_empty() => Err("empty command".into()),
        _ => exec(&p.command, &prompt, text, until),
    };
    let r = match r.map(|out| clean(&out)) {
        Ok(out) if !out.is_empty() => {
            log!("post-process '{}' took {} ms", p.name, t.elapsed().as_millis());
            Ok(out)
        }
        Ok(_) => Err(format!("'{}' printed nothing", p.name)),
        Err(e) => Err(format!("'{}' failed: {e}", p.name)),
    };
    if let Err(e) = &r {
        log!("post-process {e}; keeping the transcript");
    }
    r
}

/// Drops a leading <think> block, which some endpoints cannot turn off, and
/// the invisible characters some models insert, as Handy does.
fn clean(s: &str) -> String {
    let mut s = s.trim();
    if let Some(rest) = s.strip_prefix("<think>") {
        if let Some(end) = rest.find("</think>") {
            s = rest[end + "</think>".len()..].trim_start();
        }
    }
    s.replace(['\u{200B}', '\u{200C}', '\u{200D}', '\u{FEFF}'], "").trim().to_string()
}

/// Handy's structured output: the prompt is the system message, the
/// transcript the user message, and the reply JSON {"transcription": ...}.
fn structured(p: &Provider, template: &str, transcript: &str, until: Instant) -> Result<String, String> {
    let system = template.replace("${output}", "").trim().to_string();
    let mut body = serde_json::json!({
        "model": p.model,
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": transcript}],
        "response_format": {"type": "json_schema", "json_schema": {"name": "transcription_output", "strict": true,
            "schema": {"type": "object", "properties": {"transcription": {"type": "string",
                "description": "The cleaned and processed transcription text"}},
                "required": ["transcription"], "additionalProperties": false}}},
    });
    let out = without_reasoning(p, &mut body, |b| chat(p, "chat/completions", b, until))?;
    let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| format!("bad response: {e}"))?;
    let content = clean(&reply(&v)?);
    Ok(match serde_json::from_str::<serde_json::Value>(&content) {
        Ok(j) => j["transcription"].as_str().map(String::from).unwrap_or(content),
        Err(_) => content,
    })
}

/// Chat request to an OpenAI-compatible or Anthropic API through curl, which
/// ships with Windows 10+, macOS and Linux; no HTTP/TLS stack in hasty.
fn http(p: &Provider, prompt: &str, until: Instant) -> Result<String, String> {
    let anthropic = p.kind == "anthropic";
    let mut body = if anthropic {
        serde_json::json!({"model": p.model, "max_tokens": 4096, "messages": [{"role": "user", "content": prompt}]})
    } else {
        serde_json::json!({"model": p.model, "messages": [{"role": "user", "content": prompt}]})
    };
    let out = if anthropic {
        chat(p, "messages", &body, until)?
    } else {
        without_reasoning(p, &mut body, |b| chat(p, "chat/completions", b, until))?
    };
    let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| format!("bad response: {e}"))?;
    reply(&v)
}

/// The field that tells the endpoint not to reason first, which takes seconds
/// and rarely helps here. As in Handy, only OpenRouter and the endpoints it has
/// no preset for get one.
fn reasoning_off(p: &Provider) -> Option<(&'static str, serde_json::Value)> {
    let url = expand_env(&p.base_url).to_lowercase();
    let host = url.split("://").last().unwrap_or("").split('/').next().unwrap_or("");
    let is = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    if is("openrouter.ai") {
        Some(("reasoning", serde_json::json!({"effort": "none", "exclude": true})))
    } else if is("deepseek.com") {
        Some(("thinking", serde_json::json!({"type": "disabled"})))
    } else if ["openai.com", "z.ai", "groq.com", "cerebras.ai", "api.aws"].into_iter().any(is) {
        None
    } else {
        Some(("reasoning_effort", "none".into()))
    }
}

/// Sends `body` with reasoning turned off, and again without that when the
/// endpoint refuses it. It remembers those that do.
fn without_reasoning(p: &Provider, body: &mut serde_json::Value, send: impl Fn(&serde_json::Value) -> Result<String, String>) -> Result<String, String> {
    static REFUSED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let key = (p.base_url.clone(), p.model.clone());
    let off = reasoning_off(p).filter(|_| !REFUSED.lock().unwrap().contains(&key));
    let Some((name, value)) = off else { return send(body) };
    body[name] = value;
    let r = send(body);
    // curl's words for an HTTP status.
    if !r.as_ref().is_err_and(|e| e.contains("error: 400") || e.contains("error: 422")) {
        return r;
    }
    if let Some(b) = body.as_object_mut() {
        b.remove(name);
    }
    let r = send(body);
    if r.is_ok() {
        log!("'{}' refuses '{name}'; asking without it", p.name);
        REFUSED.lock().unwrap().push(key);
    }
    r
}

/// The text of an OpenAI-compatible or Anthropic reply. Err when the model
/// hit its length limit, since pasting it would lose the end of the text.
fn reply(v: &serde_json::Value) -> Result<String, String> {
    if v["choices"][0]["finish_reason"] == "length" || v["stop_reason"] == "max_tokens" {
        return Err("the reply was cut off at the model's length limit".into());
    }
    let text = match v["content"].as_array() {
        Some(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect(),
        None => v["choices"][0]["message"]["content"].as_str().unwrap_or_default().to_string(),
    };
    if text.is_empty() {
        // Not the reply itself, which may hold what was said.
        let has: Vec<&str> = v.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
        return Err(format!("unexpected response: no text in it, only {}", has.join(", ")));
    }
    Ok(text)
}

/// POSTs `body` to {base_url}/{path} with the provider's key; the reply body.
fn chat(p: &Provider, path: &str, body: &serde_json::Value, until: Instant) -> Result<String, String> {
    curl(p, path, Some(&body.to_string()), until)
}

/// Runs curl with everything on its stdin, as a config file: other programs
/// can read a command line, and the key must not be there.
fn curl(p: &Provider, path: &str, body: Option<&str>, until: Instant) -> Result<String, String> {
    let argv = ["curl", "-sS", "--fail-with-body", "--config", "-"].map(String::from);
    exec(&argv, &curl_config(p, path, body, crate::proxy::system()), "", until)
}

fn curl_config(p: &Provider, path: &str, body: Option<&str>, system: Option<crate::proxy::Proxy>) -> String {
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace(['\r', '\n'], "");
    let key = expand_env(&p.api_key);
    let url = format!("{}/{path}", expand_env(&p.base_url).trim_end_matches('/'));
    // A server that is off fails soon, and one on this machine is never asked
    // through the proxy the system may have. This replaces curl's own reading
    // of NO_PROXY.
    let own = ["no_proxy", "NO_PROXY"].iter().find_map(|v| std::env::var(v).ok()).filter(|v| !v.is_empty());
    let system = system.unwrap_or_default();
    let direct = own.or(Some(system.direct).filter(|d| !d.is_empty())).map(|v| if v.trim() == "*" { v } else { format!("localhost,127.0.0.1,::1,{v}") }); // no-tr
    let direct = direct.as_deref().unwrap_or("localhost,127.0.0.1,::1"); // no-tr
    let mut lines = vec![format!("url = \"{}\"", quote(&url)), "connect-timeout = 10".into(), format!("noproxy = \"{}\"", quote(direct))];
    let proxy = if url.to_lowercase().starts_with("https:") { system.https } else { system.http };
    if !proxy.is_empty() {
        lines.push(format!("proxy = \"{}\"", quote(&proxy)));
    }
    let mut header = |h: String| lines.push(format!("header = \"{}\"", quote(&h)));
    if p.kind == "anthropic" {
        header(format!("x-api-key: {key}"));
        header("anthropic-version: 2023-06-01".into());
    } else if !key.is_empty() {
        header(format!("authorization: Bearer {key}"));
    }
    if let Some(b) = body {
        header("content-type: application/json".into());
        lines.push(format!("data-binary = \"{}\"", quote(b)));
    }
    lines.join("\n") + "\n"
}

/// The model ids the provider offers (GET {base_url}/models).
pub fn list_models(p: &Provider) -> Result<Vec<String>, String> {
    let out = curl(p, "models", None, Instant::now() + Duration::from_secs(20))?;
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

/// Reads `from` in the background. What comes back gives the text, once the
/// program ended: something it left running may keep the pipe open, so the
/// end of it is waited for only a moment.
fn collect(mut from: impl Read + Send + 'static) -> impl FnOnce() -> String {
    let said = Arc::new(Mutex::new(Vec::new()));
    let (its, (tx, ended)) = (said.clone(), mpsc::channel::<()>());
    std::thread::spawn(move || {
        let _ended = tx;
        let mut part = [0; 8192];
        while let Ok(n @ 1..) = from.read(&mut part) {
            its.lock().unwrap().extend_from_slice(&part[..n]);
        }
    });
    move || {
        let _ = ended.recv_timeout(Duration::from_secs(1));
        let v = said.lock().unwrap();
        String::from_utf8_lossy(&v).into_owned()
    }
}

pub(crate) fn exec(argv: &[String], stdin: &str, transcript: &str, until: Instant) -> Result<String, String> {
    let argv: Vec<String> = argv.iter().map(|a| expand_env(a)).collect();
    let program = resolve(&argv[0]).ok_or_else(|| format!("'{}' not found in PATH", argv[0]))?;
    let mut child = crate::util::quiet_command(&program)
        .args(&argv[1..])
        .env("HASTY_TRANSCRIPT", transcript)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", program.display()))?;

    let mut sin = child.stdin.take().unwrap();
    let input = stdin.to_string();
    std::thread::spawn(move || {
        let _ = sin.write_all(input.as_bytes());
    });
    let out = collect(child.stdout.take().unwrap());
    let err = collect(child.stderr.take().unwrap());

    let began = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if crate::worker::aborted() {
            let _ = child.kill();
            return Err("cancelled".into());
        }
        if Instant::now() > until {
            let _ = child.kill();
            return Err(format!("timed out after {}s", began.elapsed().as_secs_f32().round()));
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    if !status.success() {
        return Err(format!("exit {status}: {}", err().trim()));
    }
    Ok(out())
}

/// Handy's transcription hook: `<data dir>/hooks/transcription` gets the
/// text about to be pasted on stdin, and what it prints is pasted instead.
/// History keeps the text as produced. On Windows the hook may also be
/// transcription.exe, .cmd, .bat or .ps1. A hook that fails or runs past 30
/// seconds leaves the text as it was.
pub fn hook(text: &str) -> String {
    hook_in(&crate::config::Config::dir().join("hooks"), text)
}

fn hook_in(dir: &std::path::Path, text: &str) -> String {
    #[cfg(windows)]
    let names = ["transcription", "transcription.exe", "transcription.cmd", "transcription.bat", "transcription.ps1"];
    #[cfg(unix)]
    let names = ["transcription"];
    let Some(path) = names.iter().map(|n| dir.join(n)).find(|p| is_program(p)) else {
        return text.to_string();
    };
    if text.is_empty() {
        return String::new();
    }
    let path_s = path.to_string_lossy().into_owned();
    let argv: Vec<String> = if path_s.to_lowercase().ends_with(".ps1") {
        ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &path_s].map(String::from).to_vec()
    } else {
        vec![path_s]
    };
    match exec(&argv, text, text, Instant::now() + Duration::from_secs(30)) {
        Ok(out) => {
            // One trailing newline goes, so `echo` does not submit a line.
            let out = out.strip_suffix('\n').unwrap_or(&out);
            out.strip_suffix('\r').unwrap_or(out).to_string()
        }
        Err(e) => {
            crate::log!("transcription hook failed, pasting the original text: {e}");
            text.to_string()
        }
    }
}

fn is_program(f: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    f.is_file()
}

/// Finds a program like cmd.exe does, so "claude" finds claude.exe or the
/// claude.cmd shim npm installs.
/// Where `name` is: a path that exists, or a program on PATH.
pub fn resolve(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name);
    if p.is_absolute() || name.contains(['\\', '/']) {
        return p.exists().then_some(p);
    }
    #[cfg(windows)]
    let exts = ["exe", "cmd", "bat", "com"];
    // Unix programs have no extension; a file that is executable will do.
    #[cfg(unix)]
    let exts = [""];
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for ext in exts {
            let f = if ext.is_empty() { dir.join(name) } else { dir.join(format!("{name}.{ext}")) };
            if is_program(&f) {
                return Some(f);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{curl_config, hook_in, reply, reasoning_off, without_reasoning};
    use crate::config::Provider;

    #[test]
    fn the_key_and_the_body_reach_curl_quoted() {
        let p = Provider { kind: "openai".into(), base_url: "https://x.test/v1/".into(), api_key: "k\"1".into(), ..Default::default() };
        let body = serde_json::json!({"text": "say \"hi\"\nC:\\dir"}).to_string();
        let c = curl_config(&p, "chat", Some(&body), None);
        assert_eq!(c.lines().count(), 6);
        assert!(c.contains(r#"url = "https://x.test/v1/chat""#));
        assert!(c.contains(r#"header = "authorization: Bearer k\"1""#));
        assert!(c.contains(r#"data-binary = "{\"text\":\"say \\\"hi\\\"\\nC:\\\\dir\"}""#), "{c}");
        let system = crate::proxy::Proxy { https: "proxy.test:8080".into(), ..Default::default() };
        assert!(curl_config(&p, "chat", None, Some(system)).contains("proxy = \"proxy.test:8080\""));
    }

    #[test]
    fn replies() {
        let v = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        assert_eq!(reply(&v(r#"{"content":[{"type":"text","text":"a "},{"type":"text","text":"b"}],"stop_reason":"end_turn"}"#)).unwrap(), "a b");
        assert_eq!(reply(&v(r#"{"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#)).unwrap(), "hi");
        assert!(reply(&v(r#"{"choices":[{"message":{"content":"hal"},"finish_reason":"length"}]}"#)).is_err());
        assert!(reply(&v(r#"{"content":[{"text":"hal"}],"stop_reason":"max_tokens"}"#)).is_err());
        assert!(reply(&v(r#"{"error":"x"}"#)).is_err());
    }

    #[test]
    fn transcription_hook() {
        let dir = std::env::temp_dir().join(format!("hasty-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(hook_in(&dir, "hi"), "hi", "no hook");
        #[cfg(windows)]
        let (name, ok, bad) = ("transcription.cmd", "@echo off\r\nset /p x=\r\necho [%x%]\r\n", "@exit /b 3\r\n");
        #[cfg(unix)]
        let (name, ok, bad) = ("transcription", "#!/bin/sh\nread x\necho \"[$x]\"\n", "#!/bin/sh\nexit 3\n");
        let f = dir.join(name);
        std::fs::write(&f, ok).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(hook_in(&dir, "hello"), "[hello]");
        std::fs::write(&f, bad).unwrap();
        assert_eq!(hook_in(&dir, "hello"), "hello", "a failing hook keeps the text");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn asks_again_without_what_turns_reasoning_off() {
        let p = |url: &str| Provider { name: "x".into(), kind: "openai".into(), base_url: url.into(), ..Default::default() };
        let field = |url| reasoning_off(&p(url)).map(|f| f.0);
        assert_eq!(field("http://localhost:11434/v1"), Some("reasoning_effort"));
        assert_eq!(field("https://openrouter.ai/api/v1"), Some("reasoning"));
        assert_eq!(field("https://api.deepseek.com"), Some("thinking"));
        assert_eq!(field("https://api.openai.com/v1"), None);

        let custom = p("http://refuses.test/v1");
        let sent = std::cell::RefCell::new(Vec::new());
        let ask = || {
            without_reasoning(&custom, &mut serde_json::json!({"model": "m"}), |b| {
                let has = b["reasoning_effort"].is_string();
                sent.borrow_mut().push(has);
                if has { Err("exit 22: curl: (22) The requested URL returned error: 400".into()) } else { Ok("fine".into()) }
            })
        };
        assert_eq!((ask(), ask()), (Ok("fine".into()), Ok("fine".into())));
        assert_eq!(*sent.borrow(), [true, false, false]);
    }
}
