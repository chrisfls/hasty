//! Models: Handy's catalog graded for your languages, with download, use
//! and delete, plus .gguf files dropped into the models folder.

use std::path::Path;
use std::time::Duration;

use eframe::egui::{self, vec2, Align, Align2, Color32, CornerRadius, FontId, RichText, Sense, Stroke};

use super::general::lang_label;
use super::history::clock;
use super::icons;
use super::ui::{self, tr, trf, Weight, ACCENT};
use super::App;
use crate::catalog::{self, Entry};
use crate::config::{model_file, models_dir};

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

/// Models on this computer shown before "Show more", as in Handy.
const FIRST_YOURS: usize = 5;
const ROW_H: f32 = 52.0;
const MARK_W: f32 = 30.0;
const SPEED_W: f32 = 48.0;
const SIZE_W: f32 = 62.0;
const SLOT_W: f32 = 30.0;
/// Past this many languages one grade stands for them all, as in Handy.
const MAX_GRADES: usize = 5;

fn grade_w(langs: usize) -> f32 {
    if langs > 3 { 32.0 } else { 38.0 }
}

/// A model in the table: one of the catalog, or a .gguf of your own.
enum Model<'a> {
    Known(&'a Entry),
    Custom(&'a str),
}

impl Model<'_> {
    fn id(&self) -> &str {
        match self {
            Model::Known(e) => &e.id,
            Model::Custom(path) => path,
        }
    }

    fn name(&self) -> String {
        match self {
            Model::Known(e) => e.name.clone(),
            Model::Custom(path) => ui::short_model(path),
        }
    }

    fn installed(&self) -> bool {
        match self {
            Model::Known(e) => e.installed(),
            Model::Custom(_) => true,
        }
    }

    fn selected(&self, model: &str) -> bool {
        match self {
            Model::Known(e) => e.installed() && e.is_selected(model),
            Model::Custom(path) => model == *path || Path::new(model).file_name() == Path::new(path).file_name(),
        }
    }

    fn deletable(&self) -> bool {
        match self {
            Model::Known(e) => e.installed() && !e.in_hf_cache_only(),
            Model::Custom(path) => model_file(path).parent() == Some(&models_dir()),
        }
    }

    fn size(&self) -> u64 {
        match self {
            Model::Known(e) => e.size,
            Model::Custom(path) => std::fs::metadata(model_file(path)).map(|m| m.len()).unwrap_or(0),
        }
    }
}

/// What a row needs to know beyond its model.
struct RowState<'a> {
    langs: &'a [String],
    cpu: bool,
    model: &'a str,
    role: Option<&'static str>,
    /// (fraction, verifying, switches after, seconds left)
    download: Option<(f32, bool, bool, Option<f32>)>,
    confirm: bool,
    debug: bool,
}

impl App {
    /// Collects finished downloads; switches to the ones marked "and use".
    pub(super) fn pump_downloads(&mut self, ctx: &egui::Context) {
        // A preview drops every change when it ends, so they wait for that.
        if self.downloads.is_empty() || self.welcome_previewing() {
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
                Some(e) => {
                    self.error = trf("Download failed: {{error}}", &[("error", &e)]);
                    self.failed.insert(id, e);
                }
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

    /// Starts a model's download, and switches to the model once done when
    /// `then_use`.
    pub(super) fn download(&mut self, e: &Entry, then_use: bool) {
        self.failed.remove(&e.id);
        if then_use {
            self.use_after.insert(e.id.clone());
        }
        self.downloads.entry(e.id.clone()).or_insert_with(|| catalog::Download::start(e));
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

        // The buttons go first, from the end of the line, so the search box
        // takes what is left in any language.
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), ui::trail(Align::Center), |ui| {
            let names: Vec<String> = langs.iter().map(|l| lang_label(l)).collect();
            let b = egui::Button::new(tr("Change languages")).selected(self.edit_langs).min_size(vec2(130.0, 32.0));
            if ui.add(b).on_hover_text(names.join(", ")).clicked() {
                self.edit_langs = !self.edit_langs;
            }
            filter(ui, &mut self.only_translate, icons::LANGUAGES, "Translates", TRANSLATES);
            filter(ui, &mut self.only_live, icons::LIVE, "Live preview", LIVE);
            let w = ui.available_width().max(120.0);
            let edit = egui::TextEdit::singleline(&mut self.model_search).hint_text(tr("Search models")).margin(egui::Margin { left: 32, right: 10, top: 7, bottom: 7 });
            let r = ui.add_sized([w, 32.0], edit);
            let at = if ui::rtl() { r.rect.right_center() - vec2(17.0, 0.0) } else { r.rect.left_center() + vec2(17.0, 0.0) };
            ui::paint_icon(ui, at, 15.0, icons::SEARCH, ui::weak(ui));
            // What you type anywhere on the page goes into it, as in Handy.
            if ui.memory(|m| m.focused().is_none()) {
                let typed: String = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None }).collect());
                if !typed.trim().is_empty() {
                    self.model_search.push_str(&typed);
                    r.request_focus();
                    let end = egui::text::CCursorRange::one(egui::text::CCursor::new(self.model_search.chars().count()));
                    if let Some(mut s) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                        s.cursor.set_char_range(Some(end));
                        s.store(ui.ctx(), r.id);
                    }
                }
            }
            ui::label(r, Some(tr("Search models")));
        });
        ui.add_space(10.0);
        if self.edit_langs {
            let rec = self.recommendable_languages();
            ui::card(ui, "", |ui| {
                ui::row_wide(ui, "Preferred Languages", "The languages you speak. hasty uses them to recommend models.", |ui| self.language_list(ui, &rec));
            });
        }

        // Every word has to match something, as in Handy.
        let q = self.model_search.trim().to_lowercase();
        let (live, translate) = (self.only_live, self.only_translate);
        let (live_word, translate_word) = (tr("Live preview"), tr("Translates"));
        // Each word, with the languages it names in any language.
        let all = self.catalog.clone();
        let spoken: std::collections::BTreeSet<&String> = all.iter().flat_map(|e| &e.languages).collect();
        let words: Vec<(&str, Vec<&String>)> = q.split_whitespace().map(|w| (w, spoken.iter().copied().filter(|l| catalog::language_match(l, &lang_label(l), w).is_some()).collect())).collect();
        let hit = |e: &Entry| {
            if (live && !e.caps.streaming) || (translate && !e.caps.translate) {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            let mut hay = format!("{} {} {} {} {}", e.name, e.family, e.description, e.id, e.id.replace(['-', '.'], " ")); // no-tr
            hay.push(' ');
            for (has, word) in [(e.caps.streaming, &live_word), (e.caps.translate, &translate_word)] {
                if has {
                    hay += word;
                }
            }
            let hay = hay.to_lowercase();
            words.iter().all(|(w, named)| hay.contains(w) || e.languages.iter().any(|l| named.contains(&l)))
        };
        let searching = !q.is_empty() || live || translate;

        let pick_pos = |e: &Entry| picks.iter().position(|p| p.id == e.id).unwrap_or(usize::MAX);
        let worst = |e: &Entry| grade_rank(&overall(&grades(e, &langs)).replace(['—', '?'], "F")); // no-tr
        let missing = |e: &Entry| langs.iter().filter(|l| e.speaks(l).is_none()).count();
        // Handy's picks first, in their order; then the rest by what they
        // miss and by grade.
        let rank = |e: &Entry| (pick_pos(e), missing(e), worst(e));
        // A download stays where it was pressed until it is done.
        let (mut yours, mut rest): (Vec<&Entry>, Vec<&Entry>) = all.iter().filter(|e| hit(e)).partition(|e| e.installed());
        yours.sort_by_key(|e| (!e.is_selected(&self.cfg.engine.model), rank(e)));
        rest.sort_by_key(|e| rank(e));
        let (curated, untested): (Vec<&Entry>, Vec<&Entry>) = rest.into_iter().partition(|e| e.curated);
        let (partial, fits): (Vec<&Entry>, Vec<&Entry>) = curated.into_iter().partition(|e| missing(e) > 0);
        let custom = self.custom.iter().filter(|m| !live && !translate && q.split_whitespace().all(|w| m.to_lowercase().contains(w)));

        let mut yours: Vec<Model> = yours.into_iter().map(Model::Known).chain(custom.map(|m| Model::Custom(m))).collect();
        // The one in use comes first, whichever kind it is.
        yours.sort_by_key(|m| !m.selected(&self.cfg.engine.model));
        fn known(v: Vec<&Entry>) -> Vec<Model<'_>> {
            v.into_iter().map(Model::Known).collect()
        }
        let hidden = untested.len();
        let sections = [
            ("On this computer", yours),
            ("For your languages", known(fits)),
            ("Missing a language", known(partial)),
            ("Untested", if q.is_empty() { Vec::new() } else { known(untested) }),
        ];

        let mut act = None;
        let mut rescan = false;
        let nothing = sections.iter().all(|(_, rows)| rows.is_empty());
        ui::panel_frame(ui).inner_margin(egui::Margin::symmetric(0, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut first = true;
            for (title, rows) in &sections {
                let yours = *title == "On this computer"; // no-tr
                // "On this computer" always shows; a search hides what is empty.
                if rows.is_empty() && (searching || !yours) {
                    continue;
                }
                if !first {
                    ui.add_space(6.0);
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, ui::p(ui).stroke));
                    ui.add_space(4.0);
                }
                rescan |= heads(ui, title, if first { &langs } else { &[] }, first, yours && !searching);
                first = false;
                if yours && rows.is_empty() {
                    inset_note(ui, tr("No models yet. Pick one below: it downloads, then hasty uses it."));
                }
                if *title == "Untested" {
                    inset_note(ui, tr("Not tested with hasty. They may be slower or make more mistakes."));
                }
                let folded = yours && !searching && !self.show_more && rows.len() > FIRST_YOURS;
                for m in rows.iter().take(if folded { FIRST_YOURS } else { rows.len() }) {
                    let download = self.downloads.get(m.id()).map(|d| {
                        let frac = if d.total > 0 { d.received() as f32 / d.total as f32 } else { 0.0 };
                        (frac.min(1.0), d.status() == catalog::Status::Verifying, self.use_after.contains(m.id()), d.left())
                    });
                    let role = picks.iter().find(|p| p.id == m.id()).and_then(|p| p.roles.first().copied());
                    let st = RowState {
                        langs: &langs,
                        cpu,
                        model: &self.cfg.engine.model,
                        role,
                        download,
                        confirm: self.confirm_delete.as_deref() == Some(m.id()),
                        debug: self.cfg.app.debug_mode,
                    };
                    act = model_row(ui, m, &st).or(act.take());
                }
                if yours && !searching && rows.len() > FIRST_YOURS {
                    let label = if self.show_more { tr("Show fewer") } else { trf("Show {{count}} more", &[("count", &(rows.len() - FIRST_YOURS).to_string())]) };
                    ui.horizontal(|ui| {
                        ui.add_space(12.0 + MARK_W);
                        if ui.add(egui::Button::new(RichText::new(label).medium().color(ui::weak(ui))).frame(false)).clicked() {
                            self.show_more = !self.show_more;
                        }
                    });
                }
            }
            if nothing && searching {
                ui.add_space(24.0);
                let text = if q.is_empty() {
                    tr("No models match these filters")
                } else {
                    trf("Nothing matches “{{query}}”. Try a language, or a family like Whisper or Parakeet", &[("query", self.model_search.trim())])
                };
                ui.vertical_centered(|ui| ui.label(RichText::new(text).color(ui::weak(ui))));
                ui.add_space(24.0);
            }
            if !searching && hidden > 0 {
                let r = ui.available_rect_before_wrap();
                ui.painter().hline(r.x_range(), r.top() + 6.0, Stroke::new(1.0, ui::p(ui).stroke));
                ui.add_space(14.0);
                let n = hidden.to_string();
                inset_note(
                    ui,
                    if hidden == 1 {
                        trf("{{count}} more model isn’t tuned for dictation. Search to find it.", &[("count", &n)])
                    } else {
                        trf("{{count}} more models aren’t tuned for dictation. Search to find one.", &[("count", &n)])
                    },
                );
            }
        });
        ui.add_space(12.0);
        legend(ui, cpu);
        if rescan {
            self.clear_catalog_caches();
        }

        match act {
            Some(Act::Download(e)) => {
                self.download(&e, true);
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
                    None => std::fs::remove_file(model_file(&path)).map_err(|e| e.to_string()),
                };
                if let Err(e) = r {
                    self.error = trf("Cannot delete: {{error}}", &[("error", &e)]);
                }
                self.confirm_delete = None;
                self.clear_catalog_caches();
                // Handy's copy is still there, under another name.
                if let Some(e) = entry.filter(|e| e.installed() && e.is_selected(&self.cfg.engine.model)) {
                    self.cfg.engine.model = e.config_value();
                }
            }
            None => {}
        }
    }
}

const LIVE: &str = "Shows your words in the Live overlay while you talk, then types them when you stop";
const TRANSLATES: &str = "Can turn what you say into English text. Turn it on in settings";

/// A toggle beside the search that keeps only the models that can.
fn filter(ui: &mut egui::Ui, on: &mut bool, icon: icons::Icon, name: &str, tip: &str) {
    let text = tr(name);
    let pl = ui::p(ui);
    let color = if *on { pl.text } else { pl.weak };
    let galley = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(13.0), color);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 36.0, 32.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, &text));
    if *on || resp.hovered() {
        ui.painter().rect_filled(rect, 7.0, if *on { pl.stroke } else { ui.visuals().widgets.hovered.bg_fill });
    }
    let [i, t] = if ui::rtl() {
        [rect.right_center() - vec2(16.0, 0.0), rect.left_center() + vec2(8.0, -galley.size().y / 2.0)]
    } else {
        [rect.left_center() + vec2(16.0, 0.0), rect.left_center() + vec2(28.0, -galley.size().y / 2.0)]
    };
    ui::paint_icon(ui, i, 14.0, icon, color);
    ui.painter().galley(t, galley, color);
    ui::focus_ring(ui, &resp, rect, 7.0);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr(tip)).clicked() {
        *on = !*on;
    }
}

fn inset_note(ui: &mut egui::Ui, text: String) {
    ui.horizontal(|ui| {
        ui.add_space(12.0 + MARK_W);
        ui.add(egui::Label::new(RichText::new(text).small().color(ui::weak(ui))).wrap());
    });
    ui.add_space(6.0);
}

/// Hands out the cells of a row from its end, mirrored for right-to-left.
struct Cells {
    row: egui::Rect,
    used: f32,
}

impl Cells {
    fn new(row: egui::Rect) -> Self {
        Cells { row, used: 12.0 }
    }

    fn next(&mut self, w: f32) -> egui::Rect {
        let right = self.row.right() - self.used;
        self.used += w;
        self.mirror(egui::Rect::from_min_max(egui::pos2(right - w, self.row.top()), egui::pos2(right, self.row.bottom())))
    }

    /// What is left after the mark at the start.
    fn rest(&self) -> egui::Rect {
        let left = self.row.left() + 12.0 + MARK_W;
        self.mirror(egui::Rect::from_min_max(egui::pos2(left, self.row.top()), egui::pos2(self.row.right() - self.used, self.row.bottom())))
    }

    fn mark(&self) -> egui::Rect {
        let min = self.row.min + vec2(12.0, 0.0);
        self.mirror(egui::Rect::from_min_size(min, vec2(MARK_W - 8.0, self.row.height())))
    }

    fn mirror(&self, r: egui::Rect) -> egui::Rect {
        if !ui::rtl() {
            return r;
        }
        let flip = |x: f32| self.row.left() + self.row.right() - x;
        egui::Rect::from_min_max(egui::pos2(flip(r.right()), r.top()), egui::pos2(flip(r.left()), r.bottom()))
    }
}

/// A section's name and, over the first one, the column heads. True when
/// "Rescan" was pressed.
fn heads(ui: &mut egui::Ui, title: &str, langs: &[String], columns: bool, rescan: bool) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let mut cells = Cells::new(row);
    let c = ui::weak(ui);
    if columns {
        let head = |r: egui::Rect, text: String, tip: String| {
            // Smaller where a language's word is longer than the column.
            let line = |size| ui.painter().layout_no_wrap(text.clone(), FontId::new(size, ui::medium()), c);
            let g = line(10.5);
            let g = if g.size().x > r.width() { line((10.5 * r.width() / g.size().x).max(6.5)) } else { g };
            ui.painter().galley(r.center() - g.size() / 2.0, g, c);
            ui.interact(r, ui.scope_id().with(("head", &tip)), Sense::hover()).on_hover_text(tip);
        };
        cells.next(SLOT_W);
        head(cells.next(SIZE_W), tr("Size").to_uppercase(), tr("Size"));
        head(cells.next(SPEED_W), tr("Speed").to_uppercase(), tr("Speed"));
        if langs.len() > MAX_GRADES {
            head(cells.next(46.0), tr("All").to_uppercase(), tr("Accuracy"));
        } else {
            for l in langs.iter().rev() {
                head(cells.next(grade_w(langs.len())), l.to_uppercase(), lang_label(l));
            }
        }
    }
    let mut pressed = false;
    let rest = cells.rest().translate(vec2(if ui::rtl() { MARK_W - 6.0 } else { 6.0 - MARK_W }, 0.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rest).layout(if ui::rtl() { egui::Layout::right_to_left(Align::Center) } else { egui::Layout::left_to_right(Align::Center) }), |ui| {
        ui.add(egui::Label::new(RichText::new(tr(title).to_uppercase()).small().medium().color(c)).selectable(false));
        if rescan {
            let tip = tr("Rescan for models added to the models folder or Hugging Face cache outside hasty");
            pressed = ui::icon_button(ui, icons::REFRESH, tip).clicked();
        }
    });
    pressed
}

/// One model: a mark, its name and line, then a column for each language,
/// its speed, its size and the button that deletes or stops it. Pressing the
/// row uses the model, after downloading it if needed.
fn model_row(ui: &mut egui::Ui, m: &Model, st: &RowState) -> Option<Act> {
    let mut act = None;
    let (name, selected, installed) = (m.name(), m.selected(st.model), m.installed());
    let pl = ui::p(ui);
    let idle = !selected && !st.confirm && st.download.is_none();
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), if idle { Sense::click() } else { Sense::hover() });
    if !ui.is_rect_visible(row) {
        return None;
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, spoken_row(m, st, &name)));
    let hovered = ui.rect_contains_pointer(row);
    if selected || st.confirm || (idle && (hovered || resp.has_focus())) {
        let fill = if selected { pl.stroke.gamma_multiply(0.6) } else { pl.stroke.gamma_multiply(0.35) };
        ui.painter().rect_filled(row.shrink2(vec2(5.0, 0.0)), 8.0, fill);
    }
    ui::focus_ring(ui, &resp, row.shrink2(vec2(5.0, 1.0)), 8.0);
    if resp.clicked() {
        act = Some(match m {
            Model::Known(e) if !installed => Act::Download((*e).clone()),
            Model::Known(e) => Act::Use(e.config_value()),
            Model::Custom(path) => Act::Use(path.to_string()),
        });
    }
    if idle {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if installed { tr("Use") } else { tr("Download and use") });
    }

    let mut cells = Cells::new(row);
    let at = cells.mark().center();
    let painter = ui.painter().clone();
    if let Some((frac, checking, ..)) = st.download {
        ring(&painter, at, if checking { 1.0 } else { frac }, pl.stroke);
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    } else if installed {
        painter.circle_stroke(at, 8.0, Stroke::new(1.5, if selected { ACCENT } else { pl.weak }));
        if selected {
            painter.circle_filled(at, 4.5, ACCENT);
        }
    } else {
        let c = if hovered { pl.text } else { pl.weak };
        painter.circle_stroke(at, 8.5, Stroke::new(1.0, c.gamma_multiply(if hovered { 1.0 } else { 0.5 })));
        ui::paint_icon(ui, at, 11.0, icons::ARROW_DOWN, c);
    }

    // Missing one of your languages: quieter, unless it is already here.
    let dim = matches!(m, Model::Known(e) if !installed && st.langs.iter().any(|l| e.speaks(l).is_none()));
    let fade = if dim { 0.6 } else { 1.0 };
    let inside = |r: egui::Rect| egui::UiBuilder::new().max_rect(r).layout(ui::trail(Align::Center));

    if st.confirm {
        let w = 190.0;
        ui.scope_builder(inside(cells.next(w)), |ui| {
            if ui.add(egui::Button::new(RichText::new(tr("Delete")).color(Color32::WHITE)).fill(ui::DANGER_FILL)).clicked() {
                act = Some(match m {
                    Model::Known(e) => Act::Delete(Some((*e).clone()), String::new()),
                    Model::Custom(path) => Act::Delete(None, path.to_string()),
                });
            }
            if ui.button(tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                act = Some(Act::KeepIt);
            }
        });
    } else {
        let slot = cells.next(SLOT_W);
        ui.scope_builder(inside(slot), |ui| {
            if st.download.is_some() {
                if ui::icon_button(ui, icons::CLOSE, trf("Stop downloading {{name}}", &[("name", &name)])).clicked() {
                    act = Some(Act::Cancel(m.id().to_string()));
                }
            } else if m.deletable() {
                let tint = if hovered { pl.weak } else { pl.weak.gamma_multiply(0.45) };
                if ui::icon_button_tinted(ui, true, icons::TRASH, trf("Delete {{name}}", &[("name", &name)]), Some(tint)).clicked() {
                    act = Some(Act::AskDelete(m.id().to_string()));
                }
            }
        });
        let size = cells.next(SIZE_W);
        painter.text(size.center(), Align2::CENTER_CENTER, catalog::human_size(m.size()), FontId::proportional(12.0), pl.weak.gamma_multiply(fade));
        let speed = cells.next(SPEED_W);
        let mut grade = |ui: &mut egui::Ui, w: f32, langs: &[String]| {
            let r = cells.next(w);
            if let Model::Known(e) = m {
                ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(r.center(), vec2(30.0, 20.0))), |ui| grade_badge(ui, e, langs));
            } else {
                painter.text(r.center(), Align2::CENTER_CENTER, "–", FontId::proportional(12.5), pl.weak); // no-tr
            }
        };
        if st.langs.len() > MAX_GRADES {
            grade(ui, 46.0, st.langs);
        } else {
            for l in st.langs.iter().rev() {
                grade(ui, grade_w(st.langs.len()), std::slice::from_ref(l));
            }
        }
        if let Model::Known(e) = m {
            ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(speed.center(), vec2(28.0, 16.0))), |ui| speed_bars(ui, e, st.cpu));
        } else {
            painter.text(speed.center(), Align2::CENTER_CENTER, "–", FontId::proportional(12.5), pl.weak); // no-tr
        }
    }

    // The name and its tags over one line about the model.
    let rest = cells.rest().shrink2(vec2(4.0, 0.0));
    let line = row_line(m, st, &name);
    let across = |top: f32, h: f32| {
        let r = egui::Rect::from_min_size(egui::pos2(rest.left(), rest.top() + top), vec2(rest.width(), h));
        egui::UiBuilder::new().max_rect(r).layout(if ui::rtl() { egui::Layout::right_to_left(Align::Center) } else { egui::Layout::left_to_right(Align::Center) })
    };
    ui.scope_builder(across(7.0, 20.0), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(egui::Label::new(RichText::new(&name).medium().color(pl.text.gamma_multiply(fade))).selectable(false).truncate());
        if let Some(label) = role_name(st.role).filter(|_| !st.confirm) {
            ui::chip(ui, label, ACCENT);
        }
        match m {
            Model::Custom(_) => {
                ui::chip(ui, "Custom", Color32::from_rgb(150, 150, 160));
            }
            Model::Known(e) => {
                for (has, icon, tip) in [(e.caps.streaming, icons::LIVE, LIVE), (e.caps.translate, icons::LANGUAGES, TRANSLATES)] {
                    if has {
                        ui::icon(ui, icon, 14.0, pl.weak.gamma_multiply(fade)).on_hover_text(tr(tip));
                    }
                }
                if st.debug {
                    let quant = e.file.trim_end_matches(".gguf").rsplit('-').next().unwrap_or_default();
                    ui.label(RichText::new(quant).monospace().size(10.5).color(pl.weak));
                }
            }
        }
    });
    ui.scope_builder(across(27.0, 18.0), |ui| {
        let color = if st.confirm { pl.text } else { pl.weak.gamma_multiply(fade) };
        ui.add(egui::Label::new(RichText::new(line).size(12.5).color(color)).selectable(false).truncate());
    });
    act
}

/// The line under a model's name.
fn row_line(m: &Model, st: &RowState, name: &str) -> String {
    let total = catalog::human_size(m.size());
    if st.confirm {
        if m.selected(st.model) {
            trf("Delete {{name}}? hasty can’t transcribe until you pick another.", &[("name", name)])
        } else {
            trf("Delete {{name}}? It frees {{size}}.", &[("name", name), ("size", &total)])
        }
    } else if let Some((frac, checking, then_use, left)) = st.download {
        let pct = format!("{:.0}", (frac * 100.0).floor());
        let doing = match (checking, then_use) {
            (true, _) => tr("Verifying..."),
            (_, true) => trf("{{percent}}% of {{total}}, then switches", &[("percent", &pct), ("total", &total)]),
            _ => trf("Downloading {{percent}}% of {{total}}", &[("percent", &pct), ("total", &total)]),
        };
        match left.filter(|_| !checking).map(|s| trf("{{time}} left", &[("time", &clock(s))])) {
            Some(left) if ui::rtl() => format!("{left} · {doing}"), // no-tr
            Some(left) => format!("{doing} · {left}"),              // no-tr
            None => doing,
        }
    } else {
        match m {
            Model::Known(e) => tr(&e.description),
            Model::Custom(_) => tr("Added from your models folder. Not graded."),
        }
    }
}

/// A model's row in words, for a screen reader, which sees no columns.
fn spoken_row(m: &Model, st: &RowState, name: &str) -> String {
    let mut said = vec![name.to_string()];
    said.extend(role_name(st.role).map(tr));
    said.push(row_line(m, st, name));
    if let Model::Known(e) = m {
        said.extend(grades(e, st.langs).into_iter().map(|(l, g)| format!("{}: {g}", lang_label(&l)))); // no-tr
        said.extend(e.wait_secs(st.cpu).map(|s| tr(SPEED_NAMES[catalog::speed_level(s)])));
    }
    said.push(catalog::human_size(m.size()));
    if !m.installed() {
        said.push(tr("Download and use"));
    }
    said.join(". ").replace("..", ".")
}

fn role_name(role: Option<&str>) -> Option<&'static str> {
    role.map(|r| match r {
        "best" => "Recommended",
        "fast" => "Faster",
        "accurate" => "More accurate",
        _ => "From all models",
    })
}

/// How much of a download is here, as a ring.
fn ring(painter: &egui::Painter, at: egui::Pos2, frac: f32, track: Color32) {
    painter.circle_stroke(at, 7.5, Stroke::new(2.5, track));
    let n = (frac.clamp(0.0, 1.0) * 40.0).ceil() as usize;
    let point = |i: usize| {
        let a = std::f32::consts::TAU * (i as f32 / 40.0).min(frac) - std::f32::consts::FRAC_PI_2;
        at + 7.5 * egui::Vec2::angled(a)
    };
    painter.line((0..=n).map(point).collect(), Stroke::new(2.5, ACCENT));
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
