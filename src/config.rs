//! Settings live in %APPDATA%\hasty\config.toml. There is no settings window:
//! the tray menu opens this file, and hasty reloads it when it changes.

use std::path::PathBuf;

use serde::Deserialize;

pub const DEFAULT_CONFIG: &str = include_str!("../assets/config.default.toml");

#[derive(Deserialize, Clone, Debug)]
pub struct Config {
    pub hotkeys: Hotkeys,
    pub audio: Audio,
    pub engine: EngineCfg,
    pub transcription: Transcription,
    pub output: Output,
    pub feedback: Feedback,
    pub history: History,
    pub post_process: PostProcess,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Hotkeys {
    pub transcribe: String,
    pub transcribe_post_process: String,
    pub cancel: String,
    /// "hold_or_toggle" | "hold" | "toggle"
    pub mode: String,
    pub hold_threshold_ms: u64,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Audio {
    /// Part of the input device name ("" = system default).
    pub microphone: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct EngineCfg {
    pub model: String,
    /// "gpu" | "cpu"
    pub accelerator: String,
    /// Substring of a device name or description ("" = automatic).
    pub gpu_device: String,
    /// Seconds of inactivity before the model leaves memory (0 = never).
    pub unload_after_secs: u64,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Transcription {
    /// "auto" or an ISO 639-1 code such as "pt".
    pub language: String,
    pub vad: bool,
    pub vad_threshold: f32,
    pub chunk_long_audio: bool,
    pub remove_filler_words: bool,
    pub custom_words: Vec<String>,
    pub append_trailing_space: bool,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Output {
    /// "ctrl_v" | "shift_insert" | "ctrl_shift_v" | "type" | "none"
    pub paste_method: String,
    /// Put the previous clipboard text back after pasting.
    pub restore_clipboard: bool,
    pub paste_delay_ms: u64,
    pub auto_submit: bool,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Feedback {
    pub sounds: bool,
    pub overlay: bool,
    /// "top" | "bottom"
    pub overlay_position: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct History {
    pub limit: usize,
}

#[derive(Deserialize, Clone, Debug)]
pub struct PostProcess {
    /// Name of the entry in `tools` used by the post-process hotkey ("" = off).
    pub tool: String,
    /// Prompt sent on stdin; ${output} is replaced by the transcript.
    pub prompt: String,
    pub timeout_secs: u64,
    pub tools: Vec<Tool>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Tool {
    pub name: String,
    /// argv; the prompt goes to stdin, the cleaned text comes from stdout.
    pub command: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        toml::from_str(DEFAULT_CONFIG).expect("default config parses")
    }
}

/// Lays the user's keys over the defaults, so a config written by an older
/// version, or one that sets only a few keys, still loads.
fn merge(base: &mut toml::Table, user: toml::Table) {
    for (k, v) in user {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(u)) => merge(b, u),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

impl Config {
    fn parse(text: &str) -> Result<Config, String> {
        let mut base: toml::Table = toml::from_str(DEFAULT_CONFIG).map_err(|e| e.to_string())?;
        let user: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        merge(&mut base, user);
        toml::Value::Table(base).try_into().map_err(|e: toml::de::Error| e.to_string())
    }
}


impl Config {
    pub fn dir() -> PathBuf {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("hasty")
    }

    pub fn path() -> PathBuf {
        Self::dir().join("config.toml")
    }

    /// Reads the config, writing the defaults on first run.
    pub fn load() -> Result<Config, String> {
        let path = Self::path();
        if !path.exists() {
            let _ = std::fs::create_dir_all(Self::dir());
            std::fs::write(&path, DEFAULT_CONFIG).map_err(|e| e.to_string())?;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Changes one key in the file, keeping comments and layout.
    pub fn set(section: &str, key: &str, value: &str) -> Result<(), String> {
        let path = Self::path();
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
        doc[section][key] = toml_edit::value(value);
        std::fs::write(&path, doc.to_string()).map_err(|e| e.to_string())
    }

    pub fn language(&self) -> Option<String> {
        match self.transcription.language.as_str() {
            "" | "auto" => None,
            l => Some(l.to_string()),
        }
    }

    pub fn model_path(&self) -> PathBuf {
        let m = &self.engine.model;
        let p = PathBuf::from(m);
        if p.is_absolute() {
            return p;
        }
        // "owner/repo/file.gguf" resolves in the Hugging Face cache, where
        // Handy already downloaded it.
        let parts: Vec<&str> = m.splitn(3, '/').collect();
        if parts.len() == 3 {
            let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
            let repo = home
                .join(".cache/huggingface/hub")
                .join(format!("models--{}--{}", parts[0], parts[1]))
                .join("snapshots");
            if let Ok(rd) = std::fs::read_dir(&repo) {
                for snap in rd.flatten() {
                    let f = snap.path().join(parts[2]);
                    if f.exists() {
                        return f;
                    }
                }
            }
        }
        Self::dir().join("models").join(m)
    }
}
