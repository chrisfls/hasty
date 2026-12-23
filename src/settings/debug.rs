//! Debug and About, as in Handy, plus hasty's own files and model catalog.

use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Align, Color32, RichText};

use super::general::device_combo;
use super::ui::{self, tr, trf, ACCENT, CTRL_W, DANGER, GOOD};
use super::{App, Check, LogView};
use crate::config::Config;
use crate::{catalog, i18n, kbdiag, update, util};

/// Lines kept in the live log view.
const MAX_LINES: usize = 2000;
const SOURCE: &str = "https://github.com/chrisfls/hasty"; // no-tr

impl App {
    pub(super) fn page_debug(&mut self, ui: &mut egui::Ui) {
        self.logs_card(ui);
        self.debug_card(ui);
        // Windows only: the other systems register shortcuts, with no hook to check.
        if cfg!(windows) {
            self.diagnostic_card(ui);
        }
        self.files_card(ui);
    }

    fn logs_card(&mut self, ui: &mut egui::Ui) {
        ui::card(ui, "", |ui| {
            let dir = util::log_path().parent().map(|p| p.to_path_buf()).unwrap_or_default();
            ui::row(ui, "Log Directory", "Location where log files are stored", |ui| {
                if ui.button(tr("Open")).clicked() {
                    util::open_path(&dir);
                }
                ui::path_label(ui, &dir);
            });
            ui::row(ui, "Log Level", "Set the verbosity of logging", |ui| {
                ui::segmented(ui, &mut self.cfg.app.log_level, &[("error", "Error", ""), ("info", "Info", ""), ("debug", "Debug", "")]);
            });
            ui::row_wide(
                ui,
                "Live Logs",
                "Stream application logs in real time to diagnose issues without opening the log file. Only logs emitted while this panel is open are shown; respects the Log Level setting above.",
                |ui| self.live_logs(ui),
            );
        });
    }

    fn live_logs(&mut self, ui: &mut egui::Ui) {
        let path = util::log_path();
        let logs = self.logs.get_or_insert_with(|| LogView {
            offset: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
            lines: Vec::new(),
            paused: false,
            copied_at: None,
        });
        if !logs.paused {
            if let Ok(mut f) = std::fs::File::open(&path) {
                let len = f.metadata().map(|m| m.len()).unwrap_or(0);
                if len < logs.offset {
                    logs.offset = 0; // the log was rotated
                }
                if len > logs.offset && f.seek(SeekFrom::Start(logs.offset)).is_ok() {
                    let mut buf = Vec::new();
                    if f.take(len - logs.offset).read_to_end(&mut buf).is_ok() {
                        logs.offset = len;
                        logs.lines.extend(String::from_utf8_lossy(&buf).lines().map(String::from));
                        let n = logs.lines.len();
                        if n > MAX_LINES {
                            logs.lines.drain(..n - MAX_LINES);
                        }
                    }
                }
            }
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        ui.horizontal(|ui| {
            let (dot, label) = if logs.paused { (ui::weak(ui), tr("Paused")) } else { (GOOD, tr("Live")) };
            let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, dot);
            ui.label(RichText::new(label).small().strong());
            ui.label(RichText::new(trf("{{count}} lines", &[("count", &logs.lines.len().to_string())])).small().color(ui::weak(ui)));
            ui.with_layout(ui::trail(Align::Center), |ui| {
                if ui.add_enabled(!logs.lines.is_empty(), egui::Button::new(tr("Clear"))).clicked() {
                    logs.lines.clear();
                }
                let copied = logs.copied_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                if ui.add_enabled(!logs.lines.is_empty(), egui::Button::new(if copied { tr("Copied") } else { tr("Copy") })).clicked() {
                    ui.ctx().copy_text(logs.lines.join("\n"));
                    logs.copied_at = Some(Instant::now());
                }
                if ui.button(if logs.paused { tr("Resume") } else { tr("Pause") }).clicked() {
                    logs.paused = !logs.paused;
                }
            });
        });
        let pl = ui::p(ui);
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .stroke(egui::Stroke::new(1.0, pl.stroke))
            .corner_radius(egui::CornerRadius::same(7))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(220.0).min_scrolled_height(220.0).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                    if logs.lines.is_empty() {
                        ui.label(RichText::new(tr("Waiting for logs… Entries appear here as the app emits them.")).small().color(pl.weak));
                    }
                    for l in &logs.lines {
                        let c = if l.contains("ERROR") || l.contains("error") { DANGER } else { pl.text };
                        ui::wrapped(ui, RichText::new(l).monospace().size(11.5).color(c), false);
                    }
                });
            });
    }

    fn debug_card(&mut self, ui: &mut egui::Ui) {
        let mics = self.mics.clone();
        let mut open_welcome = None;
        ui::card(ui, "", |ui| {
            ui::toggle(ui, "Check for Updates", "Automatically check for new versions of hasty", &mut self.cfg.app.update_checks);
            ui::row(ui, "Preview What's New", "Open the latest bundled release note without marking it as seen", |ui| {
                if ui.button(tr("Preview")).clicked() {
                    update::show_whats_new();
                }
            });
            ui::row(ui, "Preview Onboarding", "Preview onboarding screens without changing permissions, models, or completion state", |ui| {
                if ui.button(tr("Preview")).clicked() {
                    open_welcome = Some(true);
                }
            });
            ui::row(ui, "Run Onboarding", "Go through onboarding for real from the start: it asks for permissions, downloads models and saves your choices", |ui| {
                if ui.button(tr("Start")).clicked() {
                    open_welcome = Some(false);
                }
            });
            let f = &mut self.cfg.feedback;
            ui::row(ui, "Sound Theme", "Choose a sound theme for recording start and stop feedback", |ui| {
                if ui::icon_button(ui, "▶", tr("Play")).clicked() { // no-tr
                    crate::sound::preview(f, &self.cfg.audio.output_device);
                }
                ui.add_sized([CTRL_W - 34.0, 30.0], |ui: &mut egui::Ui| {
                    egui::ComboBox::from_id_salt("theme").selected_text(sound_name(&f.sound_theme)).width(CTRL_W - 34.0).show_ui(ui, |ui| {
                        for t in ["marimba", "pop", "custom"] {
                            ui.selectable_value(&mut f.sound_theme, t.to_string(), sound_name(t));
                        }
                    })
                    .response
                });
            });
            if f.sound_theme == "custom" {
                ui::row(ui, "", "", |ui| {
                    ui::text_field(ui, &mut f.custom_start, "start.wav"); // no-tr
                });
                ui::row(ui, "", "", |ui| {
                    ui::text_field(ui, &mut f.custom_stop, "stop.wav"); // no-tr
                });
            }
            let t = &mut self.cfg.transcription;
            ui::row(ui, "Word Correction Threshold", "Sensitivity for custom word corrections", |ui| {
                let mut v = t.word_correction_threshold as f32;
                let shown = format!("{v:.2}");
                ui::slider(ui, &mut v, 0.0..=1.0, shown);
                t.word_correction_threshold = (v as f64 * 100.0).round() / 100.0;
            });
            let a = &mut self.cfg.audio;
            ui::toggle(ui, "Always-On Microphone", "Keep microphone active for faster response", &mut a.always_on);
            ui::row(ui, "Clamshell Microphone", "Microphone to use when laptop lid is closed", |ui| {
                device_combo(ui, "clamshell", &mut a.clamshell_microphone, &mics);
            });
            ui::toggle(ui, "Post Processing", "Enable AI-powered text refinement after transcription", &mut self.cfg.post_process.enabled);
            ui::toggle(ui, "Mute While Recording", "Mute system audio during recording", &mut a.mute_while_recording);
            ui::toggle(ui, "Append Trailing Space", "Add a space after pasted transcription", &mut t.append_trailing_space);
            let h = &mut self.cfg.hotkeys;
            ui::row(ui, "Keyboard Implementation", "Choose the keyboard shortcut backend.", |ui| {
                ui::choice(ui, "kbd", &mut h.implementation, &[("hook", "Low-level hook"), ("register_hotkey", "RegisterHotKey"), ("none", "None")]); // no-tr
            });
            let o = &mut self.cfg.output;
            ui::row(
                ui,
                "Paste Delay (Before)",
                "Delay (in milliseconds) after copying text, before sending the paste keystroke. Increase if nothing gets pasted.",
                |ui| ui::number(ui, &mut o.paste_delay_ms, 0..=5000, "ms"), // no-tr
            );
            ui::row(
                ui,
                "Paste Delay (After)",
                "Delay (in milliseconds) after the paste keystroke, before restoring your previous clipboard. Increase if your old clipboard content is being pasted instead of the transcription.",
                |ui| ui::number(ui, &mut o.paste_delay_after_ms, 0..=5000, "ms"), // no-tr
            );
            ui::row(
                ui,
                "Hold Threshold",
                "Auto mode only: how long (in milliseconds) the shortcut must be held before it counts as a hold instead of a tap. Lower if short holds keep leaving recording on; raise if deliberate taps get treated as holds.",
                |ui| ui::number(ui, &mut h.hold_threshold_ms, 50..=2000, "ms"), // no-tr
            );
            #[cfg(any(windows, target_os = "macos"))]
            ui::toggle(
                ui,
                "Reliable Paste (Beta)",
                "Restore the clipboard only after the target app actually reads the transcription, instead of after a fixed delay. Intended to fix old clipboard content being pasted under system load. Requires a clipboard paste method; macOS and Windows only.",
                &mut o.reliable_paste,
            );
            ui::row(
                ui,
                "Extra Recording Buffer",
                "Extra time (in milliseconds) to keep recording after you release the key, to capture trailing audio. 0 = no extra buffer.",
                |ui| ui::number(ui, &mut a.extra_buffer_ms, 0..=3000, "ms"), // no-tr
            );
            ui::row(ui, "Language Detection Audio", "Seconds of speech the language detector hears. Longer is more accurate but slower.", |ui| {
                ui::number(ui, &mut t.language_detection_window_secs, 2..=30, "s"); // no-tr
            });
        });
        if let Some(preview) = open_welcome {
            self.open_welcome(preview);
        }
    }

    fn diagnostic_card(&mut self, ui: &mut egui::Ui) {
        ui::card(ui, "", |ui| {
            let running = kbdiag::running();
            ui::row(
                ui,
                "Keyboard Diagnostic",
                "Checks whether keyboard events reach hasty. Only event counts are recorded — never which keys you press.",
                |ui| {
                    if ui.add_enabled(!running, egui::Button::new(tr("Run 10s diagnostic"))).clicked() && kbdiag::start(10) {
                        self.kb_ran = true;
                    }
                },
            );
            if !self.kb_ran {
                return;
            }
            let c = kbdiag::counts();
            if running {
                let keys = ui::pretty_keys(&self.cfg.hotkeys.transcribe);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new(tr("Listening… press your shortcut a few times (e.g. Option+Space)").replace("Option+Space", &keys)).color(ACCENT)); // no-tr
                });
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
            egui::Grid::new("kbdiag").num_columns(4).spacing(vec2(24.0, 4.0)).show(ui, |ui| {
                for (label, n) in [("Key down", c.key_down), ("Key up", c.key_up), ("Modifiers", c.modifiers), ("Mouse", c.mouse)] {
                    ui::column(ui, |ui| {
                        ui.label(RichText::new(n.to_string()).size(20.0).strong());
                        ui.label(RichText::new(tr(label)).small().color(ui::weak(ui)));
                    });
                }
                ui.end_row();
            });
            if !running {
                let (text, color) = if c.ok() {
                    (tr("Key events are reaching hasty normally."), GOOD)
                } else if c.none() {
                    (tr("No events captured — did you press any keys during the test?"), DANGER)
                } else {
                    (tr("Modifier events arrived but no key events — something is suppressing keys even though Secure Input reports disabled. Please report this on GitHub."), DANGER)
                };
                ui::wrapped(ui, RichText::new(text).color(color), false);
            }
            ui.add_space(8.0);
        });
    }

    /// hasty's own: the config file, the model catalog and a full reset.
    fn files_card(&mut self, ui: &mut egui::Ui) {
        if let Some(rx) = &self.catalog_rx {
            match rx.try_recv() {
                Ok(r) => {
                    self.catalog_msg = match r {
                        Ok(true) => tr("Updated"),
                        Ok(false) => tr("Already up to date"),
                        Err(e) => e,
                    };
                    self.catalog_rx = None;
                    self.clear_catalog_caches();
                }
                Err(_) => ui.ctx().request_repaint_after(Duration::from_millis(200)),
            }
        }
        let mut reset = false;
        let mut fetch = false;
        let mut back = false;
        ui::card(ui, "Files", |ui| {
            ui::row(ui, "Config File", "Every setting on these pages, with comments. `hasty config` edits it from the terminal.", |ui| {
                if ui.button(tr("Open")).clicked() {
                    util::open_path(&Config::path());
                }
            });
            let (src, n) = catalog::source();
            let desc = trf("{{count}} models from Handy's list, {{source}}.", &[("count", &n.to_string()), ("source", &tr(if src == "updated" { "downloaded" } else { "built in" }))]);
            ui::row(ui, "Model List", desc, |ui| {
                if src == "updated" && ui.button(tr("Reset")).on_hover_text(tr("Go back to the list built into hasty")).clicked() {
                    back = true;
                }
                let busy = self.catalog_rx.is_some();
                if busy {
                    ui.add(egui::Spinner::new());
                } else if ui.button(tr("Update")).clicked() {
                    fetch = true;
                }
                if !self.catalog_msg.is_empty() {
                    ui.label(RichText::new(&self.catalog_msg).small().color(ui::weak(ui)));
                }
            });
            ui::row(ui, "Reset All Settings", "Puts every setting back to its default. History and models stay.", |ui| {
                if self.confirm_delete.as_deref() == Some("\u{0}reset") {
                    if ui.add(egui::Button::new(RichText::new(tr("Reset")).color(Color32::WHITE)).fill(DANGER)).clicked() {
                        reset = true;
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        self.confirm_delete = None;
                    }
                } else if ui::danger_button(ui, "Reset") {
                    self.confirm_delete = Some("\u{0}reset".into());
                }
            });
        });
        if fetch {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(catalog::update());
            });
            self.catalog_rx = Some(rx);
            self.catalog_msg.clear();
        }
        if back {
            catalog::reset();
            self.catalog_msg.clear();
            self.clear_catalog_caches();
        }
        if reset {
            let onboarded = self.cfg.app.onboarded;
            self.cfg = Config::default();
            self.cfg.app.onboarded = onboarded;
            self.confirm_delete = None;
            self.sync_buffers();
        }
    }

    pub(super) fn page_about(&mut self, ui: &mut egui::Ui) {
        if let Check::Running(rx) = &self.update {
            match rx.try_recv() {
                Ok(r) => self.update = Check::Done(r),
                Err(_) => ui.ctx().request_repaint_after(Duration::from_millis(200)),
            }
        }
        let mut check = false;
        ui::card(ui, "", |ui| {
            ui::row(ui, "Application Language", "Change the language of the hasty interface", |ui| {
                let cur = self.cfg.app.language.clone();
                let shown = i18n::native_name(&cur).to_string();
                let r = egui::ComboBox::from_id_salt("app-lang").selected_text(shown).width(CTRL_W).height(360.0).show_ui(ui, |ui| {
                    for c in i18n::CODES {
                        ui.selectable_value(&mut self.cfg.app.language, c.to_string(), i18n::native_name(c));
                    }
                });
                if r.response.clicked() || r.inner.is_some() {
                    let ctx = ui.ctx().clone();
                    self.load_fonts(&ctx, true);
                }
                if self.cfg.app.language != cur {
                    i18n::init(&self.cfg.app.language);
                }
            });
            ui::row(ui, "Application Theme", "Choose whether hasty follows your system theme or stays light or dark", |ui| {
                ui::segmented(ui, &mut self.cfg.app.theme, &[("system", "System", ""), ("light", "Light", ""), ("dark", "Dark", "")]);
            });
        });
        ui::card(ui, "", |ui| {
            ui::row(ui, "Version", "Current version of hasty", |ui| {
                match &self.update {
                    Check::Idle => {
                        if ui.button(tr("Check for updates")).clicked() {
                            check = true;
                        }
                    }
                    Check::Running(_) => {
                        ui.label(RichText::new(tr("Checking for updates...")).color(ui::weak(ui)));
                        ui.add(egui::Spinner::new());
                    }
                    Check::Done(Ok(None)) => {
                        if ui.button("⟳").on_hover_text(tr("Check for updates")).clicked() { // no-tr
                            check = true;
                        }
                        ui.label(RichText::new(format!("✔ {}", tr("Up to date"))).color(GOOD));
                    }
                    Check::Done(Ok(Some(r))) => {
                        if ui::accent_button(ui, format!("{} v{}", tr("Update available"), r.version)).clicked() {
                            update::open_url(&r.url);
                        }
                    }
                    Check::Done(Err(e)) => {
                        if ui.button(tr("Open GitHub Releases")).clicked() {
                            update::open_url(&update::releases_url());
                        }
                        if ui.button("⟳").on_hover_text(tr("Check for updates")).clicked() { // no-tr
                            check = true;
                        }
                        ui.label(RichText::new(e).small().color(DANGER)).on_hover_text(e.as_str());
                    }
                }
                ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).monospace().strong());
            });
            ui::toggle(ui, "Show What's New", "Show release notes after hasty updates", &mut self.cfg.app.show_whats_new);
            ui::row(ui, "App Data Directory", "Location where hasty stores its data", |ui| {
                if ui.button(tr("Open")).clicked() {
                    util::open_path(&Config::dir());
                }
                ui::path_label(ui, &Config::dir());
            });
            ui::row(ui, "Source Code", "View source code and contribute", |ui| {
                if ui.button(tr("View on GitHub")).clicked() {
                    update::open_url(SOURCE);
                }
            });
        });
        ui::card(ui, "Acknowledgments", |ui| {
            ui.add_space(10.0);
            ui.label(RichText::new("ggml").strong()); // no-tr
            ui::note(ui, "High-performance tensor library for on-device machine learning inference");
            ui.add_space(4.0);
            ui::wrapped(ui, tr("hasty's local speech-to-text is built on transcribe.cpp and ggml. Thanks to the amazing work by Georgi Gerganov and contributors."), false);
            ui.add_space(10.0);
            ui.label(RichText::new("Handy").strong()); // no-tr
            ui::wrapped(ui, tr("hasty is a small clone of Handy by CJ Pais: its model list, grades and wording come from there."), false);
            ui.add_space(10.0);
        });
        if check {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(update::check());
            });
            self.update = Check::Running(rx);
        }
    }
}

fn sound_name(t: &str) -> String {
    match t {
        "marimba" => "Marimba".into(), // no-tr
        "pop" => "Pop".into(),         // no-tr
        _ => tr("Custom"),
    }
}
