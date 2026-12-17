//! Settings panel (egui). It runs as its own process (`hasty settings`), so
//! with the panel closed it costs no memory in the dictation process. Every
//! change is written to config.toml at once, keeping the file's comments; the
//! tray process picks it up from there.

use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

use eframe::egui::{self, Color32, RichText};

use crate::config::{self, Config, Prompt, Provider};
use crate::{history, hotkey, postprocess, sound, util};

pub const TITLE: &str = "hasty settings";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Audio,
    Model,
    Transcription,
    Output,
    PostProcess,
    History,
    Advanced,
}

const PAGES: [(Page, &str); 8] = [
    (Page::General, "General"),
    (Page::Audio, "Sound & mic"),
    (Page::Model, "Model"),
    (Page::Transcription, "Transcription"),
    (Page::Output, "Output"),
    (Page::PostProcess, "Post-processing"),
    (Page::History, "History"),
    (Page::Advanced, "Advanced"),
];

const LANGUAGES: &[(&str, &str)] = &[
    ("auto", "Auto-detect"),
    ("en", "English"),
    ("pt", "Portuguese"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
    ("tr", "Turkish"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh", "Chinese"),
];

struct App {
    cfg: Config,
    saved: Config,
    page: Page,
    error: String,
    /// Which hotkey field waits for a key press.
    capturing: Option<&'static str>,
    mics: Vec<String>,
    models: Vec<String>,
    devices: Option<Vec<(String, String)>>,
    autostart: bool,
    history: Vec<(String, String)>,
    /// Text boxes for list settings, parsed on edit.
    words: String,
    fillers: String,
    command: String,
    edit_provider: usize,
    edit_prompt: usize,
    test_input: String,
    test_output: String,
    test_rx: Option<Receiver<String>>,
    mtime: Option<SystemTime>,
}

fn mtime() -> Option<SystemTime> {
    std::fs::metadata(Config::path()).and_then(|m| m.modified()).ok()
}

impl App {
    fn new() -> Self {
        let (cfg, error) = match Config::load() {
            Ok(c) => (c, String::new()),
            Err(e) => (Config::default(), format!("{e}. Showing the defaults; fix the file or change a setting here to rewrite it.")),
        };
        let mut a = App {
            saved: cfg.clone(),
            cfg,
            page: Page::General,
            error,
            capturing: None,
            mics: crate::audio::input_devices(),
            models: config::available_models(),
            devices: None,
            autostart: util::autostart_enabled(),
            history: history::entries(),
            words: String::new(),
            fillers: String::new(),
            command: String::new(),
            edit_provider: 0,
            edit_prompt: 0,
            test_input: "um so I think we should uh ship it tomorrow".into(),
            test_output: String::new(),
            test_rx: None,
            mtime: mtime(),
        };
        a.sync_buffers();
        a
    }

    /// Fills the list text boxes from the config.
    fn sync_buffers(&mut self) {
        self.words = self.cfg.transcription.custom_words.join(", ");
        self.fillers = self.cfg.transcription.custom_filler_words.join(", ");
        let pp = &self.cfg.post_process;
        self.edit_provider = pp.providers.iter().position(|p| p.name == pp.provider).unwrap_or(0);
        self.edit_prompt = pp.prompts.iter().position(|p| p.name == pp.selected_prompt).unwrap_or(0);
        self.command = pp.providers.get(self.edit_provider).map(|p| p.command.join("\n")).unwrap_or_default();
    }

    fn save(&mut self) {
        if self.cfg == self.saved {
            return;
        }
        match self.cfg.save_over(&self.saved) {
            Ok(()) => {
                self.saved = self.cfg.clone();
                self.error.clear();
            }
            Err(e) => self.error = format!("Cannot save: {e}"),
        }
        self.mtime = mtime();
    }

    /// Picks up edits made to the file in a text editor.
    fn reload_if_changed(&mut self) {
        let m = mtime();
        if m == self.mtime {
            return;
        }
        self.mtime = m;
        match Config::load() {
            Ok(c) => {
                self.cfg = c.clone();
                self.saved = c;
                self.sync_buffers();
                self.error.clear();
            }
            Err(e) => self.error = e,
        }
    }
}

fn split_list(s: &str) -> Vec<String> {
    s.split([',', '\n']).map(str::trim).filter(|w| !w.is_empty()).map(String::from).collect()
}

/// One labelled setting with an optional hint under the label.
fn row(ui: &mut egui::Ui, label: &str, hint: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(220.0);
            ui.label(RichText::new(label).strong());
            if !hint.is_empty() {
                ui.label(RichText::new(hint).small().weak());
            }
        });
        add(ui);
    });
    ui.add_space(6.0);
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(4.0);
    ui.heading(title);
    ui.separator();
}

fn choice(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[(&str, &str)]) {
    let shown = options.iter().find(|(v, _)| v == value).map(|(_, l)| l.to_string()).unwrap_or_else(|| value.clone());
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(260.0).show_ui(ui, |ui| {
        for (v, l) in options {
            ui.selectable_value(value, v.to_string(), *l);
        }
    });
}

fn toggle(ui: &mut egui::Ui, label: &str, hint: &str, v: &mut bool) {
    row(ui, label, hint, |ui| {
        ui.checkbox(v, "");
    });
}

/// "ctrl+shift+space" from an egui key event.
fn combo_name(key: egui::Key, m: egui::Modifiers) -> String {
    let mut parts = Vec::new();
    if m.ctrl {
        parts.push("ctrl".to_string());
    }
    if m.alt {
        parts.push("alt".to_string());
    }
    if m.shift {
        parts.push("shift".to_string());
    }
    if m.mac_cmd {
        parts.push("win".to_string());
    }
    parts.push(key.name().to_lowercase().replace(' ', ""));
    parts.join("+")
}

impl App {
    fn hotkey(&mut self, ui: &mut egui::Ui, field: &'static str, label: &str, hint: &str) {
        let capturing = self.capturing == Some(field);
        let value = match field {
            "transcribe" => &mut self.cfg.hotkeys.transcribe,
            "post" => &mut self.cfg.hotkeys.transcribe_post_process,
            _ => &mut self.cfg.hotkeys.cancel,
        };
        let mut start = false;
        row(ui, label, hint, |ui| {
            let text = if capturing { "Press the keys…".to_string() } else { value.clone() };
            if ui.add_sized([260.0, 22.0], egui::Button::new(text).selected(capturing)).clicked() {
                start = true;
            }
        });
        if start {
            self.capturing = if capturing { None } else { Some(field) };
        }
        if capturing {
            let pressed = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some((key, m)) = pressed {
                let name = combo_name(key, m);
                match hotkey::normalize(&name) {
                    Ok(n) => {
                        *value = n;
                        self.error.clear();
                    }
                    Err(e) => self.error = e,
                }
                self.capturing = None;
            }
        }
    }

    fn page_general(&mut self, ui: &mut egui::Ui) {
        section(ui, "Shortcuts");
        self.hotkey(ui, "transcribe", "Transcribe", "Starts and stops a recording.");
        self.hotkey(ui, "post", "Transcribe + post-process", "Active when post-processing is on.");
        self.hotkey(ui, "cancel", "Cancel", "Only taken from other apps while recording.");
        let h = &mut self.cfg.hotkeys;
        row(ui, "Activation", "How the shortcut records.", |ui| {
            choice(ui, "mode", &mut h.mode, &[
                ("hold_or_toggle", "Hold or toggle"),
                ("hold", "Push to talk (hold)"),
                ("toggle", "Toggle (tap to start and stop)"),
            ]);
        });
        if h.mode == "hold_or_toggle" {
            row(ui, "Hold threshold", "Longer presses count as holding.", |ui| {
                ui.add(egui::DragValue::new(&mut h.hold_threshold_ms).range(100..=2000).suffix(" ms"));
            });
        }
        section(ui, "Language");
        let t = &mut self.cfg.transcription;
        row(ui, "Spoken language", "Auto-detect works for most models.", |ui| {
            choice(ui, "lang", &mut t.language, LANGUAGES);
        });
        toggle(ui, "Translate to English", "Outputs English whatever you speak, on models that can.", &mut t.translate_to_english);
        section(ui, "App");
        row(ui, "Start with the system", "", |ui| {
            if ui.checkbox(&mut self.autostart, "").changed() {
                util::set_autostart(self.autostart);
            }
        });
        toggle(ui, "Show tray icon", "When hidden, run hasty again to open these settings.", &mut self.cfg.app.show_tray_icon);
    }

    fn page_audio(&mut self, ui: &mut egui::Ui) {
        section(ui, "Microphone");
        let a = &mut self.cfg.audio;
        let mics = &self.mics;
        row(ui, "Microphone", "", |ui| {
            let shown = if a.microphone.is_empty() { "System default".to_string() } else { a.microphone.clone() };
            egui::ComboBox::from_id_salt("mic").selected_text(shown).width(260.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut a.microphone, String::new(), "System default");
                for m in mics {
                    ui.selectable_value(&mut a.microphone, m.clone(), m);
                }
            });
        });
        toggle(ui, "Always-on microphone", "Keeps the mic open between recordings: faster start, mic indicator always on.", &mut a.always_on);
        toggle(ui, "Mute speakers while recording", "", &mut a.mute_while_recording);
        row(ui, "Extra recording time", "Keeps recording after you stop, so the last word is not cut.", |ui| {
            ui.add(egui::DragValue::new(&mut a.extra_buffer_ms).range(0..=2000).suffix(" ms"));
        });
        section(ui, "Feedback");
        let f = &mut self.cfg.feedback;
        toggle(ui, "Sounds", "Plays a cue when recording starts and stops.", &mut f.sounds);
        if f.sounds {
            row(ui, "Sound theme", "", |ui| {
                choice(ui, "theme", &mut f.sound_theme, &[("marimba", "Marimba"), ("pop", "Pop"), ("custom", "Custom")]);
                if ui.button("▶").on_hover_text("Play").clicked() {
                    sound::preview(f);
                }
            });
            if f.sound_theme == "custom" {
                row(ui, "Start sound", ".wav file", |ui| {
                    ui.add_sized([260.0, 20.0], egui::TextEdit::singleline(&mut f.custom_start));
                });
                row(ui, "Stop sound", ".wav file", |ui| {
                    ui.add_sized([260.0, 20.0], egui::TextEdit::singleline(&mut f.custom_stop));
                });
            }
            row(ui, "Volume", "", |ui| {
                ui.add(egui::Slider::new(&mut f.volume, 0.0..=1.0).show_value(false));
            });
        }
        row(ui, "Recording overlay", "The pill that shows the mic level.", |ui| {
            choice(ui, "overlay", &mut f.overlay_position, &[("top", "Top"), ("bottom", "Bottom"), ("none", "Hidden")]);
        });
    }

    fn page_model(&mut self, ui: &mut egui::Ui) {
        section(ui, "Speech model");
        let e = &mut self.cfg.engine;
        let models = &self.models;
        row(ui, "Model", "Models Handy downloaded, plus .gguf files in the models folder.", |ui| {
            ui.vertical(|ui| {
                egui::ComboBox::from_id_salt("model").selected_text(short_model(&e.model)).width(360.0).show_ui(ui, |ui| {
                    for m in models {
                        ui.selectable_value(&mut e.model, m.clone(), short_model(m));
                    }
                });
                ui.add_sized([360.0, 20.0], egui::TextEdit::singleline(&mut e.model).hint_text("owner/repo/file.gguf or a path"));
            });
        });
        let found = Path::new(&self.cfg.model_path()).exists();
        let e = &mut self.cfg.engine;
        ui.horizontal(|ui| {
            ui.add_space(228.0);
            if found {
                ui.label(RichText::new("✔ found on disk").color(Color32::from_rgb(80, 170, 90)));
            } else {
                ui.label(RichText::new("✖ not found").color(Color32::from_rgb(220, 90, 80)));
            }
            if ui.button("Open models folder").clicked() {
                let _ = std::fs::create_dir_all(config::models_dir());
                util::open_path(&config::models_dir());
            }
            if ui.button("Rescan").clicked() {
                self.models = config::available_models();
            }
        });
        ui.add_space(6.0);
        row(ui, "Unload model", "Frees its memory after this long idle.", |ui| {
            choice(ui, "unload", &mut e.unload_after, &[
                ("never", "Never"),
                ("immediately", "Right after each transcription"),
                ("2m", "After 2 minutes"),
                ("5m", "After 5 minutes"),
                ("10m", "After 10 minutes"),
                ("15m", "After 15 minutes"),
                ("1h", "After 1 hour"),
            ]);
        });
        section(ui, "Acceleration");
        row(ui, "Accelerator", "", |ui| {
            choice(ui, "accel", &mut e.accelerator, &[("auto", "Auto"), ("gpu", "GPU (Vulkan)"), ("cpu", "CPU")]);
        });
        if e.accelerator != "cpu" {
            let devices = self.devices.get_or_insert_with(crate::engine::devices);
            row(ui, "GPU", "", |ui| {
                let shown = devices
                    .iter()
                    .find(|(n, d)| !e.gpu_device.is_empty() && (n.contains(&e.gpu_device) || d.contains(&e.gpu_device)))
                    .map(|(_, d)| d.clone())
                    .unwrap_or_else(|| if e.gpu_device.is_empty() { "Automatic".into() } else { e.gpu_device.clone() });
                egui::ComboBox::from_id_salt("gpu").selected_text(shown).width(260.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut e.gpu_device, String::new(), "Automatic");
                    for (n, d) in devices.iter() {
                        if n.to_lowercase().starts_with("cpu") {
                            continue;
                        }
                        ui.selectable_value(&mut e.gpu_device, d.clone(), d);
                    }
                });
            });
        }
    }

    fn page_transcription(&mut self, ui: &mut egui::Ui) {
        let t = &mut self.cfg.transcription;
        section(ui, "Cleanup");
        toggle(ui, "Voice activity detection", "Silero trims silence; takes with no speech skip the model.", &mut t.vad);
        if t.vad {
            row(ui, "VAD threshold", "Higher ignores more background noise.", |ui| {
                ui.add(egui::Slider::new(&mut t.vad_threshold, 0.05..=0.95).fixed_decimals(2));
            });
        }
        toggle(ui, "Long-form chunking", "Splits long recordings at silences for models without long-form support.", &mut t.chunk_long_audio);
        toggle(ui, "Remove filler words", "uh, uhm, hmm… and stutters like \"I I I\".", &mut t.remove_filler_words);
        if t.remove_filler_words {
            row(ui, "Extra filler words", "Comma-separated.", |ui| {
                if ui.add_sized([360.0, 20.0], egui::TextEdit::singleline(&mut self.fillers)).changed() {
                    t.custom_filler_words = split_list(&self.fillers);
                }
            });
        }
        toggle(ui, "Append trailing space", "Adds a space after each transcript.", &mut t.append_trailing_space);
        section(ui, "Custom words");
        row(ui, "Words", "Names and jargon, comma-separated. Near misses get corrected.", |ui| {
            if ui.add_sized([360.0, 60.0], egui::TextEdit::multiline(&mut self.words)).changed() {
                t.custom_words = split_list(&self.words);
            }
        });
        row(ui, "Correction threshold", "0 = exact matches only; higher corrects looser matches.", |ui| {
            ui.add(egui::Slider::new(&mut t.word_correction_threshold, 0.0..=0.5).fixed_decimals(2));
        });
    }

    fn page_output(&mut self, ui: &mut egui::Ui) {
        let o = &mut self.cfg.output;
        section(ui, "Pasting");
        row(ui, "Paste method", "", |ui| {
            choice(ui, "paste", &mut o.paste_method, &[
                ("ctrl_v", "Clipboard + Ctrl+V"),
                ("ctrl_shift_v", "Clipboard + Ctrl+Shift+V (terminals)"),
                ("shift_insert", "Clipboard + Shift+Insert"),
                ("direct", "Type the text"),
                ("external_script", "External script"),
                ("none", "Don't paste"),
            ]);
        });
        if o.paste_method == "external_script" {
            row(ui, "Script", "Gets the text as its first argument.", |ui| {
                ui.add_sized([360.0, 20.0], egui::TextEdit::singleline(&mut o.script));
            });
        }
        row(ui, "Clipboard", "", |ui| {
            choice(ui, "clip", &mut o.clipboard, &[("dont_modify", "Don't modify (restore it)"), ("copy", "Copy the transcript to it")]);
        });
        row(ui, "Delay before paste", "", |ui| {
            ui.add(egui::DragValue::new(&mut o.paste_delay_ms).range(0..=2000).suffix(" ms"));
        });
        row(ui, "Delay before restoring the clipboard", "Raise it if apps paste your old clipboard.", |ui| {
            ui.add(egui::DragValue::new(&mut o.paste_delay_after_ms).range(0..=5000).suffix(" ms"));
        });
        toggle(ui, "Auto-submit", "Presses a key after pasting.", &mut o.auto_submit);
        if o.auto_submit {
            row(ui, "Submit key", "", |ui| {
                choice(ui, "submit", &mut o.auto_submit_key, &[("enter", "Enter"), ("ctrl_enter", "Ctrl+Enter"), ("shift_enter", "Shift+Enter")]);
            });
        }
    }

    fn page_post(&mut self, ui: &mut egui::Ui) {
        section(ui, "Post-processing");
        let pp = &mut self.cfg.post_process;
        toggle(ui, "Enabled", "Turns on the transcribe + post-process shortcut.", &mut pp.enabled);
        let names: Vec<String> = pp.providers.iter().map(|p| p.name.clone()).collect();
        row(ui, "Provider", "Used by the shortcut.", |ui| {
            egui::ComboBox::from_id_salt("provider").selected_text(pp.provider.clone()).width(260.0).show_ui(ui, |ui| {
                for n in &names {
                    ui.selectable_value(&mut pp.provider, n.clone(), n);
                }
            });
        });
        row(ui, "Timeout", "", |ui| {
            ui.add(egui::DragValue::new(&mut pp.timeout_secs).range(1..=600).suffix(" s"));
        });

        section(ui, "Providers");
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("edit_provider")
                .selected_text(names.get(self.edit_provider).cloned().unwrap_or_default())
                .width(260.0)
                .show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        if ui.selectable_label(self.edit_provider == i, n).clicked() {
                            self.edit_provider = i;
                            self.command = pp.providers[i].command.join("\n");
                        }
                    }
                });
            if ui.button("Add").clicked() {
                pp.providers.push(Provider { name: format!("provider {}", pp.providers.len() + 1), kind: "command".into(), ..Default::default() });
                self.edit_provider = pp.providers.len() - 1;
                self.command.clear();
            }
            if ui.add_enabled(pp.providers.len() > 1, egui::Button::new("Remove")).clicked() {
                pp.providers.remove(self.edit_provider);
                self.edit_provider = 0;
                self.command = pp.providers[0].command.join("\n");
            }
        });
        ui.add_space(6.0);
        if let Some(p) = pp.providers.get_mut(self.edit_provider) {
            let was = p.name.clone();
            row(ui, "Name", "", |ui| {
                ui.add_sized([260.0, 20.0], egui::TextEdit::singleline(&mut p.name));
            });
            if p.name != was && pp.provider == was {
                pp.provider = p.name.clone();
            }
            row(ui, "Kind", "", |ui| {
                choice(ui, "kind", &mut p.kind, &[
                    ("command", "Command / script (stdin → stdout)"),
                    ("openai", "OpenAI-compatible API"),
                    ("anthropic", "Anthropic API"),
                ]);
            });
            if p.kind == "command" {
                row(ui, "Command", "One argument per line. The prompt goes to stdin; runs without a console window.", |ui| {
                    if ui.add_sized([360.0, 80.0], egui::TextEdit::multiline(&mut self.command).code_editor()).changed() {
                        p.command = self.command.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
                    }
                });
            } else {
                row(ui, "Base URL", "", |ui| {
                    ui.add_sized([360.0, 20.0], egui::TextEdit::singleline(&mut p.base_url));
                });
                row(ui, "Model", "", |ui| {
                    ui.add_sized([360.0, 20.0], egui::TextEdit::singleline(&mut p.model));
                });
                row(ui, "API key", "Or %ENV_VAR% to read it from the environment.", |ui| {
                    ui.add_sized([360.0, 20.0], egui::TextEdit::singleline(&mut p.api_key).password(true));
                });
            }
        }

        section(ui, "Prompts");
        let prompt_names: Vec<String> = pp.prompts.iter().map(|p| p.name.clone()).collect();
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("edit_prompt")
                .selected_text(prompt_names.get(self.edit_prompt).cloned().unwrap_or_default())
                .width(260.0)
                .show_ui(ui, |ui| {
                    for (i, n) in prompt_names.iter().enumerate() {
                        ui.selectable_value(&mut self.edit_prompt, i, n);
                    }
                });
            if ui.button("Add").clicked() {
                pp.prompts.push(Prompt { name: format!("Prompt {}", pp.prompts.len() + 1), text: "${output}".into() });
                self.edit_prompt = pp.prompts.len() - 1;
            }
            if ui.add_enabled(pp.prompts.len() > 1, egui::Button::new("Remove")).clicked() {
                pp.prompts.remove(self.edit_prompt);
                self.edit_prompt = 0;
            }
        });
        ui.add_space(6.0);
        if let Some(p) = pp.prompts.get_mut(self.edit_prompt) {
            let was = p.name.clone();
            let mut active = pp.selected_prompt == p.name;
            row(ui, "Name", "", |ui| {
                ui.add_sized([260.0, 20.0], egui::TextEdit::singleline(&mut p.name));
                ui.checkbox(&mut active, "Use this prompt");
            });
            if active || pp.selected_prompt == was {
                pp.selected_prompt = p.name.clone();
            }
            ui.label(RichText::new("${output} becomes the transcript.").small().weak());
            ui.add(egui::TextEdit::multiline(&mut p.text).desired_rows(10).desired_width(f32::INFINITY));
        }

        section(ui, "Test");
        ui.horizontal(|ui| {
            ui.add_sized([420.0, 20.0], egui::TextEdit::singleline(&mut self.test_input));
            let running = self.test_rx.is_some();
            if ui.add_enabled(!running, egui::Button::new(if running { "Running…" } else { "Run" })).clicked() {
                let (tx, rx) = mpsc::channel();
                let cfg = self.cfg.clone();
                let input = self.test_input.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(postprocess::run(&cfg, &input));
                });
                self.test_rx = Some(rx);
            }
        });
        if let Some(rx) = &self.test_rx {
            if let Ok(out) = rx.try_recv() {
                self.test_output = out;
                self.test_rx = None;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        if !self.test_output.is_empty() {
            ui.label(&self.test_output);
        }
    }

    fn page_history(&mut self, ui: &mut egui::Ui) {
        section(ui, "History");
        let h = &mut self.cfg.history;
        row(ui, "Entries to keep", "", |ui| {
            ui.add(egui::DragValue::new(&mut h.limit).range(0..=1000));
        });
        row(ui, "Keep recordings", "Saves each take as a .wav next to its transcript.", |ui| {
            choice(ui, "keep", &mut h.keep_recordings, &[
                ("never", "Never"),
                ("preserve_limit", "As long as the entry"),
                ("3d", "3 days"),
                ("2w", "2 weeks"),
                ("3m", "3 months"),
            ]);
        });
        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                self.history = history::entries();
            }
            if ui.button("Open recordings folder").clicked() {
                let _ = std::fs::create_dir_all(history::recordings_dir());
                util::open_path(&history::recordings_dir());
            }
            if ui.button("Clear all").clicked() {
                history::clear();
                self.history.clear();
            }
        });
        ui.separator();
        let mut delete = None;
        for (time, text) in &self.history {
            ui.horizontal(|ui| {
                ui.label(RichText::new(time).small().weak());
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(text.clone());
                }
                if let Some(wav) = history::recording(time) {
                    if ui.small_button("▶").on_hover_text("Play the recording").clicked() {
                        sound::play_file(&wav);
                    }
                }
                if ui.small_button("Delete").clicked() {
                    delete = Some(time.clone());
                }
            });
            ui.label(text);
            ui.add_space(6.0);
        }
        if let Some(t) = delete {
            history::delete(&t);
            self.history = history::entries();
        }
        if self.history.is_empty() {
            ui.label(RichText::new("Nothing yet.").weak());
        }
    }

    fn page_advanced(&mut self, ui: &mut egui::Ui) {
        section(ui, "Logging");
        row(ui, "Log level", "", |ui| {
            choice(ui, "log", &mut self.cfg.app.log_level, &[("error", "Errors only"), ("info", "Info"), ("debug", "Debug")]);
        });
        section(ui, "Files");
        ui.horizontal(|ui| {
            if ui.button("Open config file").clicked() {
                util::open_path(&Config::path());
            }
            if ui.button("Open log").clicked() {
                util::open_path(&util::log_path());
            }
            if ui.button("Open data folder").clicked() {
                util::open_path(&Config::dir());
            }
        });
        ui.label(RichText::new(Config::path().display().to_string()).small().weak());
        section(ui, "Reset");
        if ui.button("Reset all settings to defaults").clicked() {
            self.cfg = Config::default();
            self.sync_buffers();
        }
        section(ui, "About");
        ui.label(format!("hasty {}", env!("CARGO_PKG_VERSION")));
        ui.label(RichText::new("Local push-to-talk dictation. A small-footprint Handy clone.").weak());
    }
}

fn short_model(m: &str) -> String {
    m.rsplit(['/', '\\']).next().unwrap_or(m).trim_end_matches(".gguf").to_string()
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.reload_if_changed();
        egui::Panel::left("nav").exact_size(150.0).resizable(false).show(ui, |ui| {
            ui.add_space(8.0);
            ui.label(RichText::new("hasty").heading().strong());
            ui.add_space(8.0);
            for (p, name) in PAGES {
                if ui.add_sized([134.0, 26.0], egui::Button::selectable(self.page == p, name)).clicked() {
                    self.page = p;
                    self.capturing = None;
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.add_space(8.0);
                if ui.button("Edit as text…").clicked() {
                    util::open_path(&Config::path());
                }
            });
        });
        egui::CentralPanel::default().show(ui, |ui| {
            if !self.error.is_empty() {
                ui.colored_label(Color32::from_rgb(220, 90, 80), &self.error);
                ui.separator();
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                match self.page {
                    Page::General => self.page_general(ui),
                    Page::Audio => self.page_audio(ui),
                    Page::Model => self.page_model(ui),
                    Page::Transcription => self.page_transcription(ui),
                    Page::Output => self.page_output(ui),
                    Page::PostProcess => self.page_post(ui),
                    Page::History => self.page_history(ui),
                    Page::Advanced => self.page_advanced(ui),
                }
            });
        });
        self.save();
        // Notice edits made in a text editor.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

pub fn run() {
    if !util::single_instance_named("hasty-settings") {
        return;
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([820.0, 620.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native(TITLE, options, Box::new(|_| Ok(Box::new(App::new())))) {
        crate::log!("settings panel failed: {e}");
    }
}
