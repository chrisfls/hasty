//! Experimental: hasty's own features, kept out of the pages Handy has. In
//! the sidebar while Experimental Features is on (Advanced).

use eframe::egui;

use super::advanced::word_chips;
use super::ui::{self, tr, CTRL_W};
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
