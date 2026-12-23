//! General: shortcuts, your languages, the model's language and sound.

use eframe::egui::{self, RichText};

use super::icons;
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

/// The languages of `codes` that match the search box text, the best first.
fn search<'a>(codes: impl IntoIterator<Item = &'a String>, q: &str) -> Vec<&'a String> {
    let mut hits: Vec<_> = codes.into_iter().filter_map(|c| catalog::language_match(c, &lang_label(c), q).map(|r| (r, c))).collect();
    hits.sort_by_key(|h| h.0);
    hits.into_iter().map(|h| h.1).collect()
}

/// The search box of an open menu; true when Enter picks the first hit.
fn search_box(ui: &mut egui::Ui, q: &mut String, hint: &str) -> bool {
    let r = ui::label(ui.add(egui::TextEdit::singleline(q).hint_text(tr(hint)).desired_width(f32::INFINITY)), Some(tr(hint)));
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if enter || (!r.has_focus() && q.is_empty()) {
        r.request_focus();
    }
    enter && !q.trim().is_empty()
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
            if h.implementation == "register_hotkey" && [&h.transcribe, &h.transcribe_post_process, &h.cancel].into_iter().any(|s| crate::hotkey::needs_hook(s)) {
                ui::note(ui, "A shortcut of modifiers alone, one side only or a mouse button needs the Low-level hook, in Settings > Advanced.");
            }
            ui.add_space(4.0);
            self.hotkey(ui, "cancel", "Cancel Shortcut", "The keyboard shortcut to cancel the current recording.");
        });
    }

    /// The languages you speak, and the script for those of Chinese.
    fn languages_card(&mut self, ui: &mut egui::Ui) {
        const LABEL: &str = "Preferred Languages";
        const HELP: &str = "The languages you speak. hasty uses them to recommend models.";
        let rec = self.recommendable_languages();
        ui::card(ui, "Languages", |ui| {
            // On the row, as Handy's, while they fit there.
            let names: usize = self.cfg.transcription.spoken_languages.iter().map(|l| lang_label(l).chars().count() + 6).sum();
            if names <= 44 {
                ui::row(ui, LABEL, HELP, |ui| self.language_chips(ui, &rec, true));
                self.weak_languages(ui, &rec);
            } else {
                ui::row_wide(ui, LABEL, HELP, |ui| self.language_list(ui, &rec));
            }
            // Only for who speaks Chinese, or already chose a script.
            let t = &mut self.cfg.transcription;
            if t.chinese_script != "as_transcribed" || t.spoken_languages.iter().any(|l| crate::chinese::is_chinese(l)) {
                ui::row(
                    ui,
                    "Chinese Script",
                    "Writes Mandarin and Cantonese transcriptions in Simplified characters, or in Traditional characters as written in Taiwan or Hong Kong. Other languages are left unchanged.",
                    |ui| {
                        ui::choice(
                            ui,
                            "zh",
                            &mut t.chinese_script,
                            &[
                                ("as_transcribed", "As Transcribed"),
                                ("simplified", "Simplified"),
                                ("traditional_tw", "Traditional (Taiwan)"),
                                ("traditional_hk", "Traditional (Hong Kong)"),
                            ],
                        );
                    },
                );
            }
        });
    }

    /// The languages on lines of their own, also used in the welcome.
    pub(super) fn language_list(&mut self, ui: &mut egui::Ui, rec: &[String]) {
        ui.horizontal_wrapped(|ui| self.language_chips(ui, rec, false));
        self.weak_languages(ui, rec);
    }

    fn weak_languages(&self, ui: &mut egui::Ui, rec: &[String]) {
        let weak: Vec<String> = self.cfg.transcription.spoken_languages.iter().filter(|l| !rec.contains(l)).map(|l| lang_label(l)).collect();
        if !weak.is_empty() {
            let text = trf("No model recognizes {{languages}} well yet.", &[("languages", &weak.join(", "))]);
            ui::wrapped(ui, RichText::new(text).small().color(ui::ink(ui, DANGER)), false);
            ui.add_space(6.0);
        }
    }

    /// Removable chips for `transcription.spoken_languages` and a searchable
    /// "Add". `at_end` fills a line from its end, with a bare plus.
    fn language_chips(&mut self, ui: &mut egui::Ui, rec: &[String], at_end: bool) {
        let spoken = &mut self.cfg.transcription.spoken_languages;
        let q = &mut self.pref_search;
        let mut remove = None;
        let keep_one = self.page != super::Page::Welcome;
        let mut chips = |ui: &mut egui::Ui, spoken: &[String]| {
            let n = spoken.len();
            for k in 0..n {
                let i = if at_end { n - 1 - k } else { k };
                let name = lang_label(&spoken[i]);
                // In the settings one always stays, as in Handy.
                let tip = if keep_one && n == 1 { String::new() } else { trf("Remove {{language}}", &[("language", &name)]) };
                if ui::removable_chip(ui, &name, tip) {
                    remove = Some(i);
                }
            }
        };
        if !at_end {
            chips(ui, spoken);
        }
        let label = if spoken.is_empty() { tr("Search languages") } else { tr("Add another") };
        let bare = at_end && !spoken.is_empty();
        let shown = if bare { String::new() } else { format!("+ {label}") };
        let combo = if bare {
            egui::ComboBox::from_id_salt("add_language").width(20.0).icon(|ui, rect, v, _| ui::paint_icon(ui, rect.center(), 15.0, icons::PLUS, v.fg_stroke.color))
        } else {
            ui::combo("add_language").width(200.0)
        };
        let r = combo.selected_text(shown).height(340.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
            ui.set_min_width(220.0);
            let enter = search_box(ui, q, "Search languages");
            let hits = search(rec.iter().filter(|c| !spoken.contains(c)), q);
            if hits.is_empty() {
                ui.label(RichText::new(trf("No language matches “{{query}}”", &[("query", q)])).weak());
            }
            for (i, code) in hits.into_iter().enumerate() {
                if ui.selectable_label(enter && i == 0, lang_label(code)).clicked() || (enter && i == 0) {
                    spoken.push(code.clone());
                    q.clear();
                }
            }
        });
        if r.response.clicked() {
            q.clear();
        }
        ui::named(&r.response, &label);
        r.response.on_hover_text(label);
        if at_end {
            chips(ui, spoken);
        }
        if let Some(i) = remove {
            spoken.remove(i);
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
                if ui::icon_button(ui, icons::CLOSE, tr("Stop downloading the language detector")).clicked() {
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
        let shown = lang_label(&active);
        let r = ui::combo("model_language").selected_text(&shown).width(CTRL_W).height(360.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
            let mut enter = search_box(ui, q, "Search languages...");
            let mut pick = |ui: &mut egui::Ui, code: &str, enabled: bool, tip: &str| {
                let r = ui.add_enabled(enabled, egui::Button::selectable(active == code, lang_label(code)));
                let r = if tip.is_empty() { r } else { r.on_disabled_hover_text(tr(tip)) };
                if r.clicked() || (enabled && std::mem::take(&mut enter)) {
                    t.language = code.to_string();
                    ui.close();
                }
            };
            let mut shown = 0;
            if tr("Auto").to_lowercase().starts_with(&q.trim().to_lowercase()) {
                pick(ui, "auto", auto_ok, "Auto is disabled");
                shown += 1;
            }
            for c in search(main, q) {
                pick(ui, c, true, "");
                shown += 1;
            }
            let rest = search(&others, q);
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
        if r.response.clicked() {
            q.clear();
        }
        ui::named(&r.response, &shown);
    }

    fn sound_card(&mut self, ui: &mut egui::Ui) {
        let mic = self.cfg.audio.microphone.clone();
        let channels = *self.channels.entry(mic.clone()).or_insert_with(|| crate::audio::input_channels(&mic));
        let a = &mut self.cfg.audio;
        let f = &mut self.cfg.feedback;
        let (mics, outs) = (&mut self.mics, &mut self.outputs);
        ui::card(ui, "Sound", |ui| {
            ui::row(ui, "Microphone", "Select your preferred microphone device", |ui| device_combo(ui, "mic", &mut a.microphone, mics, crate::audio::input_devices));
            if channels > 1 {
                ui::row(ui, "Input Channel", "Select which input channel to record from. Use this if your audio interface has multiple inputs.", |ui| {
                    let label = |n: u16| if n == 0 { tr("Average all channels") } else { trf("Channel {{n}}", &[("n", &n.to_string())]) };
                    let shown = label(a.channel);
                    let r = ui::combo("channel").selected_text(&shown).width(CTRL_W).show_ui(ui, |ui| {
                        for n in 0..=channels {
                            ui.selectable_value(&mut a.channel, n, label(n));
                        }
                    });
                    ui::named(&r.response, &shown);
                });
            }
            ui::toggle(ui, "Mute While Recording", "Mute system audio during recording", &mut a.mute_while_recording);
            ui::toggle(ui, "Audio Feedback", "Play sound when recording starts and stops", &mut f.sounds);
            ui.add_enabled_ui(f.sounds, |ui| {
                ui::row(ui, "Output Device", "Select your preferred audio output device for feedback sounds", |ui| {
                    device_combo(ui, "out", &mut a.output_device, outs, crate::audio::output_devices)
                });
                ui::row(ui, "Volume", "Adjust the volume of audio feedback sounds", |ui| {
                    if ui::icon_button(ui, icons::PLAY, tr("Play")).clicked() {
                        crate::sound::preview(f, &a.output_device);
                    }
                    ui::slider(ui, &mut f.volume, 0.0..=1.0, 0.01, None, |v| format!("{:.0}%", v * 100.0));
                });
            });
        });
    }
}

/// A device drop-down whose first entry is the system default ("").
/// Opening it looks again at what is connected, as in Handy.
pub(super) fn device_combo(ui: &mut egui::Ui, id: &str, value: &mut String, devices: &mut Vec<String>, look: fn() -> Vec<String>) {
    let shown = if value.is_empty() { tr("Default") } else { value.clone() };
    let r = ui::combo(id).selected_text(&shown).width(CTRL_W).show_ui(ui, |ui| {
        ui.selectable_value(value, String::new(), tr("Default"));
        for d in devices.iter() {
            ui.selectable_value(value, d.clone(), d);
        }
        // Part of the name is enough for the runtime.
        if !value.is_empty() && !devices.iter().any(|d| d.contains(value.as_str())) {
            ui.selectable_value(value, value.clone(), RichText::new(format!("{value} ({})", tr("not connected"))).color(ui::ink(ui, ACCENT)));
        }
    });
    ui::named(&r.response, &shown);
    if r.response.clicked() {
        *devices = look();
    }
}
