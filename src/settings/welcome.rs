//! The first-run welcome, after Handy's onboarding: languages, the
//! permissions a system still withholds, a speech model, a
//! try in a note, and done. Debug can replay it as a preview, which keeps
//! every choice out of the config.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, vec2, Align, Color32, CornerRadius, Margin, RichText, Stroke};
use serde::{Deserialize, Serialize};

use super::general::{device_combo, lang_label};
use super::history::clock;
use super::models::{grade_badge, speed_bars};
use super::ui::{self, tr, trf, Weight, ACCENT, DANGER, GOOD};
use super::{App, Page};
use crate::config::Config;
use crate::{catalog, i18n, util};

const W: f32 = 560.0;

/// The screens Debug can preview.
pub(super) const SCREENS: [(Step, &str); 5] =
    [(Step::Languages, "Languages"), (Step::Permission, "Permissions"), (Step::Model, "Speech model"), (Step::Try, "Give it a try!"), (Step::Done, "You're all set")];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Step {
    Languages,
    Permission,
    Model,
    Try,
    Done,
}

/// What a welcome closed halfway goes on from, as Handy's does. The rest of
/// the choices are in the config.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Progress {
    step: Step,
    model: String,
    show_all: bool,
    at_login: bool,
}

fn progress_path() -> PathBuf {
    Config::dir().join("welcome.json")
}

/// The welcome's own state, kept on the App.
pub(super) struct Welcome {
    pub step: usize,
    pub preview: bool,
    pub from: Page,
    /// The system withheld a permission when the welcome opened.
    pub ask: bool,
    pub model: String,
    pub show_all: bool,
    pub note: String,
    pub at_login: bool,
    /// What `welcome.json` has.
    kept: Option<Progress>,
}

impl Welcome {
    pub fn new(preview: bool, from: Page) -> Self {
        Welcome {
            step: 0,
            preview,
            from,
            ask: !(util::microphone_allowed() && util::accessibility_allowed()),
            model: String::new(),
            show_all: false,
            note: String::new(),
            at_login: util::autostart_enabled(),
            kept: None,
        }
    }

    /// Goes on from `p`. A permission still withheld comes first, since the
    /// steps after it need it.
    fn resume(&mut self, p: Progress) {
        let steps = self.steps();
        let at = |s: Step| steps.iter().position(|x| *x == s);
        let last = at(Step::Permission).unwrap_or(steps.len());
        self.step = at(p.step).or(at(Step::Model)).unwrap_or(0).min(last);
        (self.model, self.show_all, self.at_login) = (p.model.clone(), p.show_all, p.at_login);
        self.kept = Some(p);
    }

    /// Writes down where it stands, when that changed.
    fn keep(&mut self) {
        let steps = self.steps();
        let step = steps[self.step.min(steps.len() - 1)];
        let now = Progress { step, model: self.model.clone(), show_all: self.show_all, at_login: self.at_login };
        if self.preview || self.kept.as_ref() == Some(&now) {
            return;
        }
        if let Err(e) = std::fs::write(progress_path(), serde_json::to_string(&now).unwrap_or_default()) {
            crate::log!("welcome: cannot keep where it stands: {e}");
        }
        self.kept = Some(now);
    }

    fn steps(&self) -> Vec<Step> {
        let mut s = vec![Step::Languages];
        if self.ask {
            s.push(Step::Permission);
        }
        s.extend([Step::Model, Step::Try, Step::Done]);
        s
    }
}

/// Strips Handy's inline markup (`<b>`, `<0>`, `<keys/>`), putting `keys`
/// where `<keys/>` was.
fn plain(s: &str, keys: &str) -> String {
    let s = s.replace("<keys/>", keys);
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

impl App {
    /// Previews one screen, or runs the whole welcome for real.
    pub(super) fn open_welcome(&mut self, preview: Option<Step>) {
        // A preview goes back to what is on the disk.
        self.save();
        let from = if self.page == Page::Welcome { Page::General } else { self.page };
        if preview.is_none() {
            let _ = std::fs::remove_file(progress_path());
        }
        self.start_welcome(preview.is_some(), from);
        if let (Some(step), Some(w)) = (preview, &mut self.welcome) {
            w.ask |= step == Step::Permission;
            w.step = w.steps().iter().position(|s| *s == step).unwrap_or(0);
        }
        self.page = Page::Welcome;
    }

    /// Starts the welcome, or goes on with the one closed halfway.
    pub(super) fn start_welcome(&mut self, preview: bool, from: Page) {
        let mut w = Welcome::new(preview, from);
        if !preview {
            if let Some(p) = std::fs::read_to_string(progress_path()).ok().and_then(|s| serde_json::from_str(&s).ok()) {
                w.resume(p);
            }
        }
        self.welcome = Some(w);
        // Start from the system's languages, as Handy does.
        let t = &mut self.cfg.transcription;
        if t.spoken_languages.is_empty() {
            let tags = i18n::system_languages();
            crate::log!("system languages: {}", tags.join(" "));
            t.spoken_languages = catalog::suggested_languages(&tags);
            if t.chinese_script == "as_transcribed" {
                if let Some(s) = tags.iter().find_map(|l| crate::chinese::script_for_locale(l)) {
                    t.chinese_script = s.into();
                }
            }
        }
    }

    /// Ends the welcome; a real run marks the app onboarded.
    fn close_welcome(&mut self) {
        let Some(w) = self.welcome.take() else { return };
        if w.preview {
            self.cfg = self.saved.clone();
            self.sync_buffers();
        } else {
            self.cfg.app.onboarded = true;
            let _ = std::fs::remove_file(progress_path());
            if w.at_login != util::autostart_enabled() {
                util::set_autostart(w.at_login);
                self.autostart = w.at_login;
            }
        }
        self.page = if w.preview { w.from } else { Page::General };
    }

    pub(super) fn welcome_previewing(&self) -> bool {
        self.welcome.as_ref().is_some_and(|w| w.preview)
    }

    /// The whole window while the welcome runs.
    pub(super) fn page_welcome(&mut self, ui: &mut egui::Ui) {
        if self.welcome.is_none() {
            self.start_welcome(false, Page::General);
        }
        self.catalog();
        let (steps, step_i) = {
            let w = self.welcome.as_ref().unwrap();
            (w.steps(), w.step.min(w.steps().len() - 1))
        };
        let step = steps[step_i];
        let pl = ui::p(ui);
        let mut exit = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let w = (ui.available_width() - 48.0).min(W);
            let pad = ((ui.available_width() - w) / 2.0).max(24.0);
            ui.horizontal_top(|ui| {
                ui.add_space(pad);
                ui::column(ui, |ui| {
                    ui.set_width(w);
                    ui.add_space(28.0);
                    // Progress: dots and "Step n of m".
                    ui.horizontal(|ui| {
                        for i in 0..steps.len() {
                            let (r, _) = ui.allocate_exact_size(vec2(if i == step_i { 22.0 } else { 8.0 }, 8.0), egui::Sense::hover());
                            let c = if i <= step_i { ACCENT } else { pl.stroke };
                            ui.painter().rect_filled(r, 4.0, c);
                        }
                        ui.add_space(6.0);
                        let n = (step_i + 1).to_string();
                        let count = steps.len().to_string();
                        ui.label(RichText::new(trf("Step {{step}} of {{count}}", &[("step", &n), ("count", &count)])).small().color(pl.weak));
                        if self.welcome_previewing() {
                            ui.with_layout(ui::trail(Align::Center), |ui| {
                                exit = ui.button(tr("Exit Preview")).clicked();
                                ui::chip(ui, "Preview", ACCENT).on_hover_text(tr("Nothing you choose here is saved"));
                            });
                        }
                    });
                    ui.add_space(22.0);
                    let ok = match step {
                        Step::Languages => self.welcome_languages(ui),
                        Step::Permission => self.welcome_permission(ui),
                        Step::Model => self.welcome_model(ui),
                        Step::Try => self.welcome_try(ui),
                        Step::Done => self.welcome_done(ui),
                    };
                    ui.add_space(20.0);
                    self.welcome_shell(ui, step, step_i, ok);
                    ui.add_space(24.0);
                });
            });
        });
        if exit {
            self.close_welcome();
        }
        if let Some(w) = &mut self.welcome {
            w.keep();
        }
    }

    fn heading(ui: &mut egui::Ui, title: &str, sub: &str) {
        ui.label(RichText::new(title).size(26.0).medium());
        ui.add_space(4.0);
        if !sub.is_empty() {
            ui.label(RichText::new(sub).size(15.0).color(ui::weak(ui)));
        }
        ui.add_space(18.0);
    }

    /// Back and Continue; `ok` is the hint that blocks Continue, if any.
    fn welcome_shell(&mut self, ui: &mut egui::Ui, step: Step, i: usize, ok: Result<(), String>) {
        let mut next = false;
        let mut back = false;
        ui.horizontal(|ui| {
            if i > 0 && step != Step::Done && ui.add(egui::Button::new(tr("Back")).min_size(vec2(90.0, 34.0))).clicked() {
                back = true;
            }
            ui.with_layout(ui::trail(Align::Center), |ui| {
                let label = match step {
                    Step::Model => self.model_button_label(),
                    Step::Try => tr("Finish"),
                    Step::Done => tr("Done"),
                    _ => tr("Continue"),
                };
                let b = egui::Button::new(RichText::new(label).medium().color(Color32::WHITE)).fill(ui::FILL).min_size(vec2(130.0, 36.0));
                if ui.add_enabled(ok.is_ok(), b).clicked() {
                    next = true;
                }
                if step == Step::Try && ui.add(egui::Button::new(tr("Skip")).frame(false)).clicked() {
                    next = true;
                }
                if let Err(hint) = &ok {
                    ui.label(RichText::new(hint).small().color(ui::weak(ui)));
                }
            });
        });
        let w = self.welcome.as_mut().unwrap();
        if back {
            w.step = i.saturating_sub(1);
        }
        if next {
            match step {
                Step::Model => {
                    self.start_welcome_download();
                    self.welcome.as_mut().unwrap().step = i + 1;
                }
                Step::Done => self.close_welcome(),
                _ => w.step = i + 1,
            }
        }
    }

    // ------------------------------------------------------------ steps

    fn welcome_languages(&mut self, ui: &mut egui::Ui) -> Result<(), String> {
        Self::heading(ui, &tr("Speak instead of typing, in any app"), &tr("Pick the languages you will dictate in"));
        let rec = self.recommendable_languages();
        ui::card(ui, "Languages", |ui| {
            ui.add_space(8.0);
            self.language_list(ui, &rec);
            ui.add_space(8.0);
        });
        let spoken = self.cfg.transcription.spoken_languages.clone();
        let chinese: Vec<String> = spoken.iter().filter(|l| l.starts_with("zh") || *l == "yue").map(|l| lang_label(l)).collect();
        if !chinese.is_empty() {
            ui::card(ui, "", |ui| {
                ui::row(ui, "Chinese characters", trf("You speak {{languages}}. Which characters should hasty write?", &[("languages", &chinese.join(", "))]), |ui| {
                    let t = &mut self.cfg.transcription.chinese_script;
                    if t == "as_transcribed" {
                        *t = "simplified".into();
                    }
                    ui::choice(ui, "zh-script", t, &[("simplified", "Simplified"), ("traditional_tw", "Taiwan"), ("traditional_hk", "Hong Kong")]);
                });
            });
        }
        ui::card(ui, "", |ui| {
            let shown = i18n::native_name(&self.cfg.app.language).to_string();
            let desc = plain(&trf("Menus in <b>{{language}}</b>", &[("language", &shown)]), "");
            ui::row(ui, "App language", desc, |ui| {
                let r = ui::combo("welcome-app-lang").selected_text(&shown).width(ui::CTRL_W).height(360.0).show_ui(ui, |ui| {
                    for c in i18n::CODES {
                        ui.selectable_value(&mut self.cfg.app.language, c.to_string(), i18n::native_name(c));
                    }
                });
                ui::named(&r.response, &shown);
            });
        });
        if spoken.is_empty() {
            return Err(tr("Pick at least one language"));
        }
        Ok(())
    }

    fn welcome_permission(&mut self, ui: &mut egui::Ui) -> Result<(), String> {
        let mac = cfg!(target_os = "macos");
        if mac {
            Self::heading(ui, &tr("Two permissions, then you're set"), &tr("macOS asks before any app can listen or type."));
        } else {
            Self::heading(ui, &tr("One permission, then you're set"), &tr("Windows asks before any app can listen."));
        }
        // A preview shows it and asks for nothing.
        let real = !self.welcome_previewing();
        let (mic, keys) = self.permission_card(ui, real);
        match (mic, keys) {
            _ if !real => Ok(()),
            (true, true) => Ok(()),
            (false, true) => Err(tr("Allow the microphone to continue")),
            _ => Err(tr("Allow both to continue")),
        }
    }

    /// The permissions and what to do about each; `real` buttons ask. Returns
    /// whether the microphone and the keyboard are allowed.
    pub(super) fn permission_card(&mut self, ui: &mut egui::Ui, real: bool) -> (bool, bool) {
        let mac = cfg!(target_os = "macos");
        let (mic, keys) = (util::microphone_allowed(), util::accessibility_allowed());
        let state = |ui: &mut egui::Ui, allowed: bool, asks: bool| {
            if allowed {
                ui.label(RichText::new(format!("✔ {}", tr("Allowed"))).medium().color(ui::ink(ui, GOOD)));
                return false;
            }
            let pressed = ui::accent_button(ui, if asks { "Allow" } else { "Open settings" }).clicked();
            ui.label(RichText::new(tr("Waiting")).color(ui::weak(ui)));
            ui.add(egui::Spinner::new());
            pressed
        };
        ui::card(ui, "", |ui| {
            ui::row(ui, "Microphone", "So hasty can hear you. Audio is turned into text on this computer and never uploaded.", |ui| {
                if state(ui, mic, util::microphone_can_ask()) && real {
                    util::ask_microphone();
                }
            });
            if mac {
                ui::row(ui, "Accessibility", "So your shortcut works in every app, and hasty can type the text where your cursor is.", |ui| {
                    if state(ui, keys, true) && real {
                        util::ask_accessibility();
                    }
                });
            }
            if !(mic && keys) {
                ui::note(ui, if mac { "Turn on hasty in System Settings, then come back here." } else { "Turn on microphone access in Windows Settings, then come back here." });
                ui.add_space(8.0);
            }
        });
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        (mic, keys)
    }

    fn welcome_model(&mut self, ui: &mut egui::Ui) -> Result<(), String> {
        Self::heading(ui, &tr("Choose a speech model"), &tr("The speech model turns your speech into text, right on this computer"));
        let picks = self.picks();
        let langs = self.grading_languages();
        let cpu = self.cfg.engine.accelerator == "cpu";
        let catalog = self.catalog.clone();
        let w = self.welcome.as_mut().unwrap();
        if w.model.is_empty() || !catalog.iter().any(|e| e.id == w.model) {
            w.model = picks.iter().find(|p| p.roles.contains(&"best")).or(picks.first()).map(|p| p.id.clone()).unwrap_or_default();
        }
        let mut list: Vec<(&catalog::Entry, &str)> = Vec::new();
        for role in ["best", "fast", "accurate"] {
            if let Some(p) = picks.iter().find(|p| p.roles.contains(&role)) {
                if let Some(e) = catalog.iter().find(|e| e.id == p.id) {
                    if !list.iter().any(|(x, _)| x.id == e.id) {
                        list.push((e, role));
                    }
                }
            }
        }
        let curated: Vec<&catalog::Entry> = catalog.iter().filter(|e| e.curated && !list.iter().any(|(x, _)| x.id == e.id)).collect();
        if w.show_all {
            list.extend(curated.iter().map(|e| (*e, "")));
        }
        let mut chosen = None;
        for (e, role) in &list {
            let line = match *role {
                "best" => tr("The best balance of speed and accuracy for your languages"),
                "fast" => tr("Quicker, with a few more mistakes"),
                "accurate" => tr("Fewest mistakes, but slower"),
                _ => e.description.clone(),
            };
            if model_card(ui, e, &line, w.model == e.id, &langs, cpu) {
                chosen = Some(e.id.clone());
            }
        }
        if let Some(id) = chosen {
            w.model = id;
        }
        if !w.show_all && !curated.is_empty() {
            let n = (list.len() + curated.len()).to_string();
            if ui.add(egui::Button::new(RichText::new(trf("Show all {{count}} models", &[("count", &n)])).color(ui::ink(ui, ACCENT))).frame(false)).clicked() {
                w.show_all = true;
            }
        }
        let installed = catalog.iter().find(|e| e.id == w.model).is_some_and(|e| e.installed());
        if !installed && !w.preview {
            ui.add_space(4.0);
            ui::note(ui, "Downloads while you finish setup");
        }
        if w.model.is_empty() {
            return Err(tr("Failed to select model"));
        }
        Ok(())
    }

    fn model_button_label(&self) -> String {
        let Some(w) = &self.welcome else { return tr("Continue") };
        match self.catalog.iter().find(|e| e.id == w.model) {
            Some(e) if !e.installed() && !self.downloads.contains_key(&e.id) => trf("Download {{size}}", &[("size", &catalog::human_size(e.size))]),
            _ => tr("Continue"),
        }
    }

    /// Starts the chosen model's download, or switches to it when it is
    /// already here. A preview only pretends.
    fn start_welcome_download(&mut self) {
        let Some(w) = &self.welcome else { return };
        if w.preview {
            return;
        }
        let Some(e) = self.catalog.iter().find(|e| e.id == w.model).cloned() else { return };
        // An earlier choice still downloading is not to win when it is done.
        self.use_after.clear();
        if e.installed() {
            self.cfg.engine.model = e.config_value();
        } else {
            self.download(&e, true);
        }
        if e.needs_detector() && self.cfg.transcription.spoken_languages.len() > 1 {
            if let Some(d) = catalog::detector() {
                if !d.installed() {
                    self.download(&d, false);
                }
            }
        }
    }

    /// The chosen model's download, as Handy's card under the try step.
    fn download_status(&mut self, ui: &mut egui::Ui) {
        let Some(w) = &self.welcome else { return };
        let Some(e) = self.catalog.iter().find(|e| e.id == w.model) else { return };
        let mut retry = false;
        ui::card(ui, "", |ui| {
            ui.add_space(10.0);
            if let Some(d) = self.downloads.get(&e.id) {
                let got = d.received();
                let frac = if d.total > 0 { got as f32 / d.total as f32 } else { 0.0 };
                if matches!(d.status(), catalog::Status::Verifying) {
                    ui.label(RichText::new(trf("Checking {{name}}", &[("name", &e.name)])).medium());
                    ui::note(ui, "Making sure the download is complete");
                } else {
                    ui.label(RichText::new(trf("Downloading {{name}}", &[("name", &e.name)])).medium());
                    let done = catalog::human_size(got);
                    let total = catalog::human_size(d.total);
                    ui::note(ui, match d.left() {
                        Some(s) => trf("{{done}} of {{total}}, {{time}} left", &[("done", &done), ("total", &total), ("time", &clock(s))]),
                        None => trf("{{done}} of {{total}}", &[("done", &done), ("total", &total)]),
                    });
                }
                ui.add(egui::ProgressBar::new(frac).desired_height(6.0).fill(ACCENT));
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            } else if e.installed() {
                ui.label(RichText::new(format!("✔ {}", trf("{{name}} is ready", &[("name", &e.name)]))).medium().color(ui::ink(ui, GOOD)));
            } else if w.preview {
                ui.label(RichText::new(trf("Downloading {{name}}", &[("name", &e.name)])).medium());
                ui::note(ui, "Nothing you choose here is saved");
            } else {
                ui.label(RichText::new(trf("{{name}} stopped downloading", &[("name", &e.name)])).medium().color(ui::ink(ui, DANGER)));
                if let Some(why) = self.failed.get(&e.id) {
                    ui::wrapped(ui, RichText::new(why).small().color(ui::weak(ui)), true);
                }
                ui::note(ui, "Retry picks up where it stopped");
                ui.add_space(4.0);
                retry = ui::accent_button(ui, "Retry download").clicked();
            }
            ui.add_space(10.0);
        });
        if retry {
            self.start_welcome_download();
        }
    }

    fn welcome_try(&mut self, ui: &mut egui::Ui) -> Result<(), String> {
        Self::heading(ui, &tr("Give it a try!"), &tr("Talk in any app, with one shortcut"));
        self.download_status(ui);
        ui::card(ui, "", |ui| {
            self.hotkey(ui, "transcribe", "Your shortcut is", "");
            ui::row(ui, "Microphone", "", |ui| device_combo(ui, "welcome-mic", &mut self.cfg.audio.microphone, &mut self.mics, crate::audio::input_devices));
        });
        let keys = ui::pretty_keys(&self.cfg.hotkeys.transcribe);
        let hold = self.cfg.hotkeys.mode != "toggle";
        let steps = if hold {
            [plain(&tr("Click where you’d type."), ""), plain(&tr("Hold your shortcut and talk."), ""), plain(&tr("Let go, and your words appear."), "")]
        } else {
            [plain(&tr("Click where you’d type."), ""), plain(&tr("Tap your shortcut and talk."), ""), plain(&tr("Tap again, and your words appear."), "")]
        };
        ui.horizontal_wrapped(|ui| {
            for (i, s) in steps.iter().enumerate() {
                ui.label(RichText::new(format!("{}", i + 1)).medium().color(ui::ink(ui, ACCENT)));
                ui.label(s);
                ui.add_space(8.0);
            }
        });
        ui.add_space(10.0);
        let pl = ui::p(ui);
        let w = self.welcome.as_mut().unwrap();
        egui::Frame::new()
            .fill(pl.card)
            .stroke(Stroke::new(1.0, pl.stroke))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(tr("Note")).small().medium().color(pl.weak));
                let r = ui.add(egui::TextEdit::multiline(&mut w.note).hint_text(tr("New note")).desired_rows(5).desired_width(f32::INFINITY).frame(egui::Frame::NONE));
                ui::label(r, Some(tr("New note")));
            });
        ui.add_space(8.0);
        let tip = if w.note.trim().is_empty() {
            plain(&tr(if hold { "Hold <keys/> and talk." } else { "Now tap <keys/> once, then talk." }), &keys)
        } else {
            tr("You got it! Give me five")
        };
        ui.label(RichText::new(tip).color(if w.note.trim().is_empty() { ui::weak(ui) } else { ui::ink(ui, GOOD) }));
        Ok(())
    }

    fn welcome_done(&mut self, ui: &mut egui::Ui) -> Result<(), String> {
        let keys = ui::pretty_keys(&self.cfg.hotkeys.transcribe);
        let sub = if self.cfg.app.show_tray_icon {
            plain(&tr("hasty's in your system tray now. Hold or tap <keys/> in any app to talk."), &keys)
        } else {
            plain(&tr("Hold or tap <keys/> in any app to talk."), &keys)
        };
        Self::heading(ui, &tr("You're all set"), &sub);
        let langs: Vec<String> = self.cfg.transcription.spoken_languages.iter().map(|l| lang_label(l)).collect();
        let model = {
            let w = self.welcome.as_ref().unwrap();
            self.catalog.iter().find(|e| e.id == w.model).map(|e| e.name.clone()).unwrap_or_else(|| ui::short_model(&self.cfg.engine.model))
        };
        // No model yet: the download goes on after the welcome.
        if !self.welcome_previewing() && self.model_in_use().is_none() {
            self.download_status(ui);
        }
        let mut go = None;
        ui::card(ui, "", |ui| {
            ui::row(ui, "Languages", langs.join(", "), |ui| {
                if ui.button(tr("Change")).clicked() {
                    go = Some(Step::Languages);
                }
            });
            ui::row(ui, "Speech model", model, |ui| {
                if ui.button(tr("Change")).clicked() {
                    go = Some(Step::Model);
                }
            });
            ui::row(ui, "Shortcut", keys.clone(), |ui| {
                if ui.button(tr("Change")).clicked() {
                    go = Some(Step::Try);
                }
            });
            let w = self.welcome.as_mut().unwrap();
            ui::toggle(ui, "Start hasty when I log in", "", &mut w.at_login);
        });
        ui::note(ui, "You can change these later in Settings");
        if let Some(step) = go {
            let w = self.welcome.as_mut().unwrap();
            w.step = w.steps().iter().position(|s| *s == step).unwrap_or(0);
        }
        Ok(())
    }
}

/// A model as a radio card: name, one line, grade, speed and size.
fn model_card(ui: &mut egui::Ui, e: &catalog::Entry, line: &str, selected: bool, langs: &[String], cpu: bool) -> bool {
    let pl = ui::p(ui);
    let stroke = if selected { Stroke::new(2.0, ACCENT) } else { Stroke::new(1.0, pl.stroke) };
    let r = egui::Frame::new()
        .fill(pl.card)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
                ui.painter().circle_stroke(dot.center(), 8.0, Stroke::new(1.5, if selected { ACCENT } else { pl.weak }));
                if selected {
                    ui.painter().circle_filled(dot.center(), 4.5, ACCENT);
                }
                ui::column(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&e.name).medium().size(15.0));
                        if e.installed() {
                            ui::chip(ui, "Downloaded", GOOD);
                        }
                    });
                    if !line.is_empty() {
                        ui::wrapped(ui, RichText::new(line).color(pl.weak), false);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        grade_badge(ui, e, langs);
                        speed_bars(ui, e, cpu);
                        ui.label(RichText::new(catalog::human_size(e.size)).small().color(pl.weak));
                    });
                });
            });
        });
    ui.add_space(8.0);
    let r = r.response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    ui::focus_ring(ui, &r, r.rect, 10.0);
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, &e.name));
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_on_where_it_stopped() {
        let at = |ask: bool, step: &str| {
            let mut w = Welcome::new(true, Page::General);
            w.ask = ask;
            w.resume(serde_json::from_str(&format!(r#"{{"step":"{step}","model":"m","show_all":true,"at_login":true}}"#)).unwrap());
            assert!(w.model == "m" && w.show_all && w.at_login);
            w.steps()[w.step]
        };
        assert_eq!(at(false, "try"), Step::Try);
        assert_eq!(at(true, "permission"), Step::Permission);
        // Granted since, which on macOS may take a restart.
        assert_eq!(at(false, "permission"), Step::Model);
        // Withdrawn since.
        assert_eq!(at(true, "try"), Step::Permission);
        assert_eq!(at(true, "languages"), Step::Languages);
    }
}
