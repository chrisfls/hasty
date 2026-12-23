//! Advanced: Handy's App, Output, Transcription, History and Experimental groups.

use eframe::egui::{self, RichText};

use super::ui::{self, tr, trf, CTRL_W};
use super::App;
use crate::catalog;

impl App {
    pub(super) fn page_advanced(&mut self, ui: &mut egui::Ui) {
        self.app_group(ui);
        self.output_group(ui);
        self.transcription_group(ui);
        self.history_group(ui);
        if self.cfg.app.experimental {
            self.experimental_group(ui);
        }
    }

    fn app_group(&mut self, ui: &mut egui::Ui) {
        let tray = self.cfg.app.show_tray_icon;
        ui::card(ui, "App", |ui| {
            ui::toggle(ui, "Start Hidden", "Launch without opening the window.", &mut self.cfg.app.start_hidden);
            if self.cfg.app.start_hidden && !tray {
                ui::note(ui, "Needs the tray icon. Without it, closing the window quits hasty.");
                ui.add_space(6.0);
            }
            if ui::toggle(ui, "Launch on Startup", "Automatically start hasty when you log in to your computer.", &mut self.autostart) {
                crate::util::set_autostart(self.autostart);
            }
            ui::toggle(
                ui,
                "Show Tray Icon",
                "Display the hasty icon in the system tray. When it's off, closing the window quits hasty.",
                &mut self.cfg.app.show_tray_icon,
            );
            let f = &mut self.cfg.feedback;
            ui::row(
                ui,
                "Overlay",
                "Choose the recording overlay: None hides it, Minimal shows a compact pill, Live shows your words while you speak, with the models marked Live preview.",
                |ui| {
                    ui::segmented(ui, &mut f.overlay_style, &[("none", "None", ""), ("minimal", "Minimal", ""), ("live", "Live", "")]);
                },
            );
            if f.overlay_style != "none" {
                // "none" is an older spelling of a hidden overlay; the style covers it now.
                if f.overlay_position == "none" {
                    f.overlay_position = "bottom".into();
                }
                ui::row(ui, "Overlay Position", "Where the overlay appears on screen during recording and transcription.", |ui| {
                    ui::segmented(ui, &mut f.overlay_position, &[("bottom", "Bottom", ""), ("top", "Top", "")]);
                });
            }
            ui::toggle(ui, "Experimental Features", "Enable experimental features that are still in development.", &mut self.cfg.app.experimental);
        });
    }

    fn output_group(&mut self, ui: &mut egui::Ui) {
        let o = &mut self.cfg.output;
        let clip = trf("Clipboard ({{modifier}}+V)", &[("modifier", if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" })]); // no-tr
        let system_enter = if cfg!(target_os = "macos") { "Cmd+Enter" } else { "Super+Enter" };
        ui::card(ui, "Output", |ui| {
            ui::row(
                ui,
                "Paste Method",
                "Choose how text is inserted. Direct: simulates typing via system input. None: skips paste, only updates history/clipboard.",
                |ui| {
                    let mut ways = vec![
                        ("ctrl_v", clip.as_str()),
                        ("ctrl_shift_v", "Clipboard (Ctrl+Shift+V)"),
                        ("shift_insert", "Clipboard (Shift+Insert)"),
                        ("direct", "Direct"),
                        ("none", "None"),
                        ("external_script", "External Script"),
                    ];
                    // Macs have no such shortcuts. One set by hand still shows.
                    if cfg!(target_os = "macos") {
                        ways.retain(|w| !matches!(w.0, "ctrl_shift_v" | "shift_insert") || w.0 == o.paste_method);
                    }
                    ui::choice(ui, "paste", &mut o.paste_method, &ways);
                },
            );
            #[cfg(target_os = "linux")]
            if o.paste_method == "direct" {
                let mut options = vec![("auto", "Auto (Recommended)")];
                options.extend(crate::output::typing_tools().into_iter().map(|t| (t, t)));
                ui::row(
                    ui,
                    "Typing Tool",
                    "Choose which Linux typing tool to use for Direct paste method. Auto will automatically detect and use the best available tool for your system.",
                    |ui| {
                        ui::choice(ui, "typing_tool", &mut o.typing_tool, &options);
                    },
                );
            }
            if o.paste_method == "external_script" {
                ui::row(ui, "", "", |ui| {
                    let hint = if cfg!(windows) { "C:\\path\\to\\your\\script.ps1" } else { "/path/to/your/script.sh" }; // no-tr
                    let r = ui::text_field(ui, &mut o.script, hint);
                    ui::label(r, Some(tr("External Script")));
                });
            }
            ui::row(
                ui,
                "Clipboard Handling",
                "Don't Modify Clipboard preserves your current clipboard contents after transcription. Copy to Clipboard leaves the transcription result in your clipboard after pasting.",
                |ui| {
                    ui::choice(ui, "clipboard", &mut o.clipboard, &[("dont_modify", "Don't Modify Clipboard"), ("copy", "Copy to Clipboard")]);
                },
            );
            let mut submit = if o.auto_submit { o.auto_submit_key.clone() } else { "off".into() };
            ui::row(
                ui,
                "Auto Submit",
                "Automatically send the selected key combination after text insertion. Cmd+Enter applies on macOS, while Windows/Linux use Super+Enter.",
                |ui| {
                    let changed = ui::choice(
                        ui,
                        "submit",
                        &mut submit,
                        &[
                            ("off", "Off"),
                            ("enter", "Enter"),
                            ("ctrl_enter", "Ctrl+Enter"),
                            ("super_enter", system_enter),
                            ("shift_enter", "Shift+Enter"), // no-tr
                        ],
                    );
                    if changed {
                        o.auto_submit = submit != "off";
                        if o.auto_submit {
                            o.auto_submit_key = submit.clone();
                        }
                    }
                },
            );
        });
    }

    fn transcription_group(&mut self, ui: &mut egui::Ui) {
        if self.devices.is_none() && self.cfg.engine.accelerator != "cpu" {
            self.devices = Some(crate::engine::devices());
        }
        let devices = self.devices.clone().unwrap_or_default();
        let detector = catalog::detector();
        let mut detector_toggled = None;
        ui::card(ui, "Transcription", |ui| {
            let e = &mut self.cfg.engine;
            ui::row(
                ui,
                "Hardware Acceleration",
                "Choose the hardware used for transcription. Auto uses the GPU when available and falls back to the CPU.",
                |ui| {
                    ui::segmented(ui, &mut e.accelerator, &[("auto", "Auto", ""), ("gpu", "GPU", ""), ("cpu", "CPU", "")]); // no-tr
                },
            );
            if e.accelerator != "cpu" && devices.len() > 1 {
                ui::row(ui, "GPU", "", |ui| { // no-tr
                    let shown = if e.gpu_device.is_empty() {
                        tr("Auto")
                    } else {
                        devices.iter().find(|(n, _)| *n == e.gpu_device).map(|(_, d)| d.clone()).unwrap_or_else(|| e.gpu_device.clone())
                    };
                    let r = ui::combo("gpu").selected_text(&shown).width(CTRL_W).show_ui(ui, |ui| {
                        ui.selectable_value(&mut e.gpu_device, String::new(), tr("Auto"));
                        for (name, desc) in &devices {
                            ui.selectable_value(&mut e.gpu_device, name.clone(), desc);
                        }
                    });
                    ui::named(&r.response, &shown);
                });
            }
            ui::row(ui, "Unload Model", "Automatically free GPU/CPU memory when the model hasn't been used for the specified time", |ui| {
                ui::choice(
                    ui,
                    "unload",
                    &mut e.unload_after,
                    &[
                        ("never", "Never"),
                        ("immediately", "Immediately"),
                        ("2m", "After 2 minutes"),
                        ("5m", "After 5 minutes"),
                        ("10m", "After 10 minutes"),
                        ("15m", "After 15 minutes"),
                        ("1h", "After 1 hour"),
                    ],
                );
            });

            let t = &mut self.cfg.transcription;
            ui::row_wide(
                ui,
                "Custom Words",
                "Help supported models recognize names and specialized terms. Fuzzy correction is currently limited to words using A–Z and numbers.",
                |ui| {
                    word_chips(ui, &mut t.custom_words, &mut self.word_input, "words");
                },
            );
            ui::toggle(
                ui,
                "Voice Activity Detection",
                "Filter silence from recordings. Streaming-capable models use a longer VAD tail; disabling VAD records raw audio.",
                &mut t.vad,
            );
            ui::toggle(
                ui,
                "Long Audio Chunking",
                "Splits long recordings at pauses before transcribing, which typically improves transcription performance. Transcribed files and long re-transcriptions are always split.",
                &mut t.chunk_long_audio,
            );
            let mut limit = t.language_detection == "always";
            if ui::toggle(
                ui,
                "Limit Auto to My Languages",
                "Auto only picks from your preferred languages, using a small language detector. Turn this on if Auto keeps choosing a language you don't speak",
                &mut limit,
            ) {
                t.language_detection = if limit { "always" } else { "when_needed" }.into();
                detector_toggled = Some(limit);
            }
            if let Some(d) = &detector {
                if !d.installed() {
                    let downloading = self.downloads.contains_key(&d.id);
                    if downloading {
                        ui::note(ui, "Downloading the language detector. Turn this off to cancel");
                    } else if !limit {
                        ui::note(ui, "Turning this on downloads a small language detector");
                    }
                    if downloading || limit {
                        ui.add_space(6.0);
                    }
                }
            }
            ui::toggle(ui, "Remove Filler Words", "Removes common hesitation words from transcriptions. Turn off to keep them.", &mut t.remove_filler_words);
            ui::toggle(ui, "Append Trailing Space", "Add a space after pasted transcription", &mut t.append_trailing_space);
        });
        // Handy fetches the detector when the limit is turned on, and stops
        // fetching it when turned off.
        if let (Some(on), Some(d)) = (detector_toggled, &detector) {
            if on && !d.installed() && !self.downloads.contains_key(&d.id) {
                self.downloads.insert(d.id.clone(), catalog::Download::start(d));
            } else if !on {
                if let Some(dl) = self.downloads.remove(&d.id) {
                    dl.cancel();
                }
            }
        }
    }

    fn history_group(&mut self, ui: &mut egui::Ui) {
        let h = &mut self.cfg.history;
        let keep = trf("Keep latest {{count}}", &[("count", &h.limit.to_string())]);
        let mut periods = vec![("forever", "Never"), ("preserve_limit", keep.as_str()), ("3d", "After 3 days"), ("2w", "After 2 weeks"), ("3m", "After 3 months")];
        // Handy has no such choice, so it shows only when config.toml makes it.
        if h.keep_recordings == "never" {
            periods.push(("never", "Don't save recordings"));
        }
        ui::card(ui, "History", |ui| {
            ui::row(ui, "History Limit", "Maximum number of history entries to keep", |ui| {
                ui::number(ui, &mut h.limit, 0..=100_000, &tr("entries"));
            });
            ui::row(ui, "Auto-Delete Recordings", "Automatically delete old recordings to save space", |ui| {
                ui::choice(ui, "keep", &mut h.keep_recordings, &periods);
            });
        });
    }

    fn experimental_group(&mut self, ui: &mut egui::Ui) {
        ui::card(ui, "Experimental", |ui| {
            ui::toggle(ui, "Post Processing", "Enable AI-powered text refinement after transcription", &mut self.cfg.post_process.enabled);
            // The other systems have one way to take shortcuts.
            let h = &mut self.cfg.hotkeys;
            let kinds: &[(&str, &str)] = if cfg!(windows) {
                &[("hook", "Low-level hook"), ("register_hotkey", "RegisterHotKey"), ("none", "None")] // no-tr
            } else {
                &[("hook", "System"), ("none", "None")]
            };
            let mut kind = h.implementation.clone();
            if !kinds.iter().any(|(k, _)| *k == kind) {
                kind = kinds[0].0.into();
            }
            ui::row(ui, "Keyboard Implementation", "Choose the keyboard shortcut backend.", |ui| {
                if ui::choice(ui, "kbd", &mut kind, kinds) {
                    h.implementation = kind;
                }
            });
            ui::toggle(
                ui,
                "Keep Mic Open Between Transcriptions",
                "Keeps the microphone stream open for 30 seconds after recording stops, reducing latency for back-to-back transcriptions. May degrade Bluetooth audio quality while active.",
                &mut self.cfg.audio.keep_open,
            );
            #[cfg(target_os = "macos")]
            ui::toggle(
                ui,
                "AirPods Mode",
                "Automatically switches AirPods to the Mac for transcription when an iPhone is playing audio. Without this, recordings can come back silent.",
                &mut self.cfg.audio.airpods_mode,
            );
            ui::row(
                ui,
                "Voice Activity Backend",
                "Choose the detector used to filter silence. Earshot is experimental; switch back to Silero if speech is clipped or noise is retained.",
                |ui| {
                    ui::segmented(ui, &mut self.cfg.transcription.vad_backend, &[("silero", "Silero", ""), ("earshot", "Earshot", "")]);
                },
            );
        });
    }
}

/// Removable chips plus an input with "Add"; refuses duplicates as Handy does.
pub(super) fn word_chips(ui: &mut egui::Ui, words: &mut Vec<String>, input: &mut String, id: &str) {
    let mut remove = None;
    if !words.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (i, w) in words.iter().enumerate() {
                if ui::removable_chip(ui, w, trf("Remove {{word}}", &[("word", w)])) {
                    remove = Some(i);
                }
            }
        });
        ui.add_space(4.0);
    }
    if let Some(i) = remove {
        words.remove(i);
    }
    // As Handy: no quotes or brackets, and nothing that is no word.
    let word: String = input.replace(['<', '>', '"', '\''], "").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(50).collect();
    let duplicate = !word.is_empty() && words.iter().any(|w| w.eq_ignore_ascii_case(&word));
    ui.horizontal(|ui| {
        let resp = ui.add_sized(
            [CTRL_W, 30.0],
            egui::TextEdit::singleline(input).hint_text(tr("Add a word")).margin(egui::vec2(8.0, 6.0)).id_salt(id),
        );
        let resp = ui::label(resp, None);
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let add = ui.add_enabled(!word.is_empty() && !duplicate, egui::Button::new(tr("Add"))).clicked();
        if (add || enter) && !word.is_empty() && !duplicate {
            words.push(word.clone());
            input.clear();
            if enter {
                resp.request_focus();
            }
        }
    });
    if duplicate {
        ui.label(RichText::new(trf("\"{{word}}\" already exists", &[("word", &word)])).small().color(ui::ink(ui, ui::DANGER)));
    }
}
