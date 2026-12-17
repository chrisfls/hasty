//! Settings live in <config dir>/hasty/config.toml. The settings panel and a
//! text editor both edit that file; hasty reloads it when it changes.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const DEFAULT_CONFIG: &str = include_str!("../assets/config.default.toml");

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
    pub cancel: String,
    /// "hold_or_toggle" | "hold" | "toggle"
    pub mode: String,
    pub hold_threshold_ms: u64,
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
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EngineCfg {
    pub model: String,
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
    /// enter | ctrl_enter | shift_enter
    pub auto_submit_key: String,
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
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct History {
    pub limit: usize,
    /// never | preserve_limit | 3d | 2w | 3m
    pub keep_recordings: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct App {
    pub show_tray_icon: bool,
    /// error | info | debug
    pub log_level: String,
    /// Settings panel colours: system | light | dark
    pub theme: String,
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
    /// command | openai | anthropic
    pub kind: String,
    /// argv for kind = "command"; the prompt goes to stdin.
    pub command: Vec<String>,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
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
        let mut base: toml::Table = toml::from_str(DEFAULT_CONFIG).map_err(|e| e.to_string())?;
        let user: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        merge(&mut base, user);
        toml::Value::Table(base).try_into().map_err(|e: toml::de::Error| e.to_string())
    }

    pub fn dir() -> PathBuf {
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

    /// Changes one string key in the file, keeping comments and layout.
    pub fn set(section: &str, key: &str, value: &str) -> Result<(), String> {
        let mut c = Self::load()?;
        let old = c.clone();
        let mut t = toml::Value::try_from(&c).map_err(|e| e.to_string())?;
        t[section][key] = toml::Value::String(value.into());
        c = t.try_into().map_err(|e: toml::de::Error| e.to_string())?;
        c.save_over(&old)
    }

    /// Writes the keys that differ from `old` into the file, keeping the
    /// user's comments and layout everywhere else.
    pub fn save_over(&self, old: &Config) -> Result<(), String> {
        let path = Self::path();
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| DEFAULT_CONFIG.to_string());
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
        std::fs::write(&path, doc.to_string()).map_err(|e| e.to_string())
    }

    pub fn language(&self) -> Option<String> {
        match self.transcription.language.as_str() {
            "" | "auto" => None,
            l => Some(l.to_string()),
        }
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
            let repo = hf_hub()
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
        models_dir().join(m)
    }
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default())
}

pub fn hf_hub() -> PathBuf {
    home().join(".cache/huggingface/hub")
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
                    if file.ends_with(".gguf") && !file.contains("vad") {
                        out.push(format!("{owner}/{r}/{file}"));
                    }
                }
            }
        }
    }
    for f in std::fs::read_dir(models_dir()).into_iter().flatten().flatten() {
        let file = f.file_name().to_string_lossy().into_owned();
        if file.ends_with(".gguf") {
            out.push(file);
        }
    }
    out.sort();
    out.dedup();
    out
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
