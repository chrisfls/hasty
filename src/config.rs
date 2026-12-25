//! Settings live in <config dir>/hasty/config.toml. The settings panel and a
//! text editor both edit that file; hasty reloads it when it changes.

use std::borrow::Cow;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The config of a new install. On Linux the app being pasted into asks
/// hasty for the text when it handles the key, so putting the old clipboard
/// back too soon pastes the old text; it gets half a second, as in Handy.
/// Terminals there take Shift+Insert, and Ctrl+V does nothing in most.
pub fn default_config() -> Cow<'static, str> {
    let text = include_str!("../assets/config.default.toml");
    if cfg!(target_os = "linux") {
        return text.replace("paste_delay_after_ms = 150", "paste_delay_after_ms = 500").replace("paste_method = \"ctrl_v\"", "paste_method = \"shift_insert\"").into();
    }
    if crate::apple::OFFERED {
        return format!("{text}\n[[post_process.providers]]\nname = \"Apple Intelligence\"\nkind = \"apple\"   # on this Mac, with no key\n").into();
    }
    text.into()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config {
    pub hotkeys: Hotkeys,
    pub audio: Audio,
    pub engine: EngineCfg,
    pub transcription: Transcription,
    pub output: Output,
    pub feedback: Feedback,
    pub history: History,
    pub app: App,
    pub post_process: PostProcess,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Hotkeys {
    pub transcribe: String,
    pub transcribe_post_process: String,
    /// Pastes the speech in English ("" = off).
    pub transcribe_translate: String,
    pub cancel: String,
    /// "hold_or_toggle" | "hold" | "toggle"
    pub mode: String,
    pub hold_threshold_ms: u64,
    /// hook | register_hotkey (plain shortcuts only) | none (CLI only)
    pub implementation: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Audio {
    /// Part of the input device name ("" = system default).
    pub microphone: String,
    pub always_on: bool,
    /// Keeps the mic open for 30 s after a recording, for quick follow-ups.
    pub keep_open: bool,
    pub mute_while_recording: bool,
    pub extra_buffer_ms: u64,
    /// 0 averages every channel; n records only channel n (1-based).
    pub channel: u16,
    /// Used instead of `microphone` while the laptop lid is closed.
    pub clamshell_microphone: String,
    /// Part of the output device name for the cues ("" = system default).
    pub output_device: String,
    /// macOS: while recording from a Bluetooth headset, play silence on its
    /// output so the headset switches to this Mac (Handy's AirPods mode).
    pub airpods_mode: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EngineCfg {
    pub model: String,
    /// The model of the translate shortcut ("" = `model`).
    pub translate_model: String,
    /// "auto" | "gpu" | "cpu"
    pub accelerator: String,
    /// Substring of a device name or description ("" = automatic).
    pub gpu_device: String,
    /// never | immediately | 2m | 5m | 10m | 15m | 1h
    pub unload_after: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Transcription {
    /// "auto" or an ISO 639-1 code such as "pt".
    pub language: String,
    pub translate_to_english: bool,
    pub vad: bool,
    pub vad_threshold: f32,
    pub chunk_long_audio: bool,
    pub remove_filler_words: bool,
    pub custom_filler_words: Vec<String>,
    pub custom_words: Vec<String>,
    pub word_correction_threshold: f64,
    pub append_trailing_space: bool,
    /// Languages the user speaks, in order of preference (ISO 639-1 codes).
    pub spoken_languages: Vec<String>,
    /// when_needed | always
    pub language_detection: String,
    pub language_detection_window_secs: u32,
    /// as_transcribed | simplified | traditional_tw | traditional_hk
    pub chinese_script: String,
    /// silero | earshot
    pub vad_backend: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Output {
    /// ctrl_v | ctrl_shift_v | shift_insert | direct | none | external_script
    pub paste_method: String,
    pub script: String,
    /// dont_modify | copy
    pub clipboard: String,
    pub paste_delay_ms: u64,
    pub paste_delay_after_ms: u64,
    pub auto_submit: bool,
    /// enter | ctrl_enter | super_enter | shift_enter
    pub auto_submit_key: String,
    /// Restore the clipboard once the target app has read it.
    pub reliable_paste: bool,
    /// Linux, direct paste: auto | wtype | kwtype | dotool | ydotool | xdotool
    pub typing_tool: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Feedback {
    pub sounds: bool,
    /// marimba | pop | custom
    pub sound_theme: String,
    pub volume: f32,
    pub custom_start: String,
    pub custom_stop: String,
    /// top | bottom | none
    pub overlay_position: String,
    /// live | minimal | none
    pub overlay_style: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct History {
    pub limit: usize,
    /// never (none are saved) | forever | preserve_limit | 3d | 2w | 3m
    pub keep_recordings: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct App {
    pub show_tray_icon: bool,
    /// error | warn | info | debug | trace
    pub log_level: String,
    /// Settings panel colours: system | light | dark
    pub theme: String,
    /// UI language: "auto" (the system's) or a code such as "pt".
    pub language: String,
    /// false opens the settings panel at every start.
    pub start_hidden: bool,
    pub update_checks: bool,
    pub show_whats_new: bool,
    pub experimental: bool,
    /// Shows the Debug page (Ctrl+Shift+D in the settings).
    pub debug_mode: bool,
    /// Set once the first-run welcome was shown.
    pub onboarded: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PostProcess {
    pub enabled: bool,
    /// Name of the entry in `providers` the post-process hotkey uses.
    pub provider: String,
    pub selected_prompt: String,
    pub timeout_secs: u64,
    pub prompts: Vec<Prompt>,
    pub providers: Vec<Provider>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Prompt {
    pub name: String,
    /// ${output} is replaced by the transcript.
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Provider {
    pub name: String,
    /// command | openai | anthropic | apple
    pub kind: String,
    /// argv for kind = "command"; the prompt goes to stdin.
    pub command: Vec<String>,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    /// Ask an HTTP provider for JSON {"transcription": ...} (response_format).
    pub structured_output: bool,
}

impl Default for Config {
    fn default() -> Self {
        toml::from_str(&default_config()).expect("default config parses")
    }
}

/// Lays the user's keys over the defaults, so a config written by an older
/// version, or one that sets only a few keys, still loads.
fn merge(base: &mut toml::Table, user: toml::Table) {
    for (k, v) in user {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(u)) => merge(b, u),
            (Some(_), v) => {
                base.insert(k, v);
            }
            // Keys this version does not know are ignored.
            (None, _) => {}
        }
    }
}

impl Config {
    fn parse(text: &str) -> Result<Config, String> {
        let mut base: toml::Table = toml::from_str(&default_config()).map_err(|e| e.to_string())?;
        let user: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        merge(&mut base, user);
        toml::Value::Table(base).try_into().map_err(|e: toml::de::Error| e.to_string().split_whitespace().collect::<Vec<_>>().join(" "))
    }

    /// Where hasty keeps everything. Portable mode, as in Handy: with a file
    /// named `portable` next to the executable, a `Data` folder beside it.
    pub fn dir() -> PathBuf {
        if let Some(d) = Self::portable_dir() {
            return d.clone();
        }
        #[cfg(windows)]
        let base = std::env::var_os("APPDATA").map(PathBuf::from);
        #[cfg(target_os = "macos")]
        let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
        #[cfg(all(unix, not(target_os = "macos")))]
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        base.unwrap_or_default().join("hasty")
    }

    fn portable_dir() -> Option<&'static PathBuf> {
        static PORTABLE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        let find = || {
            let exe = std::env::current_exe().ok()?;
            let dir = exe.parent()?;
            dir.join("portable").is_file().then(|| dir.join("Data"))
        };
        PORTABLE.get_or_init(find).as_ref()
    }

    pub fn portable() -> bool {
        Self::portable_dir().is_some()
    }

    pub fn path() -> PathBuf {
        Self::dir().join("config.toml")
    }

    /// Makes the folder, for this user's eyes only: it has API keys, texts
    /// and recordings.
    pub fn make_dir() {
        let dir = Self::dir();
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
    }

    /// The settings of the file, and what is wrong with it. One bad value
    /// leaves the others alone.
    pub fn load_what_reads() -> (Config, Option<String>) {
        match Self::load() {
            Ok(c) => (c, None),
            Err(e) => (Self::salvage(&String::from_utf8_lossy(&std::fs::read(Self::path()).unwrap_or_default())), Some(e)),
        }
    }

    /// With another installed model when the chosen one's file is gone. That
    /// is never saved: the file may come back, with its drive.
    pub fn with_a_model(mut self) -> Config {
        if let Some(m) = crate::catalog::instead_of_missing(&self) {
            self.engine.model = m;
        }
        self
    }

    /// The defaults with each value of `text` that is valid on its own.
    fn salvage(text: &str) -> Config {
        let mut good = toml::Table::new();
        let parsed = |t: &toml::Table| Self::parse(&toml::to_string(t).unwrap_or_default()).ok();
        for (section, v) in text.parse::<toml::Table>().unwrap_or_default() {
            let toml::Value::Table(keys) = v else { continue };
            for (key, v) in keys {
                let mut with = good.clone();
                if let toml::Value::Table(t) = with.entry(section.clone()).or_insert_with(|| toml::Table::new().into()) {
                    t.insert(key, v);
                }
                if parsed(&with).is_some() {
                    good = with;
                }
            }
        }
        parsed(&good).unwrap_or_default()
    }

    /// Holds other hasty processes off the file until dropped.
    fn lock() -> Option<std::fs::File> {
        crate::util::lock_file(&Self::path().with_extension("lock"))
    }

    /// Reads the config, writing the defaults on first run.
    pub fn load() -> Result<Config, String> {
        let path = Self::path();
        if !path.exists() {
            Self::make_dir();
            crate::util::write_whole(&path, &default_config()).map_err(|e| e.to_string())?;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The value at "section.key" (or a whole "section").
    pub fn get(&self, path: &str) -> Result<toml::Value, String> {
        let mut v = toml::Value::try_from(self).map_err(|e| e.to_string())?;
        for part in path.split('.') {
            v = v.get(part).cloned().ok_or_else(|| format!("unknown key '{path}'; see `hasty config list`"))?;
        }
        Ok(v)
    }

    /// Sets "section.key" from text as typed on a command line: TOML syntax
    /// (true, 5, 0.3, ["a", "b"]) or a bare string. Checks the type against
    /// the current value and the allowed values, and keeps the file's
    /// comments. Returns the value stored.
    pub fn set_path(path: &str, raw: &str) -> Result<toml::Value, String> {
        let old = Self::load()?;
        let (section, key) = path.split_once('.').ok_or("use section.key, such as audio.microphone")?;
        let cur = old.get(path)?;
        let v = coerce(&cur, raw).map_err(|e| format!("{path}: {e}"))?;
        check_choice(path, &v)?;
        let mut t = toml::Value::try_from(&old).map_err(|e| e.to_string())?;
        t[section][key] = v.clone();
        let c: Config = t.try_into().map_err(|e: toml::de::Error| e.to_string())?;
        c.save_over(&old)?;
        Ok(v)
    }

    /// Every scalar and list setting as (section.key, value).
    pub fn flat(&self) -> Vec<(String, toml::Value)> {
        let mut out = Vec::new();
        if let Ok(toml::Value::Table(t)) = toml::Value::try_from(self) {
            for (s, v) in t {
                if let toml::Value::Table(inner) = v {
                    for (k, v) in inner {
                        let tables = matches!(&v, toml::Value::Array(a) if a.iter().any(|x| x.is_table()));
                        if !tables {
                            out.push((format!("{s}.{k}"), v));
                        }
                    }
                }
            }
        }
        out
    }

    /// Writes the keys that differ from `old` into the file, keeping the
    /// user's comments and layout everywhere else.
    pub fn save_over(&self, old: &Config) -> Result<(), String> {
        let path = Self::path();
        let _lock = Self::lock();
        let text = match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => default_config().into_owned(),
            r => r.map_err(|e| format!("{}: {e}", path.display()))?,
        };
        let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
        let new = toml::Value::try_from(self).map_err(|e| e.to_string())?;
        let old = toml::Value::try_from(old).map_err(|e| e.to_string())?;
        let (toml::Value::Table(new), toml::Value::Table(old)) = (new, old) else { return Ok(()) };
        for (section, nv) in &new {
            let (Some(nt), Some(ot)) = (nv.as_table(), old.get(section).and_then(|v| v.as_table())) else {
                continue;
            };
            for (key, v) in nt {
                if ot.get(key) == Some(v) {
                    continue;
                }
                if doc.get(section).is_none() {
                    doc[section] = toml_edit::table();
                }
                doc[section.as_str()][key.as_str()] = to_item(key, v)?;
            }
        }
        crate::util::write_whole(&path, &doc.to_string()).map_err(|e| e.to_string())
    }

    /// Copies the file, and returns where to.
    pub fn back_up() -> Result<PathBuf, String> {
        let path = Self::path();
        let backup = path.with_extension("toml.bak");
        if path.exists() {
            std::fs::copy(&path, &backup).map_err(|e| format!("{}: {e}", backup.display()))?;
        }
        Ok(backup)
    }

    /// Writes the default file. Returns where the old one is.
    pub fn start_over() -> Result<PathBuf, String> {
        let backup = Self::back_up()?;
        crate::util::write_whole(&Self::path(), &default_config()).map_err(|e| e.to_string())?;
        Ok(backup)
    }

    /// These settings with `v` at "section.key", or as they are when it does
    /// not fit there.
    pub fn with(self, path: &str, v: &serde_json::Value) -> Config {
        let set = || {
            let v = toml::Value::try_from(v).ok()?;
            check_choice(path, &v).ok()?;
            let (section, key) = path.split_once('.')?;
            let mut t = toml::Value::try_from(&self).ok()?;
            *t.get_mut(section)?.get_mut(key)? = v;
            t.try_into().ok()
        };
        set().unwrap_or(self)
    }

    /// Replaces a file that cannot be read with what could be read of it.
    /// Returns where the old one is.
    pub fn repair() -> Result<PathBuf, String> {
        let (good, _) = Self::load_what_reads();
        let backup = Self::start_over()?;
        good.save_over(&Config::default())?;
        Ok(backup)
    }

    /// Seconds of inactivity before the model unloads. None = never, 0 = right
    /// after each transcription.
    pub fn unload_after_secs(&self) -> Option<u64> {
        Some(match self.engine.unload_after.as_str() {
            "never" => return None,
            "immediately" => 0,
            "2m" => 120,
            "10m" => 600,
            "15m" => 900,
            "1h" => 3600,
            _ => 300,
        })
    }

    pub fn prompt(&self) -> String {
        let p = &self.post_process;
        p.prompts
            .iter()
            .find(|x| x.name == p.selected_prompt)
            .or(p.prompts.first())
            .map(|x| x.text.clone())
            .unwrap_or_else(|| "${output}".into())
    }

    /// The settings of a take that translates to English.
    pub fn translating(&self) -> Config {
        let mut c = self.clone();
        c.transcription.translate_to_english = true;
        if !c.engine.translate_model.is_empty() {
            c.engine.model = c.engine.translate_model.clone();
        }
        c
    }

    pub fn model_path(&self) -> PathBuf {
        model_file(&self.engine.model)
    }
}

/// The file of a model named as in `engine.model`.
pub fn model_file(m: &str) -> PathBuf {
    let p = PathBuf::from(m);
    if p.is_absolute() {
        return p;
    }
    // "owner/repo/file.gguf" resolves in the Hugging Face cache, where
    // Handy already downloaded it.
    in_hub(&hf_hub(), m).unwrap_or_else(|| models_dir().join(m))
}

/// The file of "owner/repo/file.gguf" in the Hugging Face cache at `hub`.
pub fn in_hub(hub: &std::path::Path, m: &str) -> Option<PathBuf> {
    let mut parts = m.splitn(3, '/');
    let (owner, repo, file) = (parts.next()?, parts.next()?, parts.next()?);
    let snaps = std::fs::read_dir(hub.join(format!("models--{owner}--{repo}")).join("snapshots")).ok()?;
    snaps.flatten().map(|s| s.path().join(file)).find(|f| f.exists())
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default())
}

pub fn hf_hub() -> PathBuf {
    if let Some(h) = std::env::var_os("HF_HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(h).join("hub");
    }
    home().join(".cache").join("huggingface").join("hub")
}

pub fn models_dir() -> PathBuf {
    Config::dir().join("models")
}

/// Every speech model on disk, as values for `engine.model`.
pub fn available_models() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(hf_hub()) {
        for repo in rd.flatten() {
            let name = repo.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix("models--") else { continue };
            let Some((owner, r)) = rest.split_once("--") else { continue };
            let Ok(snaps) = std::fs::read_dir(repo.path().join("snapshots")) else { continue };
            for snap in snaps.flatten() {
                for f in std::fs::read_dir(snap.path()).into_iter().flatten().flatten() {
                    let file = f.file_name().to_string_lossy().into_owned();
                    if file.ends_with(".gguf") && !file.contains("vad") && is_speech_model(&f.path()) {
                        out.push(format!("{owner}/{r}/{file}"));
                    }
                }
            }
        }
    }
    for f in std::fs::read_dir(models_dir()).into_iter().flatten().flatten() {
        let file = f.file_name().to_string_lossy().into_owned();
        // Whisper's older files too, which the engine reads.
        if file.ends_with(".gguf") || (file.ends_with(".bin") && head(&f.path(), 4) == *b"lmgg") {
            out.push(file);
        }
    }
    // The language detector is a .gguf too, but no speech model.
    if let Some(d) = crate::catalog::detector() {
        out.retain(|m| m.rsplit('/').next() != Some(d.file.as_str()));
    }
    out.sort();
    out.dedup();
    out
}

fn head(path: &std::path::Path, n: u64) -> Vec<u8> {
    use std::io::Read;
    let mut v = Vec::new();
    let _ = std::fs::File::open(path).and_then(|f| f.take(n).read_to_end(&mut v));
    v
}

/// Whether the engine can transcribe with the .gguf file at `path`, going by
/// its general.architecture: the Hugging Face cache has the chat models of
/// other programs too. One that does not say it first is let through.
fn is_speech_model(path: &std::path::Path) -> bool {
    const SPEECH: [&str; 20] = [
        "canary", "canary_qwen", "cohere_asr", "cohere_v2", "funasr_nano", "gigaam", "granite_speech", "granite_speech5_ctc", "granite_speech_nar", "medasr",
        "moonshine", "moonshine_streaming", "moss", "parakeet", "qwen3_asr", "sava", "sensevoice", "voxtral", "voxtral_realtime", "whisper",
    ];
    architecture(&head(path, 256)).is_none_or(|a| SPEECH.contains(&a.as_str()))
}

/// The value of general.architecture, when it is the first key of a GGUF
/// file, as writers put it.
fn architecture(h: &[u8]) -> Option<String> {
    let text = |at: usize| {
        let n = u64::from_le_bytes(h.get(at..at + 8)?.try_into().ok()?) as usize;
        Some((h.get(at + 8..(at + 8).checked_add(n)?)?, at + 8 + n))
    };
    // Magic, version, and the numbers of tensors and keys.
    h.starts_with(b"GGUF").then_some(())?;
    let (key, at) = text(24)?;
    // 8 is a string.
    (key == b"general.architecture" && h.get(at..at + 4)? == 8u32.to_le_bytes()).then_some(())?;
    Some(String::from_utf8_lossy(text(at + 4)?.0).into_owned())
}

/// Allowed values of the settings that take one of a fixed set.
pub const CHOICES: &[(&str, &[&str])] = &[
    ("hotkeys.mode", &["hold_or_toggle", "hold", "toggle"]),
    ("hotkeys.implementation", &["hook", "register_hotkey", "none"]),
    ("engine.accelerator", &["auto", "gpu", "cpu"]),
    ("engine.unload_after", &["never", "immediately", "2m", "5m", "10m", "15m", "1h"]),
    ("transcription.language_detection", &["when_needed", "always"]),
    ("transcription.chinese_script", &["as_transcribed", "simplified", "traditional_tw", "traditional_hk"]),
    ("transcription.vad_backend", &["silero", "earshot"]),
    ("output.paste_method", &["ctrl_v", "ctrl_shift_v", "shift_insert", "direct", "none", "external_script"]),
    ("output.clipboard", &["dont_modify", "copy"]),
    ("output.auto_submit_key", &["enter", "ctrl_enter", "super_enter", "shift_enter"]),
    ("output.typing_tool", &["auto", "wtype", "kwtype", "dotool", "ydotool", "xdotool"]),
    ("feedback.sound_theme", &["marimba", "pop", "custom"]),
    ("feedback.overlay_position", &["top", "bottom", "none"]),
    ("feedback.overlay_style", &["live", "minimal", "none"]),
    ("history.keep_recordings", &["never", "forever", "preserve_limit", "3d", "2w", "3m"]),
    ("app.log_level", &["error", "warn", "info", "debug", "trace"]),
    ("app.theme", &["system", "light", "dark"]),
];

pub fn choices(path: &str) -> Option<&'static [&'static str]> {
    if path == "app.language" {
        return Some(crate::i18n::CODES);
    }
    CHOICES.iter().find(|(k, _)| *k == path).map(|(_, v)| *v)
}

fn check_choice(path: &str, v: &toml::Value) -> Result<(), String> {
    match (choices(path), v.as_str()) {
        (Some(c), Some(s)) if !c.contains(&s) => Err(format!("{path} must be one of: {}", c.join(", "))),
        _ => Ok(()),
    }
}

/// Parses `raw` into a value of the same type as `cur`.
fn coerce(cur: &toml::Value, raw: &str) -> Result<toml::Value, String> {
    use toml::Value as V;
    let parsed = toml::from_str::<toml::Table>(&format!("v = {raw}")).ok().and_then(|mut t| t.remove("v"));
    Ok(match cur {
        V::String(_) => match parsed {
            Some(V::String(s)) => V::String(s),
            _ => V::String(raw.to_string()),
        },
        V::Boolean(_) => match raw.to_lowercase().as_str() {
            "true" | "on" | "yes" | "1" => V::Boolean(true),
            "false" | "off" | "no" | "0" => V::Boolean(false),
            _ => return Err(format!("expected true or false, got '{raw}'")),
        },
        V::Integer(_) => V::Integer(raw.trim().parse().map_err(|_| format!("expected a whole number, got '{raw}'"))?),
        V::Float(_) => V::Float(raw.trim().parse().map_err(|_| format!("expected a number, got '{raw}'"))?),
        V::Array(_) => match parsed {
            Some(V::Array(a)) => V::Array(a),
            // A comma-separated list: a, b, c
            _ => V::Array(raw.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| V::String(s.into())).collect()),
        },
        _ => return Err("this setting is a table; edit it with `hasty config edit`".into()),
    })
}

fn to_item(key: &str, v: &toml::Value) -> Result<toml_edit::Item, String> {
    // Serialize as `key = value` (or [[key]] tables) and parse it back.
    let mut t = toml::Table::new();
    t.insert(key.to_string(), v.clone());
    let s = toml::to_string(&t).map_err(|e| e.to_string())?;
    let mut d: toml_edit::DocumentMut = s.parse().map_err(|e| format!("{e}"))?;
    d.remove(key).ok_or_else(|| "serialize".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_model_is() {
        let mut h = b"GGUF\x03\0\0\0".to_vec();
        h.extend([0; 16]);
        let text = |h: &mut Vec<u8>, s: &str| {
            h.extend((s.len() as u64).to_le_bytes());
            h.extend(s.as_bytes());
        };
        text(&mut h, "general.architecture");
        h.extend(8u32.to_le_bytes());
        text(&mut h, "llama");
        assert_eq!(architecture(&h).as_deref(), Some("llama"));
        assert_eq!(architecture(&h[..h.len() - 1]), None);
        assert_eq!(architecture(b"lmgg"), None);
    }

    #[test]
    fn one_bad_value_leaves_the_others() {
        let text = "[audio]\nmicrophone = \"Desk\"\nchannel = \"two\"\n[history]\nlimit = 7\n[nonsense]\na = 1\n";
        assert!(Config::parse(text).is_err());
        let c = Config::salvage(text);
        assert_eq!((c.audio.microphone.as_str(), c.audio.channel, c.history.limit), ("Desk", Config::default().audio.channel, 7));
        assert_eq!(Config::salvage("[audio\n"), Config::default());
    }

    #[test]
    fn defaults_parse_and_merge() {
        let c = Config::parse("[hotkeys]\nmode = \"hold\"\n[old]\nx = 1\n").unwrap();
        assert_eq!(c.hotkeys.mode, "hold");
        assert_eq!(c.hotkeys.transcribe, "ctrl+space");
        assert!(c.post_process.providers.len() > 3);
    }

    #[test]
    fn to_item_handles_tables_arrays() {
        let c = Config::default();
        let v = toml::Value::try_from(&c.post_process.prompts).unwrap();
        assert!(to_item("prompts", &v).unwrap().is_array_of_tables());
        assert!(to_item("x", &toml::Value::Integer(3)).unwrap().is_value());
    }
}
