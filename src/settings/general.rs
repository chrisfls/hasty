//! General: shortcuts, your languages, the model's language and sound.

use eframe::egui::{self, RichText};

use super::ui::{self, tr, trf, ACCENT, CTRL_W, DANGER};
use super::App;
use crate::catalog;
use crate::langdetect::Status;

/// "Abc (Native)" for the language pickers: the English name, translated.
pub fn lang_label(code: &str) -> String {
    if code == "auto" {
        return tr("Auto");
    }
    tr(&catalog::language_name(code))
}

/// Whether `code` matches the search box text.
fn matches(code: &str, q: &str) -> bool {
    let q = q.trim().to_lowercase();
    q.is_empty() || code.to_lowercase().starts_with(&q) || lang_label(code).to_lowercase().contains(&q) || catalog::language_name(code).to_lowercase().contains(&q)
}

impl App {
    pub(super) fn page_general(&mut self, ui: &mut egui::Ui) {
        self.shortcuts_card(ui);
        self.languages_card(ui);
        self.model_settings_card(ui);
        self.sound_card(ui);
    }

    fn shortcuts_card(&mut self, ui: &mut egui::Ui) {
        ui::card(ui, "hasty Shortcuts", |ui| {
            self.hotkey(ui, "transcribe", "Transcribe Shortcut", "The keyboard shortcut to record and transcribe your voice.");
            if self.cfg.post_process.enabled {
                self.hotkey(ui, "post", "Post-Processing Hotkey", "Optional: A dedicated hotkey that always applies AI post-processing to your transcription.");
            }
            self.hotkey(ui, "translate", "Translate Shortcut", "Optional: Records like the transcribe shortcut, then pastes what you said in English.");
            if !self.cfg.hotkeys.transcribe_translate.is_empty() {
                ui::row(ui, "Translation Model", "The model the translate shortcut uses. Default is the model you dictate with.", |ui| self.translate_model_combo(ui));
            }
            self.hotkey(ui, "cancel", "Cancel Shortcut", "The keyboard shortcut to cancel the current recording.");
            let h = &mut self.cfg.hotkeys;
            ui::row(ui, "Shortcut Behavior", "Choose how the transcribe shortcut starts and stops recording.", |ui| {
                ui::segmented(ui, &mut h.mode, &[
                    ("hold_or_toggle", "Auto", "Hold to record or tap to toggle"),
                    ("hold", "Hold", "Records while you hold the shortcut"),
                    ("toggle", "Toggle", "Tap the shortcut to start recording, tap again to stop"),
                ]);
            });
            let explain = match h.mode.as_str() {
                "hold" => "Records while you hold the shortcut",
                "toggle" => "Tap the shortcut to start recording, tap again to stop",
                _ => "Hold to record or tap to toggle",
            };
            ui::note(ui, explain);
            if h.implementation == "register_hotkey" && h.mode != "toggle" {
                ui::note(ui, "This keyboard implementation can't see key releases, so the shortcut toggles.");
            }
            ui.add_space(6.0);
        });
    }

    /// The installed models that translate.
    fn translate_model_combo(&mut self, ui: &mut egui::Ui) {
        let value = &mut self.cfg.engine.translate_model;
        let shown = match catalog::selected(value) {
            _ if value.is_empty() => tr("Default"),
            Some(e) => e.name,
            None => ui::short_model(value),
        };
        egui::ComboBox::from_id_salt("translate_model").selected_text(shown).width(CTRL_W).show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), tr("Default"));
            for e in self.catalog.iter().filter(|e| e.caps.translate && e.installed()) {
                if ui.selectable_label(e.is_selected(value), &e.name).clicked() {
                    *value = e.config_value();
                }
            }
        });
    }

    /// The languages you speak, as removable chips plus a searchable "Add".
    fn languages_card(&mut self, ui: &mut egui::Ui) {
        let rec = self.recommendable_languages();
        ui::card(ui, "Languages", |ui| {
            ui::row_wide(ui, "Preferred Languages", "The languages you speak. hasty uses them to recommend models.", |ui| {
                self.language_list(ui, &rec);
            });
        });
    }

    /// Chips for `transcription.spoken_languages`, used here and in the welcome.
    pub(super) fn language_list(&mut self, ui: &mut egui::Ui, rec: &[String]) {
        let spoken = &mut self.cfg.transcription.spoken_languages;
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            for (i, l) in spoken.iter().enumerate() {
                let name = lang_label(l);
                if ui::removable_chip(ui, &name, trf("Remove {{language}}", &[("language", &name)])) {
                    remove = Some(i);
                }
            }
            let q = &mut self.pref_search;
            let label = if spoken.is_empty() { tr("Search languages") } else { tr("Add another") };
            egui::ComboBox::from_id_salt("add_language").selected_text(format!("+ {label}")).width(200.0).height(340.0).show_ui(ui, |ui| {
                let r = ui.add(egui::TextEdit::singleline(q).hint_text(tr("Search languages")).desired_width(f32::INFINITY));
                if !r.has_focus() && q.is_empty() {
                    r.request_focus();
                }
                let mut shown = 0;
                let hits: Vec<&String> = rec.iter().filter(|c| !spoken.contains(c) && matches(c, q)).collect();
                for code in hits {
                    if ui.selectable_label(false, lang_label(code)).clicked() {
                        spoken.push(code.clone());
                        q.clear();
                    }
                    shown += 1;
                }
                if shown == 0 {
                    ui.label(RichText::new(trf("No language matches “{{query}}”", &[("query", q)])).weak());
                }
            });
        });
        if let Some(i) = remove {
            spoken.remove(i);
        }
        let weak: Vec<String> = spoken.iter().filter(|l| !rec.contains(l)).map(|l| lang_label(l)).collect();
        if !weak.is_empty() {
            ui.label(RichText::new(trf("No model recognizes {{languages}} well yet.", &[("languages", &weak.join(", "))])).small().color(DANGER));
        }
    }

    /// The selected model's language and translation, as Handy's
    /// "{{model}} Settings" card.
    fn model_settings_card(&mut self, ui: &mut egui::Ui) {
        let entry = catalog::selected(&self.cfg.engine.model);
        let name = entry.as_ref().map(|e| e.name.clone()).unwrap_or_else(|| ui::short_model(&self.cfg.engine.model));
        let title = trf("{{model}} Settings", &[("model", &name)]);
        let menu = entry.as_ref().map(|e| catalog::language_menu(&self.cfg.transcription, e));
        let translate = entry.as_ref().is_none_or(|e| e.caps.translate);
        let detector = catalog::detector();
        ui::card(ui, title, |ui| {
            ui::row(
                ui,
                "Language",
                "Select the language for speech recognition. Auto will automatically determine the language, while selecting a specific language can improve accuracy for that language.",
                |ui| self.language_combo(ui, menu.as_ref()),
            );
            if let Some(m) = &menu {
                let (title, why) = match &m.status {
                    Status::DetectorMissing { .. } => ("Auto needs a separate download", tr("This model can't tell which language you're speaking. Auto needs a small language detector to figure it out")),
                    Status::OneLanguage(_) => ("Auto is disabled", tr("Only one of your languages works with this model")),
                    Status::Undetectable { languages, .. } => {
                        let names: Vec<String> = languages.iter().map(|l| lang_label(l)).collect();
                        ("Auto is disabled", trf("Not available with {{languages}}", &[("languages", &names.join(", "))]))
                    }
                    Status::NoMatch(_) => ("Auto is disabled", tr("None of your languages work with this model")),
                    _ => ("", String::new()),
                };
                if !title.is_empty() {
                    ui::note(ui, format!("{} — {why}", tr(title)));
                    if matches!(m.status, Status::DetectorMissing { .. }) {
                        if let Some(d) = &detector {
                            self.detector_download(ui, d);
                        }
                    }
                    ui.add_space(6.0);
                }
            }
            if translate {
                ui::toggle(ui, "Translate to English", "Automatically translate speech from other languages to English during transcription.", &mut self.cfg.transcription.translate_to_english);
            }
        });
    }

    /// The download button, progress and stop for the language detector.
    pub(super) fn detector_download(&mut self, ui: &mut egui::Ui, d: &catalog::Entry) {
        ui.horizontal(|ui| {
            if let Some(dl) = self.downloads.get(&d.id) {
                let frac = if dl.total > 0 { dl.received() as f32 / dl.total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac.min(1.0)).desired_width(CTRL_W).text(format!("{:.0}%", frac * 100.0)));
                if ui::icon_button(ui, "×", tr("Stop downloading the language detector")).clicked() { // no-tr
                    if let Some(dl) = self.downloads.remove(&d.id) {
                        dl.cancel();
                    }
                }
            } else if ui::accent_button(ui, trf("Download {{size}}", &[("size", &catalog::human_size(d.size))])).clicked() {
                self.downloads.insert(d.id.clone(), catalog::Download::start(d));
            }
        });
    }

    /// Auto, your languages, then the model's others, with a search box.
    fn language_combo(&mut self, ui: &mut egui::Ui, menu: Option<&catalog::LanguageMenu>) {
        let t = &mut self.cfg.transcription;
        let all: Vec<String>;
        let (active, auto_ok, main, others): (String, bool, &[String], Vec<String>) = match menu {
            Some(m) => (m.active.clone(), m.auto_ok, &m.main, m.others.iter().map(|(c, _)| c.clone()).collect()),
            None => {
                // A model from outside the catalog: offer every language we know.
                all = self.rec_langs.clone().unwrap_or_default();
                (if t.language.is_empty() { "auto".into() } else { t.language.clone() }, true, &[], all.clone())
            }
        };
        let q = &mut self.lang_search;
        egui::ComboBox::from_id_salt("model_language").selected_text(lang_label(&active)).width(CTRL_W).height(360.0).show_ui(ui, |ui| {
            let r = ui.add(egui::TextEdit::singleline(q).hint_text(tr("Search languages...")).desired_width(f32::INFINITY));
            if !r.has_focus() && q.is_empty() {
                r.request_focus();
            }
            let mut pick = |ui: &mut egui::Ui, code: &str, enabled: bool, tip: &str| {
                let r = ui.add_enabled(enabled, egui::Button::selectable(active == code, lang_label(code)));
                let r = if tip.is_empty() { r } else { r.on_disabled_hover_text(tr(tip)) };
                if r.clicked() {
                    t.language = code.to_string();
                }
            };
            let mut shown = 0;
            if matches("auto", q) {
                pick(ui, "auto", auto_ok, "Auto is disabled");
                shown += 1;
            }
            for c in main.iter().filter(|c| matches(c, q)) {
                pick(ui, c, true, "");
                shown += 1;
            }
            let rest: Vec<&String> = others.iter().filter(|c| matches(c, q)).collect();
            if !rest.is_empty() && shown > 0 {
                ui.separator();
            }
            for c in &rest {
                pick(ui, c, true, "");
                shown += 1;
            }
            if shown == 0 {
                ui.label(RichText::new(tr("No languages found")).weak());
            }
        });
    }

    fn sound_card(&mut self, ui: &mut egui::Ui) {
        let mic = self.cfg.audio.microphone.clone();
        let channels = *self.channels.entry(mic.clone()).or_insert_with(|| crate::audio::input_channels(&mic));
        let a = &mut self.cfg.audio;
        let f = &mut self.cfg.feedback;
        let (mics, outs) = (&self.mics, &self.outputs);
        ui::card(ui, "Sound", |ui| {
            ui::row(ui, "Microphone", "Select your preferred microphone device", |ui| device_combo(ui, "mic", &mut a.microphone, mics));
            if channels > 1 {
                ui::row(ui, "Input Channel", "Select which input channel to record from. Use this if your audio interface has multiple inputs.", |ui| {
                    let label = |n: u16| if n == 0 { tr("Average all channels") } else { trf("Channel {{n}}", &[("n", &n.to_string())]) };
                    egui::ComboBox::from_id_salt("channel").selected_text(label(a.channel)).width(CTRL_W).show_ui(ui, |ui| {
                        for n in 0..=channels {
                            ui.selectable_value(&mut a.channel, n, label(n));
                        }
                    });
                });
            }
            ui::toggle(ui, "Audio Feedback", "Play sound when recording starts and stops", &mut f.sounds);
            if f.sounds {
                ui::row(ui, "Output Device", "Select your preferred audio output device for feedback sounds", |ui| {
                    device_combo(ui, "out", &mut a.output_device, outs)
                });
                ui::row(ui, "Volume", "Adjust the volume of audio feedback sounds", |ui| {
                    if ui::icon_button(ui, "▶", tr("Play")).clicked() { // no-tr
                        crate::sound::preview(f, &a.output_device);
                    }
                    let pct = format!("{:.0}%", f.volume * 100.0);
                    ui::slider(ui, &mut f.volume, 0.0..=1.0, pct);
                });
            }
        });
    }
}

/// A device drop-down whose first entry is the system default ("").
pub(super) fn device_combo(ui: &mut egui::Ui, id: &str, value: &mut String, devices: &[String]) {
    let shown = if value.is_empty() { tr("Default") } else { value.clone() };
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(CTRL_W).show_ui(ui, |ui| {
        ui.selectable_value(value, String::new(), tr("Default"));
        for d in devices {
            ui.selectable_value(value, d.clone(), d);
        }
        if !value.is_empty() && !devices.contains(value) {
            ui.selectable_value(value, value.clone(), RichText::new(format!("{value} ({})", tr("not connected"))).color(ACCENT));
        }
    });
}
