//! Experimental: hasty's own features, kept out of the pages Handy has. In
//! the sidebar while Experimental Features is on (Advanced).

use eframe::egui::{self, RichText};

use super::advanced::word_chips;
use super::ui::{self, tr, trf, CTRL_W, DANGER};
use super::App;
use crate::catalog;

impl App {
    pub(super) fn page_experimental(&mut self, ui: &mut egui::Ui) {
        ui::card(ui, "", |ui| {
            self.hotkey(ui, "translate", "Translate Shortcut", "Optional: Records like the transcribe shortcut, then pastes what you said in English.");
            ui::row(ui, "Translation Model", "The model the translate shortcut uses. Default is the model you dictate with.", |ui| self.translate_model_combo(ui));
        });
        let t = &mut self.cfg.transcription;
        ui::card(ui, "Transcription", |ui| {
            ui::row(ui, "VAD Threshold", "Higher ignores more background noise.", |ui| {
                let default = crate::config::Config::default().transcription.vad_threshold;
                ui::slider(ui, &mut t.vad_threshold, 0.05..=0.95, 0.01, Some(default), |v| format!("{v:.2}"));
            });
            ui::row_wide(ui, "Extra Filler Words", "Removed along with the built-in ones (uh, um, hmm…).", |ui| {
                word_chips(ui, &mut t.custom_filler_words, &mut self.filler_input, "fillers");
            });
        });
        self.import_card(ui);
    }

    /// Handy's settings and history, for who comes from it.
    fn import_card(&mut self, ui: &mut egui::Ui) {
        if let Some(r) = self.handy_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.handy_rx, self.handy_done) = (None, Some(r));
        }
        let Some(from) = self.handy.clone() else { return };
        ui::card(ui, "", |ui| {
            let mut go = false;
            ui::row(ui, "Import from Handy", "", |ui| {
                if self.handy_rx.is_some() {
                    ui.add(egui::Spinner::new());
                } else {
                    go = ui::confirmed(ui, &mut self.confirm_delete, "\u{0}handy", "Import");
                }
            });
            if go {
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = tx.send(crate::from_handy::import(&from));
                    ctx.request_repaint();
                });
                (self.handy_rx, self.handy_done) = (Some(rx), None);
            }
            match &self.handy_done {
                None => {
                    ui::note(ui, "Replaces the settings with Handy's and adds its prompts, API keys and history.");
                    ui::note(ui, "The old ones, with your prompts and API keys, are kept in config.toml.bak.");
                }
                Some(Err(e)) => {
                    ui::wrapped(ui, RichText::new(e).small().color(ui::ink(ui, DANGER)), true);
                }
                Some(Ok(d)) => {
                    ui::note(ui, trf("Imported, with {{n}} dictations. Now quit Handy and turn off its launch on startup: both take the same shortcuts.", &[("n", &d.dictations.to_string())]));
                    if !d.left.is_empty() {
                        ui::note(ui, trf("Not here, so left as it was: {{list}}", &[("list", &d.left.join(", "))]));
                    }
                    if let Some(e) = &d.history_error {
                        ui::wrapped(ui, RichText::new(e).small().color(ui::ink(ui, DANGER)), true);
                    }
                }
            }
            ui.add_space(8.0);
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
        let r = ui::combo("translate_model").selected_text(&shown).width(CTRL_W).show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), tr("Default"));
            for e in self.catalog.iter().filter(|e| e.caps.translate && e.installed()) {
                if ui.selectable_label(e.is_selected(value), &e.name).clicked() {
                    *value = e.config_value();
                }
            }
        });
        ui::named(&r.response, &shown);
    }
}
