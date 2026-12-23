//! Models: Handy's catalog graded for your languages, with download, use
//! and delete, plus .gguf files dropped into the models folder.

use std::path::Path;
use std::time::Duration;

use eframe::egui::{self, vec2, Align, Align2, Color32, CornerRadius, FontId, RichText, Sense, Stroke};

use super::general::lang_label;
use super::icons;
use super::ui::{self, tr, trf, Weight, ACCENT, DANGER, GOOD};
use super::App;
use crate::catalog::{self, Entry};

/// Models shown under "For your languages" before "Show more".
const FIRST_FITS: usize = 5;

const GRADES: [(&str, &str, Color32); 5] = [
    ("A", "Very few mistakes: your words usually come out as you said them", Color32::from_rgb(56, 168, 96)),
    ("B", "Some mistakes: expect to fix a word here and there", Color32::from_rgb(132, 176, 52)),
    ("C", "Frequent mistakes: some details may get lost", Color32::from_rgb(214, 160, 30)),
    ("D", "Many mistakes: expect to check and correct what it types", Color32::from_rgb(232, 118, 40)),
    ("F", "Often unclear: much of what you say may come out wrong", Color32::from_rgb(222, 70, 70)),
];

const SPEED_NAMES: [&str; 5] = ["Very slow", "Slow", "Moderate", "Fast", "Very fast"];
const SPEED_WORDS: [&str; 5] = [
    "Very slow, words appear after a long wait",
    "Slow, words appear after a wait",
    "Moderate, words appear after a short wait",
    "Fast, words appear almost right away",
    "Very fast, words appear right away",
];
const SPEED_WORDS_PREVIEW: [&str; 5] = [
    "Very slow, with a live preview while you talk",
    "Slow, with a live preview while you talk",
    "Moderate, with a live preview while you talk",
    "Fast, with a live preview while you talk",
    "Very fast, with a live preview while you talk",
];

/// Sort key of a grade: A+ best, F worst.
fn grade_rank(g: &str) -> usize {
    let letter = GRADES.iter().position(|(l, ..)| g.starts_with(l)).unwrap_or(4);
    letter * 3 + if g.ends_with('+') { 0 } else if g.ends_with('-') { 2 } else { 1 }
}

fn grade_color(g: &str) -> Color32 {
    GRADES.iter().find(|(l, ..)| g.starts_with(l)).map(|(.., c)| *c).unwrap_or(Color32::GRAY)
}

/// The grade a model gets for each language: Some(grade), or "?" when
/// unmeasured, or "—" when it does not hear the language.
fn grades(e: &Entry, langs: &[String]) -> Vec<(String, String)> {
    langs
        .iter()
        .map(|l| {
            let g = if e.speaks(l).is_none() { "—".to_string() } else { e.grade(l).unwrap_or_else(|| "?".into()) }; // no-tr
            (l.clone(), g)
        })
        .collect()
}

/// The worst of the grades, as the overall badge.
fn overall(gs: &[(String, String)]) -> String {
    if gs.iter().any(|(_, g)| g == "—") { // no-tr
        return "—".into(); // no-tr
    }
    gs.iter().map(|(_, g)| g.clone()).filter(|g| g != "?").max_by_key(|g| grade_rank(g)).unwrap_or_else(|| "?".into())
}

/// What a click on a model row asks for.
enum Act {
    Download(Entry),
    Cancel(String),
    Use(String),
    AskDelete(String),
    Delete(Option<Entry>, String),
    KeepIt,
}

/// What a row needs to know beyond its entry.
struct RowState<'a> {
    langs: &'a [String],
    cpu: bool,
    model: &'a str,
    roles: Vec<&'static str>,
    /// (fraction, verifying, switches after)
    download: Option<(f32, bool, bool)>,
    confirm: bool,
}

impl App {
    /// Collects finished downloads; switches to the ones marked "and use".
    pub(super) fn pump_downloads(&mut self, ctx: &egui::Context) {
        if self.downloads.is_empty() {
            return;
        }
        let mut done = Vec::new();
        for (id, d) in &self.downloads {
            match d.status() {
                catalog::Status::Done => done.push((id.clone(), None)),
                catalog::Status::Failed(e) => done.push((id.clone(), Some(e))),
                _ => {}
            }
        }
        for (id, err) in done {
            self.downloads.remove(&id);
            let use_it = self.use_after.remove(&id);
            match err {
                Some(e) => self.error = trf("Download failed: {{error}}", &[("error", &e)]),
                None if use_it => {
                    if let Some(e) = self.catalog().iter().find(|e| e.id == id) {
                        self.cfg.engine.model = e.config_value();
                    }
                }
                None => {}
            }
            self.picks = None;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    /// Your spoken languages, or the transcription language, or English.
    pub(super) fn grading_languages(&self) -> Vec<String> {
        let t = &self.cfg.transcription;
        if !t.spoken_languages.is_empty() {
            t.spoken_languages.clone()
        } else if t.language != "auto" && !t.language.is_empty() {
            vec![t.language.clone()]
        } else {
            vec!["en".into()]
        }
    }

    pub(super) fn picks(&mut self) -> Vec<catalog::Pick> {
        let langs = self.grading_languages();
        if self.picks.as_ref().is_none_or(|(l, _)| *l != langs) {
            self.picks = Some((langs.clone(), catalog::recommend(&langs)));
        }
        self.picks.as_ref().map(|(_, p)| p.clone()).unwrap_or_default()
    }

    pub(super) fn page_models(&mut self, ui: &mut egui::Ui) {
        self.catalog();
        let langs = self.grading_languages();
        let picks = self.picks();
        let cpu = self.cfg.engine.accelerator == "cpu";

        // Search, languages and rescan. The buttons go first, from the end of the
        // line, so the search box takes what is left in any language.
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), ui::trail(Align::Center), |ui| {
            let rescan = ui::button(ui, true, icons::REFRESH, "Rescan", false);
            if rescan.on_hover_text(tr("Rescan for models added to the models folder or Hugging Face cache outside hasty")).clicked() {
                self.clear_catalog_caches();
                self.catalog();
            }
            let names: Vec<String> = langs.iter().map(|l| lang_label(l)).collect();
            let b = egui::Button::new(tr("Change languages")).selected(self.edit_langs).min_size(vec2(130.0, 32.0));
            if ui.add(b).on_hover_text(names.join(", ")).clicked() {
                self.edit_langs = !self.edit_langs;
            }
            let w = ui.available_width().max(120.0);
            let r = ui.add_sized([w, 32.0], egui::TextEdit::singleline(&mut self.model_search).hint_text(tr("Search models")).margin(vec2(10.0, 7.0)));
            ui::label(r, Some(tr("Search models")));
        });
        ui.add_space(10.0);
        if self.edit_langs {
            let rec = self.recommendable_languages();
            ui::card(ui, "", |ui| {
                ui::row_wide(ui, "Preferred Languages", "The languages you speak. hasty uses them to recommend models.", |ui| self.language_list(ui, &rec));
            });
        }

        let q = self.model_search.trim().to_lowercase();
        let hit = |e: &Entry| {
            q.is_empty()
                || e.name.to_lowercase().contains(&q)
                || e.family.to_lowercase().contains(&q)
                || e.description.to_lowercase().contains(&q)
                || e.languages.iter().any(|l| l.to_lowercase() == q || catalog::language_name(l).to_lowercase().contains(&q) || lang_label(l).to_lowercase().contains(&q))
        };
        let all = self.catalog.clone();
        let busy = |e: &Entry| self.downloads.contains_key(&e.id);
        let yours: Vec<&Entry> = all.iter().filter(|e| (e.installed() || busy(e)) && hit(e)).collect();
        let custom: Vec<String> = self.custom.iter().filter(|m| q.is_empty() || m.to_lowercase().contains(&q)).cloned().collect();
        let mut fits: Vec<&Entry> = all.iter().filter(|e| e.curated && !e.installed() && !busy(e) && hit(e)).collect();
        // Handy's picks first, in their order; then the rest by grade.
        let pick_pos = |e: &Entry| picks.iter().position(|p| p.id == e.id).unwrap_or(usize::MAX);
        let worst = |e: &Entry| grade_rank(&overall(&grades(e, &langs)).replace(['—', '?'], "F")); // no-tr
        fits.sort_by_key(|e| (pick_pos(e), worst(e)));
        let untested: Vec<&Entry> = all.iter().filter(|e| !e.curated && !e.installed() && !busy(e)).collect();
        let untested_hits: Vec<&Entry> = untested.iter().copied().filter(|e| !q.is_empty() && hit(e)).collect();

        let mut act = None;
        let row = |ui: &mut egui::Ui, e: &Entry, this: &App| -> Option<Act> {
            let roles = picks.iter().find(|p| p.id == e.id).map(|p| p.roles.clone()).unwrap_or_default();
            let download = this.downloads.get(&e.id).map(|d| {
                let frac = if d.total > 0 { d.received() as f32 / d.total as f32 } else { 0.0 };
                (frac.min(1.0), d.status() == catalog::Status::Verifying, this.use_after.contains(&e.id))
            });
            let st = RowState { langs: &langs, cpu, model: &this.cfg.engine.model, roles, download, confirm: this.confirm_delete.as_deref() == Some(&e.id) };
            model_row(ui, e, &st)
        };

        ui::section(ui, "On this computer");
        ui::panel_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if yours.is_empty() && custom.is_empty() {
                ui::note(ui, "No models yet. Pick one below: it downloads, then hasty uses it.");
            }
            for (i, e) in yours.iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                if let Some(a) = row(ui, e, self) {
                    act = Some(a);
                }
            }
            for (i, m) in custom.iter().enumerate() {
                if i > 0 || !yours.is_empty() {
                    ui.separator();
                }
                if let Some(a) = custom_row(ui, m, &self.cfg.engine.model, self.confirm_delete.as_deref() == Some(m)) {
                    act = Some(a);
                }
            }
        });
        ui.add_space(14.0);

        if !fits.is_empty() || q.is_empty() {
            ui::section(ui, "For your languages");
            let shown = if self.show_more || !q.is_empty() { fits.len() } else { fits.len().min(FIRST_FITS) };
            ui::panel_frame(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (i, e) in fits.iter().take(shown).enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    if let Some(a) = row(ui, e, self) {
                    act = Some(a);
                }
                }
                if fits.len() > FIRST_FITS && q.is_empty() {
                    ui.separator();
                    let label = if self.show_more { tr("Show fewer") } else { trf("Show {{count}} more", &[("count", &(fits.len() - FIRST_FITS).to_string())]) };
                    if ui.add(egui::Button::new(RichText::new(label).color(ui::ink(ui, ACCENT))).frame(false)).clicked() {
                        self.show_more = !self.show_more;
                    }
                }
            });
            ui.add_space(14.0);
        }

        if !untested_hits.is_empty() {
            ui::section(ui, "Untested");
            ui::note(ui, "Not tested with hasty. They may be slower or make more mistakes.");
            ui.add_space(4.0);
            ui::panel_frame(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (i, e) in untested_hits.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    if let Some(a) = row(ui, e, self) {
                    act = Some(a);
                }
                }
            });
            ui.add_space(14.0);
        } else if q.is_empty() && !untested.is_empty() {
            let n = untested.len().to_string();
            let text = if untested.len() == 1 {
                trf("{{count}} more model isn’t tuned for dictation. Search to find it.", &[("count", &n)])
            } else {
                trf("{{count}} more models aren’t tuned for dictation. Search to find one.", &[("count", &n)])
            };
            ui::note(ui, text);
            ui.add_space(10.0);
        }
        if !q.is_empty() && yours.is_empty() && custom.is_empty() && fits.is_empty() && untested_hits.is_empty() {
            ui.add_space(10.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(trf("Nothing matches “{{query}}”. Try a language, or a family like Whisper or Parakeet", &[("query", &self.model_search)])).weak());
            });
            ui.add_space(10.0);
        }
        legend(ui, cpu);

        match act {
            Some(Act::Download(e)) => {
                self.use_after.insert(e.id.clone());
                self.downloads.insert(e.id.clone(), catalog::Download::start(&e));
            }
            Some(Act::Cancel(id)) => {
                self.use_after.remove(&id);
                if let Some(d) = self.downloads.remove(&id) {
                    d.cancel();
                }
            }
            Some(Act::Use(v)) => self.cfg.engine.model = v,
            Some(Act::AskDelete(id)) => self.confirm_delete = Some(id),
            Some(Act::KeepIt) => self.confirm_delete = None,
            Some(Act::Delete(entry, path)) => {
                let r = match &entry {
                    Some(e) => catalog::delete(e),
                    None => std::fs::remove_file(&path).map_err(|e| e.to_string()),
                };
                if let Err(e) = r {
                    self.error = trf("Cannot delete: {{error}}", &[("error", &e)]);
                }
                self.confirm_delete = None;
                self.clear_catalog_caches();
            }
            None => {}
        }
    }
}

/// One catalog model: name, tags, grade, speed and size; the action on the right.
fn model_row(ui: &mut egui::Ui, e: &Entry, st: &RowState) -> Option<Act> {
    let mut act = None;
    let selected = e.installed() && e.is_selected(st.model);
    ui.horizontal(|ui| {
        ui.set_min_height(58.0);
        let right_w = 210.0;
        ui::column(ui, |ui| {
            ui.set_width((ui.available_width() - right_w).max(200.0));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(&e.name).medium().size(15.0));
                for r in &st.roles {
                    let label = match *r {
                        "best" => "Recommended",
                        "fast" => "Faster",
                        "accurate" => "More accurate",
                        _ => "From all models",
                    };
                    ui::chip(ui, label, ACCENT);
                }
                if selected {
                    ui::chip(ui, "Active", GOOD);
                }
                if e.caps.streaming {
                    ui::chip(ui, "Live preview", Color32::from_rgb(90, 140, 230))
                        .on_hover_text(tr("Shows your words in the Live overlay while you talk, then types them when you stop"));
                }
                if e.caps.translate {
                    ui::chip(ui, "Translates", Color32::from_rgb(124, 84, 196)).on_hover_text(tr("Can turn what you say into English text. Turn it on in settings"));
                }
            });
            if !e.description.is_empty() {
                ui::note(ui, e.description.clone());
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                grade_badge(ui, e, st.langs);
                speed_bars(ui, e, st.cpu);
                ui.label(RichText::new(catalog::human_size(e.size)).small().color(ui::weak(ui))).on_hover_text(tr("Size"));
            });
            ui.add_space(4.0);
        });
        ui.with_layout(ui::trail(Align::Center), |ui| {
            if let Some((frac, verifying, then_use)) = st.download {
                if ui::icon_button(ui, icons::CLOSE, trf("Stop downloading {{name}}", &[("name", &e.name)])).clicked() {
                    act = Some(Act::Cancel(e.id.clone()));
                }
                let pct = format!("{:.0}", frac * 100.0);
                let total = catalog::human_size(e.size);
                let text = if verifying {
                    tr("Verifying...")
                } else if then_use {
                    trf("{{percent}}% of {{total}}, then switches", &[("percent", &pct), ("total", &total)])
                } else {
                    trf("Downloading {{percent}}% of {{total}}", &[("percent", &pct), ("total", &total)])
                };
                ui.add(egui::ProgressBar::new(frac).desired_width(170.0).fill(ACCENT)).on_hover_text(text.clone());
                ui.add_space(-4.0);
                let _ = text;
            } else if st.confirm {
                let what = if selected {
                    trf("Delete {{name}}? hasty can’t transcribe until you pick another.", &[("name", &e.name)])
                } else {
                    trf("Delete {{name}}? It frees {{size}}.", &[("name", &e.name), ("size", &catalog::human_size(e.size))])
                };
                if ui.button(tr("Cancel")).clicked() {
                    act = Some(Act::KeepIt);
                }
                if ui.add(egui::Button::new(RichText::new(tr("Delete")).color(Color32::WHITE)).fill(ui::DANGER_FILL)).on_hover_text(what.clone()).clicked() {
                    act = Some(Act::Delete(Some(e.clone()), String::new()));
                }
                ui::wrapped(ui, RichText::new(what).small().color(ui::ink(ui, DANGER)), false);
            } else if e.installed() {
                if !e.in_hf_cache_only() && ui::icon_button(ui, icons::TRASH, trf("Delete {{name}}", &[("name", &e.name)])).clicked() {
                    act = Some(Act::AskDelete(e.id.clone()));
                }
                if !selected && ui.button(tr("Use")).clicked() {
                    act = Some(Act::Use(e.config_value()));
                }
            } else if ui::accent_button(ui, "Download and use").on_hover_text(catalog::human_size(e.size)).clicked() {
                act = Some(Act::Download(e.clone()));
            }
        });
    });
    // Show the download text under the bar, where there is room.
    if let Some((frac, verifying, then_use)) = st.download {
        ui.with_layout(ui::trail(Align::Min), |ui| {
            let pct = format!("{:.0}", frac * 100.0);
            let total = catalog::human_size(e.size);
            let text = if verifying {
                tr("Verifying...")
            } else if then_use {
                trf("{{percent}}% of {{total}}, then switches", &[("percent", &pct), ("total", &total)])
            } else {
                trf("Downloading {{percent}}% of {{total}}", &[("percent", &pct), ("total", &total)])
            };
            ui.label(RichText::new(text).small().color(ui::weak(ui)));
        });
    }
    act
}

/// A .gguf from the models folder: not graded, but usable and deletable.
fn custom_row(ui: &mut egui::Ui, path: &str, model: &str, confirm: bool) -> Option<Act> {
    let mut act = None;
    let selected = model == path || Path::new(model).file_name() == Path::new(path).file_name();
    ui.horizontal(|ui| {
        ui.set_min_height(48.0);
        ui::column(ui, |ui| {
            ui.set_width((ui.available_width() - 210.0).max(200.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(ui::short_model(path)).medium().size(15.0));
                ui::chip(ui, "Custom", Color32::from_rgb(150, 150, 160));
                if selected {
                    ui::chip(ui, "Active", GOOD);
                }
            });
            ui::note(ui, "Added from your models folder. Not graded.");
        });
        ui.with_layout(ui::trail(Align::Center), |ui| {
            let name = ui::short_model(path);
            if confirm {
                if ui.button(tr("Cancel")).clicked() {
                    act = Some(Act::KeepIt);
                }
                if ui.add(egui::Button::new(RichText::new(tr("Delete")).color(Color32::WHITE)).fill(ui::DANGER_FILL)).clicked() {
                    act = Some(Act::Delete(None, path.to_string()));
                }
            } else {
                if Path::new(path).is_absolute() && ui::icon_button(ui, icons::TRASH, trf("Delete {{name}}", &[("name", &name)])).clicked() {
                    act = Some(Act::AskDelete(path.to_string()));
                }
                if !selected && ui.button(tr("Use")).clicked() {
                    act = Some(Act::Use(path.to_string()));
                }
            }
        });
    });
    act
}

/// The overall grade in a coloured square; hovering lists each language.
pub(super) fn grade_badge(ui: &mut egui::Ui, e: &Entry, langs: &[String]) {
    let gs = grades(e, langs);
    let all = overall(&gs);
    let color = if all == "?" || all == "—" { ui::weak(ui) } else { grade_color(&all) }; // no-tr
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 20.0), Sense::hover());
    ui.painter().rect(rect, 5.0, color.gamma_multiply(0.16), Stroke::new(1.0, color.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, &all, FontId::new(12.5, ui::medium()), ui::ink(ui, color));
    resp.on_hover_ui(|ui| {
        ui.set_max_width(320.0);
        ui.label(RichText::new(trf("Accuracy in your languages: {{grade}}", &[("grade", &all)])).medium());
        for (l, g) in &gs {
            let name = lang_label(l);
            let line = match g.as_str() {
                "—" => trf("This model doesn't understand {{language}}, so it can't type it", &[("language", &name)]), // no-tr
                "?" => trf("This model understands {{language}}, but we haven't measured how well yet", &[("language", &name)]),
                g => {
                    let meaning = GRADES.iter().find(|(x, ..)| g.starts_with(x)).map(|(_, m, _)| tr(m)).unwrap_or_default();
                    format!("{} — {meaning}", trf("{{language}} accuracy: {{grade}}", &[("language", &name), ("grade", g)]))
                }
            };
            ui.label(line);
        }
    });
}

/// Four bars, as many lit as Handy's speed bands the model beats.
pub(super) fn speed_bars(ui: &mut egui::Ui, e: &Entry, cpu: bool) {
    let secs = e.wait_secs(cpu);
    let level = secs.map(catalog::speed_level);
    let (rect, resp) = ui.allocate_exact_size(vec2(4.0 * 7.0, 16.0), Sense::hover());
    let off = if ui.visuals().dark_mode { Color32::from_gray(70) } else { Color32::from_gray(210) };
    for i in 0..catalog::SPEED_STEPS {
        let h = 6.0 + i as f32 * 3.0;
        let x = if ui::rtl() { rect.right() - 5.0 - i as f32 * 7.0 } else { rect.left() + i as f32 * 7.0 };
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.bottom() - h), vec2(5.0, h));
        let lit = level.is_some_and(|l| i < l);
        ui.painter().rect_filled(r, CornerRadius::same(1), if lit { ACCENT } else { off });
    }
    resp.on_hover_ui(|ui| match (level, secs) {
        (Some(l), Some(s)) => {
            ui.label(RichText::new(trf("Speed: {{speed}}", &[("speed", &tr(SPEED_NAMES[l]))])).medium());
            let words = if e.caps.streaming { SPEED_WORDS_PREVIEW[l] } else { SPEED_WORDS[l] };
            ui.label(format!("{} ({:.1} s)", tr(words), s));
        }
        _ => {
            ui.label(tr("Speed not measured yet"));
        }
    });
}

/// "How models are graded", folded by default.
fn legend(ui: &mut egui::Ui, cpu: bool) {
    egui::CollapsingHeader::new(RichText::new(tr("How models are graded")).color(ui::weak(ui))).id_salt("legend").show(ui, |ui| {
        ui::panel_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr("Accuracy")).medium());
            ui::note(ui, "For each of your languages: how many words a model got wrong in our test recordings.");
            let ranges = [
                trf("under {{max}}%", &[("max", "5")]),
                trf("{{min}} to {{max}}%", &[("min", "5"), ("max", "10")]),
                trf("{{min}} to {{max}}%", &[("min", "10"), ("max", "20")]),
                trf("{{min}} to {{max}}%", &[("min", "20"), ("max", "30")]),
                trf("{{min}}% or more", &[("min", "30")]),
            ];
            egui::Grid::new("grades").num_columns(3).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                for ((l, meaning, c), range) in GRADES.iter().zip(ranges) {
                    ui.label(RichText::new(*l).medium().color(ui::ink(ui, *c)));
                    ui.label(RichText::new(range).small().color(ui::weak(ui)));
                    ui.label(RichText::new(tr(meaning)).small());
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            ui.label(RichText::new(tr("Speed")).medium());
            ui::note(
                ui,
                if cpu {
                    "How long 30 seconds of speech takes to type out on our test laptop’s processor. This computer may differ."
                } else {
                    "How long 30 seconds of speech takes to type out on our test laptop’s graphics chip. This computer may differ."
                },
            );
            let c = catalog::SPEED_CUTOFFS;
            let f = |x: f64| format!("{x}");
            let ranges = [
                trf("{{min}} s or more", &[("min", &f(c[3]))]),
                trf("{{min}} to {{max}} s", &[("min", &f(c[2])), ("max", &f(c[3]))]),
                trf("{{min}} to {{max}} s", &[("min", &f(c[1])), ("max", &f(c[2]))]),
                trf("{{min}} to {{max}} s", &[("min", &f(c[0])), ("max", &f(c[1]))]),
                trf("under {{max}} s", &[("max", &f(c[0]))]),
            ];
            egui::Grid::new("speeds").num_columns(2).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                for (name, range) in SPEED_NAMES.iter().zip(ranges).rev() {
                    ui.label(RichText::new(tr(name)).medium());
                    ui.label(RichText::new(range).small().color(ui::weak(ui)));
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            ui::note(ui, "? hasn’t been measured yet. — doesn’t hear that language.");
        });
    });
}
