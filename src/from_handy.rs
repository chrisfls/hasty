//! Brings the settings, prompts, API keys and history of Handy over. What it
//! replaces stays in config.toml.bak, and Handy's own files are only read.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::{self, Config, Prompt, Provider};
use crate::history::{self, Entry};
use crate::{catalog, hotkey};

/// What an import did.
#[derive(Default, Debug)]
pub struct Done {
    /// Where the settings it replaced are, unless they were the same.
    pub backup: Option<PathBuf>,
    pub dictations: usize,
    /// What has no match here: a model, a shortcut.
    pub left: Vec<String>,
    /// Why the history did not come along.
    pub history_error: Option<String>,
}

const STORE: &str = "settings_store.json";

/// Where Handy keeps its data, when it has any. A portable one keeps it in
/// `Data`, beside its program.
pub fn dir() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))
    };
    base.map(|b| b.join("com.pais.handy")).filter(|d| d.join(STORE).is_file())
}

/// Imports from the data folder of Handy at `from`.
pub fn import(from: &Path) -> Result<Done, String> {
    let store = from.join(STORE);
    let text = std::fs::read_to_string(&store).map_err(|e| format!("{}: {e}", store.display()))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", store.display()))?;
    let old = Config::load()?;
    let (new, left) = settings(&old, &v["settings"], from);
    let mut done = Done { left, ..Default::default() };
    if new != old {
        done.backup = Some(Config::back_up()?);
        new.save_over(&old)?;
    }
    let db = from.join("history.db");
    if db.is_file() {
        match rows(&db) {
            Ok(rows) => done.dictations = history::import(rows.iter().filter_map(|r| dictation(r, from)).collect())?,
            Err(e) => done.history_error = Some(e),
        }
    }
    Ok(done)
}

/// Settings that mean the same in both, by Handy's name and hasty's.
const SAME: &[(&str, &str)] = &[
    ("hold_threshold_ms", "hotkeys.hold_threshold_ms"),
    ("always_on_microphone", "audio.always_on"),
    ("lazy_stream_close", "audio.keep_open"),
    ("mute_while_recording", "audio.mute_while_recording"),
    ("extra_recording_buffer_ms", "audio.extra_buffer_ms"),
    ("selected_microphone", "audio.microphone"),
    ("clamshell_microphone", "audio.clamshell_microphone"),
    ("selected_output_device", "audio.output_device"),
    ("airpods_mode", "audio.airpods_mode"),
    ("transcribe_accelerator", "engine.accelerator"),
    ("selected_language", "transcription.language"),
    ("translate_to_english", "transcription.translate_to_english"),
    ("vad_enabled", "transcription.vad"),
    ("vad_backend", "transcription.vad_backend"),
    ("long_form_chunking", "transcription.chunk_long_audio"),
    ("filler_word_removal_enabled", "transcription.remove_filler_words"),
    ("word_correction_threshold", "transcription.word_correction_threshold"),
    ("append_trailing_space", "transcription.append_trailing_space"),
    ("spoken_languages", "transcription.spoken_languages"),
    ("language_detection", "transcription.language_detection"),
    ("language_detection_window_secs", "transcription.language_detection_window_secs"),
    ("chinese_script", "transcription.chinese_script"),
    ("paste_method", "output.paste_method"),
    ("external_script_path", "output.script"),
    ("paste_delay_ms", "output.paste_delay_ms"),
    ("paste_delay_after_ms", "output.paste_delay_after_ms"),
    ("auto_submit", "output.auto_submit"),
    ("reliable_paste", "output.reliable_paste"),
    ("typing_tool", "output.typing_tool"),
    ("audio_feedback", "feedback.sounds"),
    ("audio_feedback_volume", "feedback.volume"),
    ("sound_theme", "feedback.sound_theme"),
    ("overlay_position", "feedback.overlay_position"),
    ("overlay_style", "feedback.overlay_style"),
    ("history_limit", "history.limit"),
    ("show_tray_icon", "app.show_tray_icon"),
    ("log_level", "app.log_level"),
    ("theme", "app.theme"),
    ("start_hidden", "app.start_hidden"),
    ("update_checks_enabled", "app.update_checks"),
    ("show_whats_new_on_update", "app.show_whats_new"),
    ("debug_mode", "app.debug_mode"),
    ("post_process_enabled", "post_process.enabled"),
];

/// Settings that take one of a few values, which hasty calls something else.
const RENAMED: &[(&str, &str, &[(&str, &str)])] = &[
    ("shortcut_activation", "hotkeys.mode", &[("push_to_talk", "hold"), ("toggle", "toggle"), ("hold_or_toggle", "hold_or_toggle")]),
    ("model_unload_timeout", "engine.unload_after", &[("never", "never"), ("immediately", "immediately"), ("min2", "2m"), ("min5", "5m"), ("min10", "10m"), ("min15", "15m"), ("hour1", "1h")]),
    ("clipboard_handling", "output.clipboard", &[("dont_modify", "dont_modify"), ("copy_to_clipboard", "copy")]),
    ("auto_submit_key", "output.auto_submit_key", &[("enter", "enter"), ("ctrl_enter", "ctrl_enter"), ("cmd_enter", "super_enter")]),
    // Handy's "never" is about deleting them.
    ("recording_retention_period", "history.keep_recordings", &[("never", "forever"), ("preserve_limit", "preserve_limit"), ("days3", "3d"), ("weeks2", "2w"), ("months3", "3m")]),
];

/// Handy's providers under the names they have here.
const PROVIDERS: &[(&str, &str)] = &[
    ("openai", "OpenAI"),
    ("zai", "Z.AI"),
    ("openrouter", "OpenRouter"),
    ("anthropic", "Anthropic"),
    ("groq", "Groq"),
    ("cerebras", "Cerebras"),
    ("bedrock_mantle", "AWS Bedrock (Mantle)"),
    ("apple_intelligence", "Apple Intelligence"),
];

/// Whether Handy's default differs from hasty's for a reason, and `v` is it.
fn untouched(key: &str, v: &Value) -> bool {
    match key {
        "start_hidden" => v == false,
        "log_level" => v == "debug",
        "paste_delay_after_ms" => v == 60,
        _ => false,
    }
}

/// `old` with the settings `h` of a Handy whose data is in `from`, and what
/// has no match here.
fn settings(old: &Config, h: &Value, from: &Path) -> (Config, Vec<String>) {
    let mut c = old.clone();
    let mut left = Vec::new();
    for (theirs, ours) in SAME {
        match &h[theirs] {
            v if untouched(theirs, v) => {}
            // No device or script is chosen.
            Value::Null if h.get(theirs).is_some() => c = c.with(ours, &"".into()),
            v => c = c.with(ours, v),
        }
    }
    for (theirs, ours, names) in RENAMED {
        if let Some((_, name)) = names.iter().find(|n| h[theirs] == n.0) {
            c = c.with(ours, &(*name).into());
        }
    }
    if let (None, Some(push)) = (h.get("shortcut_activation"), h["push_to_talk"].as_bool()) {
        c.hotkeys.mode = if push { "hold" } else { "toggle" }.into();
    }
    if h.get("selected_channel").is_some() {
        c.audio.channel = h["selected_channel"].as_u64().map_or(0, |n| n as u16 + 1);
    }
    c.app.experimental |= h["experimental_enabled"] == true;
    if let Some(l) = h["app_language"].as_str() {
        c.app.language = crate::i18n::from_locale(l);
    }
    for (file, path) in [("custom_start.wav", &mut c.feedback.custom_start), ("custom_stop.wav", &mut c.feedback.custom_stop)] {
        let f = from.join(file);
        if f.is_file() {
            *path = f.display().to_string();
        }
    }
    shortcuts(&mut c, h, &mut left);
    for (theirs, words) in [("custom_words", &mut c.transcription.custom_words), ("custom_filler_words", &mut c.transcription.custom_filler_words)] {
        for w in texts(&h[theirs]) {
            if !words.contains(&w) {
                words.push(w);
            }
        }
    }
    if let Some(m) = h["selected_model"].as_str().filter(|m| !m.is_empty()) {
        match model(m, from) {
            Some(m) => c.engine.model = m,
            None => left.push(m.into()),
        }
    }
    if let Some(d) = h["transcribe_gpu_device"].as_str() {
        // `["vulkan","name","Vulkan1"]`, or by an id that hasty has no use for.
        match serde_json::from_str::<Vec<String>>(d).ok().as_deref() {
            Some([_, by, name]) if by == "name" => c.engine.gpu_device = name.clone(),
            _ => left.push("GPU".into()),
        }
    }
    c.app.onboarded |= h["onboarding_completed"] == true && c.model_path().is_file();
    post_process(&mut c, h);
    (c, left)
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|w| w.as_str().map(String::from)).collect()
}

fn shortcuts(c: &mut Config, h: &Value, left: &mut Vec<String>) {
    let implementation = h["keyboard_implementation"].as_str().unwrap_or_default();
    match implementation {
        "none" => c.hotkeys.implementation = "none".into(),
        // The default on Linux, where hasty's covers it.
        "tauri" if !cfg!(target_os = "linux") => c.hotkeys.implementation = "register_hotkey".into(),
        _ => {}
    }
    let k = &mut c.hotkeys;
    for (theirs, ours) in [("transcribe", &mut k.transcribe), ("transcribe_with_post_process", &mut k.transcribe_post_process), ("cancel", &mut k.cancel)] {
        let Some(keys) = h["bindings"][theirs]["current_binding"].as_str() else { continue };
        // Handy's own key library calls Backspace "delete", as Macs do.
        let name = |k: &str| match k.trim() {
            "delete" if implementation == "handy_keys" => "backspace".to_string(),
            "forwarddelete" => "delete".to_string(),
            k => k.to_string(),
        };
        let named = keys.to_lowercase().split('+').map(name).collect::<Vec<_>>().join("+");
        match hotkey::normalize(&named) {
            Ok(n) => *ours = n,
            Err(_) if keys.is_empty() => ours.clear(),
            Err(_) => left.push(keys.into()),
        }
    }
}

/// The `engine.model` value for a model Handy calls `m`, when its file is
/// still there.
fn model(m: &str, from: &Path) -> Option<String> {
    if let Some(e) = catalog::entries().into_iter().find(|e| e.id == m || e.is_selected(m)) {
        if e.installed() {
            return Some(e.config_value());
        }
    }
    let file = m.rsplit('/').next()?;
    let own = [file.to_string(), format!("{file}.gguf"), format!("{file}.bin")].map(|f| from.join("models").join(f));
    // A portable Handy has a Hugging Face cache of its own.
    let cached = config::in_hub(&from.join("huggingface").join("hub"), m);
    own.into_iter().chain(cached).find(|f| f.is_file()).map(|f| f.display().to_string()).or_else(|| config::model_file(m).is_file().then(|| m.into()))
}

fn post_process(c: &mut Config, h: &Value) {
    let pp = &mut c.post_process;
    let chosen = h["post_process_provider_id"].as_str().unwrap_or_default();
    for p in h["post_process_providers"].as_array().into_iter().flatten() {
        let Some(id) = p["id"].as_str() else { continue };
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let (key, model) = (text(&h["post_process_api_keys"][id]), text(&h["post_process_models"][id]));
        // Never set up, so it does nothing in Handy either.
        if key.is_empty() && model.is_empty() && !(id == chosen && id == "apple_intelligence") {
            continue;
        }
        let name = PROVIDERS.iter().find(|x| x.0 == id).map_or_else(|| text(&p["label"]), |x| x.1.into());
        let at = pp.providers.iter().position(|x| x.name == name).unwrap_or_else(|| {
            let kind = if id == "apple_intelligence" { "apple" } else if p["api_format"] == "anthropic" || id == "anthropic" { "anthropic" } else { "openai" };
            pp.providers.push(Provider {
                name: name.clone(),
                kind: kind.into(),
                structured_output: p["supports_structured_output"] == true,
                ..Default::default()
            });
            pp.providers.len() - 1
        });
        let ours = &mut pp.providers[at];
        if ours.kind != "apple" {
            ours.base_url = text(&p["base_url"]);
        }
        if !key.is_empty() {
            ours.api_key = key;
        }
        if !model.is_empty() {
            ours.model = model;
        }
        if id == chosen {
            pp.provider = name;
        }
    }
    let selected = h["post_process_selected_prompt_id"].as_str().unwrap_or_default();
    for p in h["post_process_prompts"].as_array().into_iter().flatten() {
        let (Some(id), Some(name), Some(text)) = (p["id"].as_str(), p["name"].as_str(), p["prompt"].as_str()) else { continue };
        // hasty has its own version of the one Handy comes with.
        if id == "default_improve_transcriptions" && id != selected {
            continue;
        }
        let known = pp.prompts.iter().find(|x| x.text == text).map(|x| x.name.clone());
        let name = known.unwrap_or_else(|| {
            let taken = pp.prompts.iter().any(|x| x.name == name);
            let name = if taken { format!("{name} (Handy)") } else { name.to_string() };
            pp.prompts.retain(|x| x.name != name);
            pp.prompts.push(Prompt { name: name.clone(), text: text.into() });
            name
        });
        if id == selected {
            pp.selected_prompt = name;
        }
    }
}

/// A row of Handy's history as an entry here, whether it is starred, and its
/// recording.
fn dictation(row: &HashMap<String, String>, from: &Path) -> Option<(Entry, bool, PathBuf)> {
    let get = |k: &str| row.get(k).filter(|v| !v.is_empty()).cloned();
    let said = get("transcription_text").unwrap_or_default();
    let changed = get("post_processed_text").filter(|t| *t != said);
    let e = Entry {
        time: crate::util::local_time(get("timestamp")?.parse().ok()?),
        raw: changed.is_some().then(|| said.clone()),
        text: changed.unwrap_or(said),
        post: get("post_process_requested").as_deref() == Some("1"),
        file: get("source_name"),
        ..Default::default()
    };
    // Only the name: the file is Handy's, but the row could say anything.
    let wav = from.join("recordings").join(Path::new(&get("file_name")?).file_name()?);
    Some((e, get("saved").as_deref() == Some("1"), wav))
}

/// The system's SQLite, which every Windows 10, Mac and Linux desktop has.
struct Sqlite(libloading::Library);

impl Sqlite {
    fn load() -> Result<Sqlite, String> {
        #[cfg(windows)]
        let lib = {
            use libloading::os::windows::{Library, LOAD_LIBRARY_SEARCH_SYSTEM32};
            unsafe { Library::load_with_flags("winsqlite3.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) }.map(Into::into)
        };
        #[cfg(target_os = "macos")]
        let lib = unsafe { libloading::Library::new("/usr/lib/libsqlite3.dylib") };
        #[cfg(all(unix, not(target_os = "macos")))]
        let lib = unsafe { libloading::Library::new("libsqlite3.so.0") };
        lib.map(Sqlite).map_err(|e| format!("cannot load SQLite: {e}"))
    }

    /// The rows of `sql` in the database at `path`, by column name.
    fn query(&self, path: &Path, flags: c_int, sql: &str) -> Result<Vec<HashMap<String, String>>, String> {
        type Handle = *mut c_void;
        type Open = unsafe extern "system" fn(*const c_char, *mut Handle, c_int, *const c_char) -> c_int;
        type Prepare = unsafe extern "system" fn(Handle, *const c_char, c_int, *mut Handle, *mut *const c_char) -> c_int;
        type Of = unsafe extern "system" fn(Handle) -> c_int;
        type Wait = unsafe extern "system" fn(Handle, c_int) -> c_int;
        type Text = unsafe extern "system" fn(Handle, c_int) -> *const c_char;
        type Message = unsafe extern "system" fn(Handle) -> *const c_char;
        let file = CString::new(path.to_str().ok_or("the path is not Unicode")?).map_err(|e| e.to_string())?;
        let sql = CString::new(sql).map_err(|e| e.to_string())?;
        // Each is the C function of that name, with the types SQLite's
        // documentation gives; the handles are closed before the library.
        unsafe {
            let f = |e: libloading::Error| e.to_string();
            let open = self.0.get::<Open>(b"sqlite3_open_v2\0").map_err(f)?;
            let close = self.0.get::<Of>(b"sqlite3_close\0").map_err(f)?;
            let wait = self.0.get::<Wait>(b"sqlite3_busy_timeout\0").map_err(f)?;
            let prepare = self.0.get::<Prepare>(b"sqlite3_prepare_v2\0").map_err(f)?;
            let finalize = self.0.get::<Of>(b"sqlite3_finalize\0").map_err(f)?;
            let step = self.0.get::<Of>(b"sqlite3_step\0").map_err(f)?;
            let count = self.0.get::<Of>(b"sqlite3_column_count\0").map_err(f)?;
            let name = self.0.get::<Text>(b"sqlite3_column_name\0").map_err(f)?;
            let value = self.0.get::<Text>(b"sqlite3_column_text\0").map_err(f)?;
            let message = self.0.get::<Message>(b"sqlite3_errmsg\0").map_err(f)?;
            let text = |p: *const c_char| if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() };
            let (mut db, mut q) = (std::ptr::null_mut(), std::ptr::null_mut());
            let mut rows = Vec::new();
            let mut code = open(file.as_ptr(), &mut db, flags, std::ptr::null());
            if code == OK {
                // Handy may be writing to it.
                wait(db, 2000);
                code = prepare(db, sql.as_ptr(), -1, &mut q, std::ptr::null_mut());
            }
            if code == OK {
                loop {
                    code = step(q);
                    if code != ROW {
                        break;
                    }
                    rows.push((0..count(q)).map(|i| (text(name(q, i)), text(value(q, i)))).collect());
                }
            }
            let r = if code == OK || code == DONE { Ok(rows) } else { Err(format!("{}: {}", path.display(), text(message(db)))) };
            finalize(q);
            close(db);
            r
        }
    }
}

const OK: c_int = 0;
const ROW: c_int = 100;
const DONE: c_int = 101;
const READ_ONLY: c_int = 1;

/// Handy's history. Which columns there are depends on the version of Handy.
fn rows(db: &Path) -> Result<Vec<HashMap<String, String>>, String> {
    Sqlite::load()?.query(db, READ_ONLY, "SELECT * FROM transcription_history")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn provider(id: &str, url: &str) -> Value {
        json!({"id": id, "label": "Custom", "base_url": url, "api_format": "openai", "supports_structured_output": false})
    }

    #[test]
    fn brings_the_settings_over() {
        let h = json!({
            "bindings": {
                "transcribe": {"current_binding": "Alt+Space"},
                "transcribe_with_post_process": {"current_binding": "ctrl+delete"},
                "cancel": {"current_binding": "ctrl+nosuchkey"},
            },
            "keyboard_implementation": "handy_keys",
            "shortcut_activation": "push_to_talk",
            "selected_microphone": null,
            "selected_channel": 0,
            "custom_words": ["Handy", "Kubernetes"],
            "recording_retention_period": "never",
            "model_unload_timeout": "hour1",
            "audio_feedback_volume": 0.5,
            "paste_method": "a new one",
            "start_hidden": false,
            "app_language": "pt-BR",
            "selected_model": "no-such-model",
            "transcribe_gpu_device": "[\"vulkan\",\"name\",\"Vulkan1\"]",
            "post_process_enabled": true,
            "post_process_provider_id": "custom",
            "post_process_providers": [provider("groq", "https://api.groq.com/openai/v1"), provider("cerebras", "x"), provider("custom", "http://box:1/v1")],
            "post_process_api_keys": {"groq": "k", "custom": ""},
            "post_process_models": {"custom": "m"},
            "post_process_prompts": [{"id": "default_improve_transcriptions", "name": "a", "prompt": "a"}, {"id": "p", "name": "Improve transcription", "prompt": "mine ${output}"}],
            "post_process_selected_prompt_id": "p",
        });
        let mut old = Config::default();
        old.audio.microphone = "old".into();
        old.transcription.custom_words = vec!["Handy".into()];
        old.app.experimental = true;
        let (c, left) = settings(&old, &h, Path::new("/nowhere"));
        assert_eq!(left, ["ctrl+nosuchkey", "no-such-model"]);
        assert_eq!((c.hotkeys.transcribe.as_str(), c.hotkeys.transcribe_post_process.as_str(), c.hotkeys.cancel.as_str()), ("alt+space", "ctrl+backspace", "escape"));
        assert_eq!((c.hotkeys.mode.as_str(), c.history.keep_recordings.as_str(), c.engine.unload_after.as_str()), ("hold", "forever", "1h"));
        assert_eq!((c.audio.microphone.as_str(), c.audio.channel, c.feedback.volume), ("", 1, 0.5));
        assert_eq!((c.engine.gpu_device.as_str(), c.app.language.as_str()), ("Vulkan1", "pt"));
        assert!(c.app.start_hidden && c.app.experimental);
        assert_eq!((&c.output.paste_method, &c.engine.model), (&old.output.paste_method, &old.engine.model));
        assert_eq!(c.transcription.custom_words, ["Handy", "Kubernetes"]);
        let p = |n: &str| c.post_process.providers.iter().find(|p| p.name == n).unwrap();
        assert_eq!((p("Groq").api_key.as_str(), p("Cerebras").base_url.as_str()), ("k", "https://api.cerebras.ai/v1"));
        assert_eq!((p("Custom").base_url.as_str(), p("Custom").model.as_str(), c.post_process.provider.as_str()), ("http://box:1/v1", "m", "Custom"));
        assert_eq!(c.post_process.selected_prompt, "Improve transcription (Handy)");
        assert_eq!(c.prompt(), "mine ${output}");
        // A second time changes nothing.
        assert_eq!(settings(&c, &h, Path::new("/nowhere")).0, c);
    }

    #[test]
    fn reads_the_history() {
        let db = std::env::temp_dir().join(format!("hasty-handy-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db);
        let s = Sqlite::load().unwrap();
        // Read, write and create.
        let run = |sql: &str| s.query(&db, 6, sql).unwrap();
        run("CREATE TABLE transcription_history (id INTEGER PRIMARY KEY, file_name TEXT, timestamp INTEGER, saved BOOLEAN, title TEXT, transcription_text TEXT, post_processed_text TEXT, post_process_requested BOOLEAN)");
        run("INSERT INTO transcription_history VALUES (1, '../handy-1.wav', 1797495797, 1, 't', 'um olá', 'Olá', 1), (2, 'handy-2.wav', 1797495952, 0, 't', 'two', NULL, 0)");
        let got: Vec<_> = rows(&db).unwrap().iter().filter_map(|r| dictation(r, Path::new("h"))).collect();
        let _ = std::fs::remove_file(&db);
        assert_eq!(got.len(), 2);
        let (e, starred, wav) = &got[0];
        assert_eq!((e.text.as_str(), e.raw.as_deref(), e.post, *starred), ("Olá", Some("um olá"), true, true));
        assert_eq!(*wav, Path::new("h").join("recordings").join("handy-1.wav"));
        assert!(e.time.starts_with("2026-12-1") && e.time.len() == 19, "{}", e.time);
        assert_eq!((got[1].0.text.as_str(), &got[1].0.raw, got[1].1), ("two", &None, false));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let clock = crate::util::now_string();
        assert!([now, now + 1].iter().any(|t| crate::util::local_time(*t) == clock));
        assert!(rows(Path::new("/nowhere.db")).is_err());
    }
}
