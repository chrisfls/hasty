//! The command line: Handy's flags (-f, --list-models, --list-devices,
//! --toggle-transcription, ...) plus commands to set hasty up from a
//! terminal or an agent. `hasty help` lists them.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::remote::{Event, Remote};
use crate::config::{self, Config, Prompt, Provider};
use crate::{audio, catalog, decode, engine, from_handy, history, ipc, postprocess, update, util};

pub const SKILL: &str = include_str!("../skills/hasty/SKILL.md");

/// Options that take a value.
const VALUED: &[&str] = &[
    "-f", "--transcribe-file", "--model", "--device-index", "--repeat", "--language", "-n", "--dir", "--kind",
    "--base-url", "--api-key", "--model-id", "--prompt", "--provider", "--secs",
];

#[derive(Default)]
struct Args {
    pos: Vec<String>,
    flags: HashSet<String>,
    opts: HashMap<String, String>,
    /// Everything after `--`.
    rest: Vec<String>,
}

impl Args {
    fn parse(raw: &[String]) -> Result<Args, String> {
        let mut a = Args::default();
        let mut it = raw.iter();
        while let Some(s) = it.next() {
            if s == "--" {
                a.rest = it.by_ref().cloned().collect();
                break;
            }
            let numeric = s.parse::<f64>().is_ok();
            if s.starts_with('-') && s.len() > 1 && !numeric {
                if let Some((k, v)) = s.split_once('=') {
                    a.opts.insert(k.to_string(), v.to_string());
                } else if VALUED.contains(&s.as_str()) {
                    let v = it.next().ok_or_else(|| format!("{s} needs a value"))?;
                    a.opts.insert(s.clone(), v.clone());
                } else {
                    a.flags.insert(s.clone());
                }
            } else {
                a.pos.push(s.clone());
            }
        }
        Ok(a)
    }

    fn flag(&self, f: &str) -> bool {
        self.flags.contains(f)
    }

    fn opt(&self, k: &str) -> Option<&str> {
        self.opts.get(k).map(String::as_str)
    }

    fn pos(&self, i: usize) -> Option<&str> {
        self.pos.get(i).map(String::as_str)
    }

    fn need(&self, i: usize, what: &str) -> Result<&str, String> {
        self.pos(i).ok_or_else(|| format!("missing {what}; see `hasty help`"))
    }

    fn num(&self, k: &str) -> Result<Option<usize>, String> {
        self.opt(k).map(|v| v.parse().map_err(|_| format!("{k} takes a whole number"))).transpose()
    }
}

/// The launch flags Handy takes; these run the app instead of a command.
pub struct Launch {
    pub start_hidden: bool,
    pub no_tray: bool,
    pub debug: bool,
    pub command: Option<ipc::Command>,
}

impl Launch {
    /// Some when every argument is a launch or remote-control flag.
    pub fn parse(args: &[String]) -> Option<Launch> {
        let mut l = Launch { start_hidden: false, no_tray: false, debug: false, command: None };
        for a in args {
            match a.as_str() {
                "--start-hidden" => l.start_hidden = true,
                "--no-tray" => l.no_tray = true,
                "--debug" => l.debug = true,
                "--toggle-transcription" => l.command = Some(ipc::Command::ToggleTranscription),
                "--toggle-post-process" => l.command = Some(ipc::Command::TogglePostProcess),
                "--toggle-translate" => l.command = Some(ipc::Command::ToggleTranslate),
                "--cancel" => l.command = Some(ipc::Command::Cancel),
                _ => return None,
            }
        }
        Some(l)
    }
}

pub fn run(raw: &[String]) -> i32 {
    let a = match Args::parse(raw) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    let r = dispatch(&a);
    match r {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn dispatch(a: &Args) -> Result<i32, String> {
    // Handy's headless flags first: they combine (--list-devices -f x.wav).
    if a.flag("--list-devices") {
        print_devices(a.flag("--json"));
        if a.opt("-f").or(a.opt("--transcribe-file")).is_none() {
            return Ok(0);
        }
    }
    if a.flag("--list-models") {
        models_list(a, &Config::load_what_reads().0)?;
        if a.opt("-f").or(a.opt("--transcribe-file")).is_none() {
            return Ok(0);
        }
    }
    if let Some(f) = a.opt("-f").or(a.opt("--transcribe-file")) {
        // As in Handy: 2 when what was asked for can't be used, 1 when the
        // run itself fails.
        return match prepare(a, Path::new(f), true) {
            Ok(p) => transcribe(a, p, true),
            Err(e) => {
                eprintln!("error: {e}");
                Ok(2)
            }
        };
    }
    if a.flag("--quit") {
        return remote(ipc::Command::Quit);
    }
    if a.flag("--version") || a.flag("-V") {
        println!("hasty {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    if a.flag("--help") || a.flag("-h") {
        print!("{}", HELP);
        return Ok(0);
    }
    let Some(cmd) = a.pos(0) else {
        print!("{}", HELP);
        return Ok(2);
    };
    match cmd {
        "help" => {
            print!("{}", HELP);
            Ok(0)
        }
        "version" => {
            println!("hasty {}", env!("CARGO_PKG_VERSION"));
            if a.flag("--check") {
                check_update()?;
            }
            Ok(0)
        }
        "update" if a.flag("--install") => install_update(a.flag("--force")).map(|_| 0),
        "update" => check_update().map(|_| 0),
        "transcribe" => transcribe(a, prepare(a, Path::new(a.need(1, "the audio file")?), false)?, false),
        "models" => models(a),
        "download" => models_download(a.need(1, "a model id")?).map(|_| 0),
        "devices" => {
            print_devices(a.flag("--json"));
            Ok(0)
        }
        "mics" | "microphones" => {
            let cfg = Config::load()?;
            print_list(&audio::input_devices(), &cfg.audio.microphone, a.flag("--json"));
            Ok(0)
        }
        "speakers" | "outputs" => {
            let cfg = Config::load()?;
            print_list(&audio::output_devices(), &cfg.audio.output_device, a.flag("--json"));
            Ok(0)
        }
        "config" => config_cmd(a),
        "import-handy" => import_handy(a.pos(1)),
        "history" => history_cmd(a),
        "log" => log_cmd(a),
        "provider" | "providers" => provider_cmd(a),
        "prompt" | "prompts" => prompt_cmd(a),
        "skill" => skill_cmd(a),
        "status" => status(a.flag("--json")).map(|_| 0),
        "diagnose" | "keyboard-test" => diagnose(a),
        "toggle" => remote(ipc::Command::ToggleTranscription),
        "toggle-post-process" => remote(ipc::Command::TogglePostProcess),
        "toggle-translate" => remote(ipc::Command::ToggleTranslate),
        "cancel" => remote(ipc::Command::Cancel),
        "quit" | "stop" => remote(ipc::Command::Quit),
        "start" => {
            if ipc::running() {
                println!("hasty is already running");
            } else {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                std::process::Command::new(exe).arg("--start-hidden").spawn().map_err(|e| e.to_string())?;
                println!("hasty started");
            }
            Ok(0)
        }
        other => Err(format!("unknown command '{other}'; see `hasty help`")),
    }
}

/// `p` as it may be shown: the output of commands ends up in transcripts of
/// agents and in bug reports. A reference such as `${NAME}` is no secret.
fn without_key(p: &config::Provider) -> config::Provider {
    let k = p.api_key.as_str();
    let reference = k.starts_with('$') || (k.len() > 2 && k.starts_with('%') && k.ends_with('%'));
    let shown = if k.is_empty() || reference { k } else { "(hidden)" };
    config::Provider { api_key: shown.into(), ..p.clone() }
}

/// Handy's keyboard diagnostic: counts key and mouse events for a while.
fn diagnose(a: &Args) -> Result<i32, String> {
    let secs: u64 = a.opt("--secs").map(|s| s.parse().map_err(|_| format!("--secs: '{s}' is not a number"))).transpose()?.unwrap_or(10);
    eprintln!("Listening for {secs}s: press your shortcut a few times. Only event counts are recorded, never which keys.");
    let c = crate::kbdiag::run(secs)?;
    let (secure, holder) = crate::kbdiag::secure();
    let verdict = if secure && c.key_down == 0 {
        "secure_input"
    } else if c.ok() {
        "ok"
    } else if c.none() {
        "no_events"
    } else {
        "suspicious"
    };
    if a.flag("--json") {
        let mut v = serde_json::json!({"key_down": c.key_down, "key_up": c.key_up, "modifiers": c.modifiers, "mouse": c.mouse, "verdict": verdict});
        if cfg!(target_os = "macos") {
            v["secure_input"] = serde_json::json!({"on": secure, "pid": holder.as_ref().map(|h| h.0), "name": holder.as_ref().map(|h| &h.1)});
        }
        println!("{v}");
    } else {
        if secure {
            println!("Secure Input is on, {}", holder.map_or("by no visible program".into(), |(pid, name)| format!("maybe from {name} (pid {pid})")));
        }
        println!("key down {}  key up {}  modifiers {}  mouse {}", c.key_down, c.key_up, c.modifiers, c.mouse);
        println!(
            "{}",
            match verdict {
                "secure_input" => "Secure Input is blocking key events: shortcuts with a key and one side's modifier, or fn, cannot work as they are until it ends.",
                "ok" => "Key events are reaching hasty normally.",
                "no_events" => "No events captured. Did you press any keys during the test?",
                _ => "Modifier or mouse events arrived but no key events: something (an elevated window, security software, a remote session) keeps programs from seeing keys.",
            }
        );
    }
    Ok(if c.ok() { 0 } else { 1 })
}

fn remote(c: ipc::Command) -> Result<i32, String> {
    if ipc::send(c) {
        Ok(0)
    } else if matches!(c, ipc::Command::ToggleTranscription | ipc::Command::TogglePostProcess | ipc::Command::ToggleTranslate) {
        // As in Handy: start hasty, which then starts recording.
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        std::process::Command::new(exe).arg("--start-hidden").arg(c.flag()).spawn().map_err(|e| e.to_string())?;
        Ok(0)
    } else {
        eprintln!("hasty is not running");
        Ok(1)
    }
}

fn check_update() -> Result<(), String> {
    match update::check()? {
        Some(r) => println!("hasty {} is out: {}\n`hasty update --install` installs it", r.version, r.url),
        None => println!("hasty {} is the newest release", env!("CARGO_PKG_VERSION")),
    }
    Ok(())
}

/// `--force` installs the newest release over the same or a newer version.
fn install_update(force: bool) -> Result<(), String> {
    let r = if force { Some(update::latest()?) } else { update::check()? };
    let Some(r) = r else {
        println!("hasty {} is the newest release", env!("CARGO_PKG_VERSION"));
        return Ok(());
    };
    update::install(&r, &|p| eprint!("\rdownloading hasty {} {p:>3}%", r.version))?;
    eprintln!();
    println!("installed hasty {}", r.version);
    Ok(())
}

// ---- transcription ---------------------------------------------------------

/// What `hasty transcribe` runs with: the settings, the name of the device
/// asked for and the audio.
type Prepared = (Config, String, Vec<f32>);

fn prepare(a: &Args, file: &Path, benchmark: bool) -> Result<Prepared, String> {
    let mut cfg = Config::load_what_reads().0.with_a_model();
    if benchmark {
        // The whole file, so that runs compare with each other and with Handy.
        cfg.transcription.vad = false;
    } else {
        // Files are always split at pauses, as the setting says.
        cfg.transcription.chunk_long_audio = true;
    }
    if a.flag("--translate") {
        cfg = cfg.translating();
    }
    if let Some(m) = a.opt("--model") {
        cfg.engine.model = resolve_model(m)?;
    }
    if let Some(l) = a.opt("--language") {
        cfg.transcription.language = l.to_string();
    }
    let requested_device = match a.num("--device-index")? {
        Some(i) => {
            let devs = engine::devices();
            let (name, _) = devs.get(i).ok_or_else(|| format!("no device {i}; see `hasty --list-devices`"))?;
            cfg.engine.accelerator = "gpu".into();
            cfg.engine.gpu_device = name.clone();
            format!("index {i}")
        }
        None => "settings".to_string(),
    };
    if cfg.engine.model.is_empty() {
        return Err("no model selected (pass --model or run `hasty models use <id>`)".into());
    }
    let pcm = decode::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    if !cfg.model_path().exists() {
        return Err(format!("model not found: {} (download one with `hasty models download <id>`)", cfg.model_path().display()));
    }
    Ok((cfg, requested_device, pcm))
}

fn transcribe(a: &Args, (cfg, requested_device, pcm): Prepared, handy_format: bool) -> Result<i32, String> {
    let audio_secs = pcm.len() as f64 / engine::SAMPLE_RATE as f64;
    let runs = a.num("--repeat")?.unwrap_or(1).max(1);
    let mut eng = Remote::new(cfg.model_path());
    let (mut load_ms, mut backend) = (0, String::new());
    let mut times: Vec<u64> = Vec::new();
    let mut out = engine::Output::default();
    let cannot = std::cell::Cell::new(false);
    for run in 0..runs {
        let t = Instant::now();
        let mut loaded = 0;
        eng.begin(&cfg, false)?;
        eng.feed(pcm.clone());
        let r = eng.finish(&cfg, &pcm, &|| cannot.get(), &mut |e| {
            if let Event::Loaded(i) = e {
                cannot.set(a.flag("--translate") && !i.translate);
                loaded = t.elapsed().as_millis() as u64;
                backend = i.backend.clone();
            }
        });
        if cannot.get() {
            return Err(format!("{} can't translate; `hasty models info <id>` says which models do", cfg.engine.model));
        }
        out = r.map_err(|e| e.to_string())?;
        times.push(t.elapsed().as_millis() as u64 - loaded);
        if run == 0 {
            load_ms = loaded;
        }
    }
    let text = std::mem::take(&mut out.text);
    let post = if a.flag("--post") { Some(postprocess::run(&cfg, &text)?) } else { None };
    let best = times.iter().copied().min().unwrap_or(0);
    let rtf = if best > 0 { audio_secs / (best as f64 / 1000.0) } else { 0.0 };
    if a.flag("--json") {
        let mut v = json!({
            "model": cfg.engine.model,
            "requested_device": requested_device,
            "bound_backend": backend,
            "audio_secs": audio_secs,
            "load_ms": load_ms,
            "transcribe_ms": times,
            "best_ms": best,
            "rtf": rtf,
            "language": out.language,
            "language_source": out.language_source,
            "text": text,
        });
        if let Some(p) = &post {
            v["post_processed"] = json!(p);
        }
        println!("{v}");
    } else if handy_format {
        println!(
            "model={} device={requested_device} backend={backend} audio={audio_secs:.2}s load={load_ms}ms best={best}ms rtf={rtf:.2}x",
            cfg.engine.model
        );
        println!("text: {text}");
        if let Some(p) = &post {
            println!("post-processed: {p}");
        }
    } else {
        println!("{}", post.as_deref().unwrap_or(&text));
    }
    Ok(0)
}

/// A catalog id, a catalog file name or a path, as an `engine.model` value.
fn resolve_model(m: &str) -> Result<String, String> {
    if let Some(e) = catalog::entries().into_iter().find(|e| e.id == m || e.file == m) {
        if !e.installed() {
            return Err(format!("{} is not downloaded; run `hasty models download {}`", e.id, e.id));
        }
        return Ok(e.config_value());
    }
    let p = PathBuf::from(m);
    if p.is_absolute() && p.exists() {
        return Ok(m.to_string());
    }
    if config::available_models().iter().any(|x| x == m) {
        return Ok(m.to_string());
    }
    Err(format!("unknown model '{m}'; see `hasty models`"))
}

fn print_devices(as_json: bool) {
    let devs = engine::devices();
    if as_json {
        let v: Vec<_> = devs.iter().enumerate().map(|(i, (n, d))| json!({"index": i, "name": n, "description": d})).collect();
        println!("{}", json!(v));
    } else if devs.is_empty() {
        println!("No transcribe-cpp compute devices registered.");
    } else {
        println!("transcribe-cpp compute devices:");
        for (i, (n, d)) in devs.iter().enumerate() {
            println!("  [{i}] {n}  {d}");
        }
    }
}

fn print_list(items: &[String], selected: &str, as_json: bool) {
    if as_json {
        println!("{}", json!(items));
        return;
    }
    let def = if selected.is_empty() { "*" } else { " " };
    println!("{def} (system default)");
    for d in items {
        let mark = if !selected.is_empty() && d.to_lowercase().contains(&selected.to_lowercase()) { "*" } else { " " };
        println!("{mark} {d}");
    }
}

// ---- models ----------------------------------------------------------------

fn models(a: &Args) -> Result<i32, String> {
    let cfg = Config::load()?;
    match a.pos(1).unwrap_or("list") {
        "list" | "ls" => models_list(a, &cfg).map(|_| 0),
        "download" | "get" => models_download(a.need(2, "a model id")?).map(|_| 0),
        "delete" | "rm" => {
            let e = find_model(a.need(2, "a model id")?)?;
            if e.in_hf_cache_only() {
                return Err(format!("{} is Handy's copy; delete it from Handy", e.id));
            }
            catalog::delete(&e)?;
            println!("deleted {}", e.id);
            Ok(0)
        }
        "use" | "select" => {
            let id = a.need(2, "a model id")?;
            let v = resolve_model(id)?;
            let key = if a.flag("--translate") { "engine.translate_model" } else { "engine.model" };
            if a.flag("--translate") && catalog::selected(&v).is_some_and(|e| !e.caps.translate) {
                return Err(format!("{id} can't translate; `hasty models info <id>` says which models do"));
            }
            Config::set_path(key, &toml::Value::String(v.clone()).to_string())?;
            println!("{key} = {v}");
            if let Some(e) = catalog::selected(&v) {
                if e.needs_detector() && engine::detector_path().is_none() {
                    println!("note: auto language needs the detector; run `hasty models download {}`", catalog::detector().map(|d| d.id).unwrap_or_default());
                }
            }
            Ok(0)
        }
        "info" | "show" => {
            let e = find_model(a.need(2, "a model id")?)?;
            model_info(&e, &cfg, a.flag("--json"));
            Ok(0)
        }
        "recommend" => {
            let langs: Vec<String> = if a.pos.len() > 2 {
                a.pos[2..].iter().flat_map(|s| s.split(',')).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
            } else if !cfg.transcription.spoken_languages.is_empty() {
                cfg.transcription.spoken_languages.clone()
            } else {
                vec![crate::i18n::resolve("auto")]
            };
            let picks = catalog::recommend(&langs);
            if a.flag("--json") {
                let v: Vec<_> = picks.iter().map(|p| json!({"id": p.id, "roles": p.roles, "status": p.status})).collect();
                println!("{}", json!(v));
            } else {
                println!("for {}:", langs.iter().map(|l| catalog::language_name(l)).collect::<Vec<_>>().join(", "));
                let all = catalog::entries();
                for p in &picks {
                    let name = all.iter().find(|e| e.id == p.id).map(|e| e.name.clone()).unwrap_or_default();
                    println!("  {:<40} {:<24} {} ({})", p.id, name, p.roles.join(", "), p.status);
                }
            }
            Ok(0)
        }
        "update" => {
            let changed = catalog::update()?;
            let (src, n) = catalog::source();
            println!("{} ({src}, {n} models)", if changed { "catalog updated" } else { "catalog already current" });
            Ok(0)
        }
        "reset" => {
            catalog::reset();
            let (src, n) = catalog::source();
            println!("using the {src} catalog ({n} models)");
            Ok(0)
        }
        other => Err(format!("unknown `models {other}`; see `hasty help`")),
    }
}

fn find_model(id: &str) -> Result<catalog::Entry, String> {
    catalog::entries()
        .into_iter()
        .chain(catalog::detector())
        .find(|e| e.id == id || e.file == id)
        .ok_or_else(|| format!("unknown model '{id}'; see `hasty models --all`"))
}

fn model_json(e: &catalog::Entry, cfg: &Config) -> serde_json::Value {
    json!({
        "id": e.id, "name": e.name, "description": e.description, "family": e.family,
        "parameters": e.parameters, "size": e.size, "file": e.file, "repo": e.repo,
        "languages": e.languages, "streaming": e.caps.streaming, "translate": e.caps.translate,
        "language_detection": e.caps.language_detection, "recommended": e.recommended, "curated": e.curated,
        "installed": e.installed(), "selected": e.is_selected(&cfg.engine.model),
        "path": e.path().map(|p| p.display().to_string()),
    })
}

fn models_list(a: &Args, cfg: &Config) -> Result<(), String> {
    let all = a.flag("--all");
    let models: Vec<catalog::Entry> = catalog::entries().into_iter().filter(|e| all || e.curated || e.installed()).collect();
    if a.flag("--json") {
        let v: Vec<_> = models.iter().map(|e| model_json(e, cfg)).collect();
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return Ok(());
    }
    println!("Available models (✓ = installed, * = selected):");
    let w = models.iter().map(|m| m.id.len()).max().unwrap_or(0);
    for m in &models {
        let mark = if m.is_selected(&cfg.engine.model) && m.installed() {
            "*"
        } else if m.installed() {
            "✓"
        } else {
            " "
        };
        let rec = if m.recommended { "  [recommended]" } else { "" };
        println!("  {mark}  {:<w$}  {:>8}  {}{rec}", m.id, catalog::human_size(m.size), m.name);
    }
    if !all {
        println!("(`hasty models --all` lists every catalog model)");
    }
    Ok(())
}

fn model_info(e: &catalog::Entry, cfg: &Config, as_json: bool) {
    if as_json {
        println!("{}", serde_json::to_string_pretty(&model_json(e, cfg)).unwrap_or_default());
        return;
    }
    println!("{} ({})", e.name, e.id);
    println!("  {}", e.description);
    println!("  size {}, {} parameters, family {}", catalog::human_size(e.size), e.parameters, e.family);
    println!("  streaming {}, translate {}, detects language {}", e.caps.streaming, e.caps.translate, e.caps.language_detection);
    println!("  languages: {}", e.languages.join(" "));
    for l in &cfg.transcription.spoken_languages {
        println!("  grade for {}: {}", catalog::language_name(l), e.grade(l).unwrap_or_else(|| "unmeasured".into()));
    }
    if let Some(s) = e.wait_secs(false) {
        println!("  about {s:.1}s for 30s of speech on a GPU");
    }
    match e.path() {
        Some(p) => println!("  on disk: {}", p.display()),
        None => println!("  not downloaded (`hasty models download {}`)", e.id),
    }
}

fn models_download(id: &str) -> Result<(), String> {
    let e = find_model(id)?;
    fetch(&e)?;
    if e.needs_detector() {
        if let Some(d) = catalog::detector().filter(|d| !d.installed()) {
            println!("{} needs the language detector for auto language; downloading it too", e.id);
            fetch(&d)?;
        }
    }
    Ok(())
}

fn fetch(e: &catalog::Entry) -> Result<(), String> {
    if e.installed() {
        println!("{} is already downloaded", e.id);
        return Ok(());
    }
    let d = catalog::Download::start(e);
    loop {
        std::thread::sleep(Duration::from_millis(300));
        match d.status() {
            catalog::Status::Done => {
                eprintln!();
                println!("saved {}", e.own_path().display());
                return Ok(());
            }
            catalog::Status::Failed(err) => {
                eprintln!();
                return Err(err);
            }
            catalog::Status::Verifying => eprint!("\rverifying {}...                 ", e.id),
            catalog::Status::Downloading => {
                let pct = if e.size > 0 { d.received() * 100 / e.size } else { 0 };
                eprint!("\r{} {pct:>3}%  {} / {}   ", e.id, catalog::human_size(d.received()), catalog::human_size(e.size));
            }
        }
    }
}

// ---- config ----------------------------------------------------------------

fn show_value(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn config_cmd(a: &Args) -> Result<i32, String> {
    match a.pos(1).unwrap_or("show") {
        "path" => println!("{}", Config::path().display()),
        "show" | "cat" => {
            Config::load()?;
            print!("{}", std::fs::read_to_string(Config::path()).map_err(|e| e.to_string())?);
        }
        "edit" => {
            Config::load()?;
            let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok();
            match editor {
                Some(ed) => {
                    let mut parts = ed.split_whitespace();
                    let prog = parts.next().unwrap_or("notepad");
                    std::process::Command::new(prog).args(parts).arg(Config::path()).status().map_err(|e| format!("{prog}: {e}"))?;
                }
                None => util::open_path(&Config::path()),
            }
        }
        "list" | "ls" => {
            let cfg = Config::load()?;
            let defaults = Config::default();
            let filter = a.pos(2).unwrap_or("");
            let rows: Vec<(String, toml::Value)> = cfg.flat().into_iter().filter(|(k, _)| k.starts_with(filter)).collect();
            if a.flag("--json") {
                let mut m = serde_json::Map::new();
                for (k, v) in &rows {
                    m.insert(k.clone(), serde_json::to_value(v).unwrap_or_default());
                }
                println!("{}", serde_json::to_string_pretty(&m).unwrap_or_default());
            } else {
                for (k, v) in rows {
                    let changed = defaults.get(&k).ok().as_ref() != Some(&v);
                    let choices = config::choices(&k).filter(|c| c.len() < 12).map(|c| format!("  ({})", c.join(" | "))).unwrap_or_default();
                    println!("{}{k} = {v}{choices}", if changed { "*" } else { " " });
                }
                println!("(* = changed from the default)");
            }
        }
        "get" => {
            let key = a.need(2, "a key such as audio.microphone")?;
            let v = Config::load()?.get(key)?;
            if a.flag("--json") {
                println!("{}", serde_json::to_value(&v).unwrap_or_default());
            } else {
                println!("{}", show_value(&v));
            }
        }
        "set" => {
            let key = a.need(2, "a key such as audio.microphone")?;
            let raw = if a.pos.len() > 3 { a.pos[3..].join(" ") } else { a.rest.join(" ") };
            if a.pos.len() <= 3 && a.rest.is_empty() {
                return Err("missing the value; `hasty config set <key> <value>`".into());
            }
            let v = Config::set_path(key, &raw)?;
            println!("{key} = {v}");
            apply_side_effects(key);
        }
        "reset" => match a.pos(2) {
            None => {
                if !a.flag("--yes") && !a.flag("-y") {
                    return Err("this replaces every setting with the default; add --yes".into());
                }
                let backup = Config::start_over()?;
                println!("config reset; the old one is at {}", backup.display());
            }
            Some(key) => {
                let v = Config::default().get(key)?;
                let v = Config::set_path(key, &v.to_string())?;
                println!("{key} = {v}");
            }
        },
        "choices" => {
            let key = a.need(2, "a key")?;
            match config::choices(key) {
                Some(c) => println!("{}", c.join("\n")),
                None => println!("{key} takes any value of its type"),
            }
        }
        other => return Err(format!("unknown `config {other}`; see `hasty help`")),
    }
    Ok(0)
}

/// Settings that live outside the config file.
fn apply_side_effects(key: &str) {
    if key == "app.autostart" {
        // Not a config key; kept for symmetry with the panel.
    }
}

fn import_handy(from: Option<&str>) -> Result<i32, String> {
    let from = from.map(PathBuf::from).or_else(from_handy::dir).ok_or("no Handy here; give its data folder, such as the `Data` of a portable one")?;
    let done = from_handy::import(&from)?;
    match &done.backup {
        Some(b) => println!("imported the settings; the old ones are at {}", b.display()),
        None => println!("the settings are Handy's already"),
    }
    println!("imported {} dictations", done.dictations);
    if let Some(e) = &done.history_error {
        eprintln!("hasty: the history stays behind: {e}");
    }
    if !done.left.is_empty() {
        println!("not here, so left as it was: {}", done.left.join(", "));
    }
    println!("quit Handy, and turn off its Launch on Startup: both take the same shortcuts");
    Ok(if done.history_error.is_some() { 1 } else { 0 })
}

// ---- history ---------------------------------------------------------------

fn history_cmd(a: &Args) -> Result<i32, String> {
    let entries = history::entries();
    let starred = history::starred();
    let pick = |i: usize| -> Result<&history::Entry, String> {
        entries.get(i.wrapping_sub(1)).ok_or_else(|| format!("no entry {i}; `hasty history` lists them (1 = newest)"))
    };
    let index = |n: usize| -> Result<usize, String> {
        a.pos(n).map(|s| s.parse::<usize>().map_err(|_| "entries are numbered 1, 2, ...".to_string())).transpose().map(|o| o.unwrap_or(1))
    };
    match a.pos(1).unwrap_or("list") {
        "list" | "ls" => {
            let n = a.num("-n")?.unwrap_or(entries.len());
            if a.flag("--json") {
                let v: Vec<_> = entries
                    .iter()
                    .take(n)
                    .enumerate()
                    .map(|(i, e)| {
                        json!({"index": i + 1, "time": e.time, "text": e.text, "starred": starred.contains(&e.time),
                            "post_processed": e.post, "translated": e.translate, "file": e.file,
                            "recording": history::recording(&e.time).map(|p| p.display().to_string())})
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else if entries.is_empty() {
                println!("no transcripts yet");
            } else {
                for (i, e) in entries.iter().take(n).enumerate() {
                    let star = if starred.contains(&e.time) { "★" } else { " " };
                    let text = if e.pending { "(being transcribed)".into() } else if e.text.is_empty() { "(not transcribed; try `hasty history retry`)".into() } else { e.text.replace('\n', " ⏎ ") };
                    println!("{:>3} {star} {}  {text}", i + 1, e.time);
                }
            }
        }
        "show" | "get" => println!("{}", pick(index(2)?)?.text),
        "copy" => {
            let x = &pick(index(2)?)?.text;
            arboard::Clipboard::new().and_then(|mut c| c.set_text(x.clone())).map_err(|e| e.to_string())?;
            println!("copied");
        }
        "star" | "unstar" => {
            let t = &pick(index(2)?)?.time;
            history::set_starred(t, a.pos(1) == Some("star"));
        }
        "delete" | "rm" => {
            let t = &pick(index(2)?)?.time;
            history::delete(t);
            println!("deleted the entry from {t}");
        }
        "retry" => {
            // The settings panel names the entry by its time and reads the
            // progress. It may close first, so nobody reading is no error.
            let e = match a.pos(2) {
                Some(t) if t.contains(':') => entries.iter().find(|e| e.time == t).ok_or_else(|| format!("no entry from {t}"))?,
                _ => pick(index(2)?)?,
            };
            let show = a.flag("--progress");
            let (text, raw) = history::retry(&Config::load()?.with_a_model(), e, &mut |percent| {
                if show {
                    let _ = writeln!(std::io::stderr(), "{}{percent}", history::PROGRESS);
                }
            })?;
            history::set_text(&e.time, &text, raw);
            if !show {
                println!("{text}");
            }
        }
        "clear" => {
            if !a.flag("--yes") && !a.flag("-y") {
                return Err("this deletes every transcript and recording except the starred ones; add --yes".into());
            }
            history::clear();
            println!("history cleared");
        }
        "path" => println!("{}", Config::dir().display()),
        other => return Err(format!("unknown `history {other}`; see `hasty help`")),
    }
    Ok(0)
}

// ---- log -------------------------------------------------------------------

fn log_cmd(a: &Args) -> Result<i32, String> {
    let path = util::log_path();
    if a.pos(1) == Some("path") {
        println!("{}", path.display());
        return Ok(0);
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let n = a.num("-n")?.unwrap_or(40);
    let lines: Vec<&str> = text.lines().collect();
    for l in &lines[lines.len().saturating_sub(n)..] {
        println!("{l}");
    }
    if a.flag("-f") || a.flag("--follow") {
        let mut pos = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        loop {
            std::thread::sleep(Duration::from_millis(400));
            let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if len < pos {
                pos = 0;
            }
            if len > pos {
                if let Ok(mut f) = std::fs::File::open(&path) {
                    let _ = f.seek(SeekFrom::Start(pos));
                    for l in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                        println!("{l}");
                    }
                }
                pos = len;
            }
        }
    }
    Ok(0)
}

// ---- providers and prompts -------------------------------------------------

fn save(old: &Config, new: &Config) -> Result<(), String> {
    new.save_over(old)
}

fn provider_cmd(a: &Args) -> Result<i32, String> {
    let old = Config::load()?;
    let mut c = old.clone();
    let pp = &mut c.post_process;
    let find = |pp: &config::PostProcess, n: &str| pp.providers.iter().position(|p| p.name == n).ok_or_else(|| format!("no provider '{n}'; `hasty provider list`"));
    match a.pos(1).unwrap_or("list") {
        "list" | "ls" => {
            if a.flag("--json") {
                println!("{}", serde_json::to_string_pretty(&pp.providers.iter().map(without_key).collect::<Vec<_>>()).unwrap_or_default());
            } else {
                for p in &pp.providers {
                    let mark = if pp.enabled && p.name == pp.provider { "*" } else { " " };
                    let what = if p.kind == "command" { p.command.join(" ") } else if p.kind == "apple" { crate::apple::OFFERED.then_some("on this Mac").unwrap_or("only on Macs with Apple Silicon").into() } else { format!("{} {}", p.base_url, p.model) };
                    println!("{mark} {:<18} {:<10} {what}", p.name, p.kind);
                }
                println!("(* = used by the post-process hotkey; post-processing is {})", if pp.enabled { "on" } else { "off" });
            }
            return Ok(0);
        }
        "show" => {
            let p = &pp.providers[find(pp, a.need(2, "a provider name")?)?];
            println!("{}", toml::to_string(&without_key(p)).map_err(|e| e.to_string())?);
            return Ok(0);
        }
        "models" => {
            let p = &pp.providers[find(pp, a.need(2, "a provider name")?)?];
            if matches!(p.kind.as_str(), "command" | "apple") {
                return Err(format!("'{}' has no list of models", p.name));
            }
            for m in postprocess::list_models(p)? {
                println!("{m}");
            }
            return Ok(0);
        }
        "test" => {
            let input = if a.pos.len() > 2 { a.pos[2..].join(" ") } else { "um so this is uh a test of the the post processing".into() };
            let mut t = c.clone();
            if let Some(n) = a.opt("--provider") {
                t.post_process.provider = n.to_string();
            }
            println!("{}", postprocess::run(&t, &input)?);
            return Ok(0);
        }
        "add" => {
            let name = a.need(2, "a name")?.to_string();
            if pp.providers.iter().any(|p| p.name == name) {
                return Err(format!("'{name}' exists; change it with `hasty provider set`"));
            }
            let kind = a.opt("--kind").unwrap_or(if a.rest.is_empty() { "openai" } else { "command" }).to_string();
            if !["command", "openai", "anthropic", "apple"].contains(&kind.as_str()) {
                return Err("--kind is command, openai, anthropic or apple (Apple Intelligence)".into());
            }
            if kind == "command" && a.rest.is_empty() {
                return Err("give the command after --, as in `hasty provider add claude -- claude -p`".into());
            }
            pp.providers.push(Provider {
                name: name.clone(),
                kind,
                command: a.rest.clone(),
                base_url: a.opt("--base-url").unwrap_or_default().to_string(),
                model: a.opt("--model-id").or(a.opt("--model")).unwrap_or_default().to_string(),
                api_key: a.opt("--api-key").unwrap_or_default().to_string(),
                structured_output: a.flag("--structured"),
            });
            println!("added provider '{name}'");
        }
        "set" => {
            let i = find(pp, a.need(2, "a provider name")?)?;
            let field = a.need(3, "a field: name, kind, command, base_url, model, api_key or structured_output")?;
            let value = if a.pos.len() > 4 { a.pos[4..].join(" ") } else { a.rest.join(" ") };
            let p = &mut pp.providers[i];
            match field {
                "name" => p.name = value,
                "kind" => p.kind = value,
                "command" => p.command = if a.rest.is_empty() { value.split_whitespace().map(String::from).collect() } else { a.rest.clone() },
                "base_url" | "url" => p.base_url = value,
                "model" => p.model = value,
                "api_key" | "key" => p.api_key = value,
                "structured_output" | "structured" => p.structured_output = matches!(value.as_str(), "true" | "on" | "yes" | "1"),
                other => return Err(format!("unknown field '{other}'")),
            }
            println!("updated '{}'", pp.providers[i].name);
        }
        "remove" | "rm" | "delete" => {
            let i = find(pp, a.need(2, "a provider name")?)?;
            let p = pp.providers.remove(i);
            if pp.provider == p.name {
                pp.enabled = false;
            }
            println!("removed '{}'", p.name);
        }
        "use" => {
            let n = a.need(2, "a provider name")?;
            find(pp, n)?;
            pp.provider = n.to_string();
            pp.enabled = true;
            println!("post-processing on, with '{n}'");
        }
        "off" => {
            pp.enabled = false;
            println!("post-processing off");
        }
        other => return Err(format!("unknown `provider {other}`; see `hasty help`")),
    }
    save(&old, &c)?;
    Ok(0)
}

fn prompt_cmd(a: &Args) -> Result<i32, String> {
    let old = Config::load()?;
    let mut c = old.clone();
    let pp = &mut c.post_process;
    let find = |pp: &config::PostProcess, n: &str| pp.prompts.iter().position(|p| p.name == n).ok_or_else(|| format!("no prompt '{n}'; `hasty prompt list`"));
    let body = |a: &Args, from: usize| -> Result<String, String> {
        let t = if a.pos.len() > from { a.pos[from..].join(" ") } else { a.rest.join(" ") };
        if t == "-" {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| e.to_string())?;
            return Ok(s);
        }
        if t.is_empty() {
            return Err("missing the prompt text (use - to read it from stdin)".into());
        }
        Ok(t)
    };
    match a.pos(1).unwrap_or("list") {
        "list" | "ls" => {
            if a.flag("--json") {
                println!("{}", serde_json::to_string_pretty(&pp.prompts).unwrap_or_default());
            } else {
                for p in &pp.prompts {
                    let mark = if p.name == pp.selected_prompt { "*" } else { " " };
                    let first = p.text.lines().next().unwrap_or("");
                    println!("{mark} {:<20} {}", p.name, first.chars().take(70).collect::<String>());
                }
            }
            return Ok(0);
        }
        "show" => {
            let n = a.pos(2).unwrap_or(&pp.selected_prompt).to_string();
            println!("{}", pp.prompts[find(pp, &n)?].text);
            return Ok(0);
        }
        "add" => {
            let name = a.need(2, "a name")?.to_string();
            if pp.prompts.iter().any(|p| p.name == name) {
                return Err(format!("'{name}' exists; change it with `hasty prompt set`"));
            }
            let text = body(a, 3)?;
            if !text.contains("${output}") {
                eprintln!("note: the prompt has no ${{output}}; the transcript is appended to it");
            }
            pp.prompts.push(Prompt { name: name.clone(), text: if text.contains("${output}") { text } else { format!("{text}\n\n${{output}}") } });
            println!("added prompt '{name}'");
        }
        "set" => {
            let i = find(pp, a.need(2, "a prompt name")?)?;
            pp.prompts[i].text = body(a, 3)?;
            println!("updated '{}'", pp.prompts[i].name);
        }
        "rename" => {
            let i = find(pp, a.need(2, "a prompt name")?)?;
            let new = a.need(3, "the new name")?.to_string();
            if pp.selected_prompt == pp.prompts[i].name {
                pp.selected_prompt = new.clone();
            }
            pp.prompts[i].name = new;
        }
        "remove" | "rm" | "delete" => {
            let i = find(pp, a.need(2, "a prompt name")?)?;
            let p = pp.prompts.remove(i);
            if pp.selected_prompt == p.name {
                pp.selected_prompt = pp.prompts.first().map(|p| p.name.clone()).unwrap_or_default();
            }
            println!("removed '{}'", p.name);
        }
        "use" => {
            let n = a.need(2, "a prompt name")?;
            find(pp, n)?;
            pp.selected_prompt = n.to_string();
            println!("using prompt '{n}'");
        }
        other => return Err(format!("unknown `prompt {other}`; see `hasty help`")),
    }
    save(&old, &c)?;
    Ok(0)
}

// ---- skill, status ---------------------------------------------------------

fn skill_cmd(a: &Args) -> Result<i32, String> {
    match a.pos(1).unwrap_or("print") {
        "print" | "show" => print!("{SKILL}"),
        "install" => {
            let dir = match a.opt("--dir") {
                Some(d) => PathBuf::from(d),
                None => config::home().join(".claude").join("skills").join("hasty"),
            };
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let f = dir.join("SKILL.md");
            std::fs::write(&f, SKILL).map_err(|e| format!("{}: {e}", f.display()))?;
            println!("installed {}", f.display());
        }
        "path" => println!("{}", config::home().join(".claude/skills/hasty/SKILL.md").display()),
        other => return Err(format!("unknown `skill {other}`; see `hasty help`")),
    }
    Ok(0)
}

fn status(as_json: bool) -> Result<(), String> {
    let cfg = Config::load()?.with_a_model();
    let model = catalog::selected(&cfg.engine.model);
    let model_name = model.as_ref().map(|e| e.name.clone()).unwrap_or_else(|| cfg.engine.model.clone());
    let installed = cfg.model_path().exists();
    let (src, n) = catalog::source();
    let pp = if cfg.post_process.enabled { format!("{} / {}", cfg.post_process.provider, cfg.post_process.selected_prompt) } else { "off".into() };
    if as_json {
        println!(
            "{}",
            json!({
                "version": env!("CARGO_PKG_VERSION"), "running": ipc::running(),
                "model": cfg.engine.model, "model_name": model_name, "model_installed": installed,
                "language": cfg.transcription.language, "spoken_languages": cfg.transcription.spoken_languages,
                "microphone": cfg.audio.microphone, "hotkey": cfg.hotkeys.transcribe,
                "translate_hotkey": cfg.hotkeys.transcribe_translate, "translate_model": cfg.engine.translate_model,
                "post_process_hotkey": cfg.hotkeys.transcribe_post_process, "post_processing": pp,
                "config": Config::path().display().to_string(), "catalog": src, "catalog_models": n,
            })
        );
        return Ok(());
    }
    println!("hasty {} {}", env!("CARGO_PKG_VERSION"), if ipc::running() { "is running" } else { "is not running" });
    println!("  model        {model_name}{}", if installed { "" } else { "  (not downloaded!)" });
    println!("  language     {} (speaks: {})", cfg.transcription.language, cfg.transcription.spoken_languages.join(", "));
    println!("  microphone   {}", if cfg.audio.microphone.is_empty() { "system default" } else { &cfg.audio.microphone });
    println!("  hotkeys      {} ({}), post-process {}", cfg.hotkeys.transcribe, cfg.hotkeys.mode, cfg.hotkeys.transcribe_post_process);
    if !cfg.hotkeys.transcribe_translate.is_empty() {
        let m = cfg.translating().engine.model;
        println!("  translate    {} ({})", cfg.hotkeys.transcribe_translate, catalog::selected(&m).map(|e| e.name).unwrap_or(m));
    }
    println!("  post-process {pp}");
    println!("  config       {}", Config::path().display());
    println!("  catalog      {src}, {n} models");
    Ok(())
}

const HELP: &str = "\
hasty: dictation in the tray. Press the hotkey, speak, and the text is pasted.

Run
  hasty [--start-hidden] [--no-tray] [--debug]   start in the tray
  hasty start | quit | status [--json]
  hasty settings [page]          open the settings panel
                                 (general models advanced post history debug about
                                 experimental welcome)
  hasty diagnose [--secs <n>] [--json]   Handy's keyboard diagnostic: do key events reach hasty?

Control the running hasty (Handy's flags)
  hasty --toggle-transcription   start or finish a recording (starts hasty if needed)
  hasty --toggle-post-process    the same, with post-processing
  hasty --toggle-translate       the same, pasted in English
  hasty --cancel                 drop the current recording

Transcribe files
  hasty -f <file> [--model <id>] [--device-index <n>] [--repeat <n>] [--json] [--post]
                                 Handy's benchmark output; wav mp3 flac ogg opus m4a...
  hasty transcribe <file> [--language <code>] [--translate] [--post] [--json]
                                 prints only the text; --translate: in English,
                                 with the translate shortcut's model

Models
  hasty models [list] [--all] [--json]       (--list-models works too)
  hasty models download|delete|use|info <id>
  hasty models use <id> --translate          the model of the translate shortcut
  hasty models recommend [languages...] [--json]
  hasty models update | reset                fetch Handy's newest catalog | go back to the embedded one
  hasty devices [--json]                     compute devices (--list-devices works too)
  hasty mics | speakers [--json]

Settings
  hasty config [show] | path | edit | list [prefix] [--json]
  hasty config get <key> | set <key> <value> | choices <key> | reset [<key>] [--yes]
  hasty import-handy [<data folder>]         Handy's settings, prompts, API keys and history
  hasty provider list | show | models | add | set | remove | use <name> | off | test [text]
      add <name> --kind apple              Apple Intelligence, on Macs with Apple Silicon
      add <name> --kind openai --base-url <url> --model-id <m> --api-key '%OPENAI_API_KEY%' [--structured]
      add <name> -- <command and args>       the prompt goes to its stdin
  hasty prompt list | show | add <name> <text> | set <name> <text> | rename | remove | use <name>

History and logs
  hasty history [list] [-n <n>] [--json] | show | copy | star | unstar | delete | retry [<n>]
  hasty history clear --yes
  hasty log [-n <n>] [-f] | log path

Agents
  hasty skill install [--dir <dir>]          install the Claude Code skill (~/.claude/skills/hasty)
  hasty skill print

  hasty version [--check] | update [--install [--force]] | help
";

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_args() {
        let a = Args::parse(&v(&["config", "set", "transcription.vad_threshold", "-0.5", "--json", "--model=x"])).unwrap();
        assert_eq!(a.pos, v(&["config", "set", "transcription.vad_threshold", "-0.5"]));
        assert!(a.flag("--json"));
        assert_eq!(a.opt("--model"), Some("x"));
        let a = Args::parse(&v(&["provider", "add", "c", "--", "claude", "-p"])).unwrap();
        assert_eq!(a.rest, v(&["claude", "-p"]));
        assert!(Args::parse(&v(&["-f"])).is_err());
        assert_eq!(Args::parse(&v(&["diagnose", "--secs", "3"])).unwrap().opt("--secs"), Some("3"));
    }

    #[test]
    fn launch_flags() {
        let l = Launch::parse(&v(&["--start-hidden", "--toggle-transcription"])).unwrap();
        assert!(l.start_hidden && l.command == Some(ipc::Command::ToggleTranscription));
        assert!(Launch::parse(&v(&["models"])).is_none());
        assert!(Launch::parse(&[]).is_some());
    }
}
