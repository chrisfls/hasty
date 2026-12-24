//! Settings panel (egui), laid out like Handy's: General, History, Models,
//! Advanced, Post Process, Debug and About. It runs as its own process
//! (`hasty settings`), so with the panel closed it costs no memory in the
//! dictation process. Every change is written to config.toml at once,
//! keeping the file's comments; the tray process picks it up from there.

mod advanced;
mod debug;
mod experimental;
mod footer;
mod general;
mod history;
mod icons;
mod models;
mod post;
mod ui;
mod welcome;
mod work;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Margin, RichText, Sense, Stroke};

use crate::config::Config;
use crate::{catalog, i18n, util};
use footer::Check;
use icons::Icon;
#[cfg(unix)]
pub use ui::{fonts, medium};
use ui::{p, tr, trf, Weight, ACCENT, DANGER, GOOD, WARNING};

pub const TITLE: &str = "hasty settings"; // no-tr

/// Content column never grows past this, so wide windows stay readable.
const MAX_W: f32 = 720.0;
const NAV_W: f32 = 200.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Models,
    Advanced,
    PostProcess,
    History,
    Debug,
    About,
    /// hasty's own features, in the nav while Experimental Features is on.
    Experimental,
    /// The first-run welcome; not in the nav.
    Welcome,
}

/// (page, icon, label, key for `hasty settings <key>`), in Handy's order, with
/// Experimental, which Handy does not have, before Debug.
const PAGES: [(Page, Icon, &str, &str); 8] = [
    (Page::General, icons::MIC, "General", "general"),
    (Page::History, icons::HISTORY, "History", "history"),
    (Page::Models, icons::CPU, "Models", "models"),
    (Page::Advanced, icons::COG, "Advanced", "advanced"),
    (Page::PostProcess, icons::SPARKLES, "Post Process", "post"),
    (Page::Experimental, icons::ROCKET, "Experimental", "experimental"),
    (Page::Debug, icons::FLASK, "Debug", "debug"),
    (Page::About, icons::INFO, "About", "about"),
];

/// The page key that looks for a newer hasty.
pub const UPDATE: &str = "update"; // no-tr

/// Older page keys, still accepted on the command line.
const ALIASES: [(&str, &str); 6] = [
    (UPDATE, "about"),
    ("audio", "general"), ("sound", "general"), ("model", "models"), ("transcription", "advanced"), ("output", "advanced")];

/// The live log view on the Debug page.
struct LogView {
    offset: u64,
    lines: Vec<String>,
    paused: bool,
    copied_at: Option<Instant>,
}

struct App {
    cfg: Config,
    saved: Config,
    page: Page,
    error: String,
    mtime: Option<SystemTime>,
    /// The config file cannot be read, so a change here writes a new one.
    broken: bool,
    /// When the last change hit the disk, for the "Saved" note.
    saved_at: Option<Instant>,
    applied_theme: String,
    applied_language: String,
    /// The page the last frame showed.
    shown: Page,
    /// Interface language whose font is loaded.
    font_lang: String,
    fonts: HashSet<String>,
    font_codes: HashSet<String>,
    all_fonts: bool,
    /// Which hotkey field waits for a key press.
    capturing: Option<&'static str>,
    /// Sees the keys this window does not, while a field captures.
    capture: Option<crate::hotkey::Capture>,
    /// The shortcut this window saw, and whether it means to give up. It
    /// waits a moment for what `capture` saw, which knows more.
    pressed: Option<(Instant, bool, String)>,
    /// The global shortcuts are off while a field captures, or they would
    /// take the keys before this window sees them.
    hotkeys_off: bool,
    /// The main hasty ran when the panel opened: quitting it closes the
    /// panel too, as quitting Handy closes its window.
    follow_main: bool,
    main_checked: Instant,
    /// Where the running hasty has the selected model, when it says.
    model_state: Option<crate::ipc::ModelState>,

    // General
    mics: Vec<String>,
    outputs: Vec<String>,
    channels: HashMap<String, u16>,
    autostart: bool,
    lang_search: String,
    pref_search: String,
    rec_langs: Option<Vec<String>>,

    // Models
    catalog: Vec<catalog::Entry>,
    custom: Vec<String>,
    downloads: HashMap<String, catalog::Download>,
    /// Downloads that switch to the model once done.
    use_after: HashSet<String>,
    /// Why the last download of a model failed, by model.
    failed: HashMap<String, String>,
    model_search: String,
    only_live: bool,
    only_translate: bool,
    show_more: bool,
    edit_langs: bool,
    confirm_delete: Option<String>,
    picks: Option<(Vec<String>, Vec<catalog::Pick>)>,
    devices: Option<Vec<(String, String)>>,

    // Advanced
    word_input: String,
    filler_input: String,

    // Post Process
    edit_provider: usize,
    command: String,
    /// The provider's name while you type it.
    name_draft: Option<String>,
    show_key: bool,
    models_quiet: bool,
    /// There may be text in a script no font is loaded for.
    new_text: bool,
    no_permission: bool,
    asked_permission: Instant,
    secure: crate::secure_input::Watch,
    /// The Secure Input warning is closed, until it ends.
    secure_closed: bool,
    models_rx: Option<Receiver<Result<Vec<String>, String>>>,
    provider_models: Vec<String>,
    draft_for: String,
    draft_name: String,
    draft_text: String,
    creating: bool,
    test_input: String,
    test_output: Option<(Result<String, String>, f32)>,
    test_rx: Option<(Instant, Receiver<Result<String, String>>)>,

    // History
    history: Vec<crate::history::Entry>,
    history_mtime: Option<SystemTime>,
    starred: HashSet<String>,
    expanded: HashSet<String>,
    hist: history::HistoryView,
    picker_rx: Option<Receiver<Vec<PathBuf>>>,

    // Debug and About
    logs: Option<LogView>,
    kb_ran: bool,
    catalog_rx: Option<Receiver<Result<bool, String>>>,
    catalog_msg: String,
    update: Check,
    /// The program to open the panel with again, once an update replaced it.
    relaunch: Option<PathBuf>,
    /// Pages other `hasty settings` ask for.
    focus: Option<Receiver<String>>,

    welcome: Option<welcome::Welcome>,
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn history_path() -> PathBuf {
    Config::dir().join("history.txt")
}

impl App {
    fn new(page: Page) -> Self {
        let (cfg, wrong) = Config::load_what_reads();
        let cfg = cfg.with_a_model();
        let broken = wrong.is_some();
        let error = wrong.map(|e| format!("{e}. The other settings are in use; fix the file or change a setting here to rewrite it.")).unwrap_or_default();
        i18n::init(&cfg.app.language);
        let mut a = App {
            saved: cfg.clone(),
            cfg,
            page,
            error,
            mtime: mtime(&Config::path()),
            broken,
            saved_at: None,
            applied_theme: String::new(),
            applied_language: String::new(),
            shown: page,
            font_lang: String::new(),
            fonts: HashSet::new(),
            font_codes: HashSet::new(),
            all_fonts: false,
            capturing: None,
            capture: None,
            pressed: None,
            hotkeys_off: false,
            follow_main: crate::ipc::running(),
            main_checked: Instant::now(),
            model_state: crate::ipc::model_state(),
            mics: crate::audio::input_devices(),
            outputs: crate::audio::output_devices(),
            channels: HashMap::new(),
            autostart: util::autostart_enabled(),
            lang_search: String::new(),
            pref_search: String::new(),
            rec_langs: None,
            catalog: Vec::new(),
            custom: Vec::new(),
            downloads: HashMap::new(),
            use_after: HashSet::new(),
            failed: HashMap::new(),
            model_search: String::new(),
            only_live: false,
            only_translate: false,
            show_more: false,
            edit_langs: false,
            confirm_delete: None,
            picks: None,
            devices: None,
            word_input: String::new(),
            filler_input: String::new(),
            edit_provider: 0,
            command: String::new(),
            name_draft: None,
            show_key: false,
            models_rx: None,
            models_quiet: false,
            new_text: true,
            no_permission: !(util::microphone_allowed() && util::accessibility_allowed()),
            asked_permission: Instant::now(),
            secure: Default::default(),
            secure_closed: false,
            provider_models: Vec::new(),
            draft_for: String::new(),
            draft_name: String::new(),
            draft_text: String::new(),
            creating: false,
            test_input: "um so I think we should uh ship it tomorrow".into(), // no-tr
            test_output: None,
            test_rx: None,
            history: crate::history::entries(),
            history_mtime: mtime(&history_path()),
            starred: crate::history::starred(),
            expanded: HashSet::new(),
            hist: Default::default(),
            picker_rx: None,
            logs: None,
            kb_ran: false,
            catalog_rx: None,
            catalog_msg: String::new(),
            update: Check::Idle,
            relaunch: None,
            focus: None,
            welcome: None,
        };
        if page == Page::Welcome {
            a.start_welcome(false, Page::General);
        }
        a.sync_buffers();
        a
    }

    /// Fills the editing buffers from the config.
    fn sync_buffers(&mut self) {
        let pp = &self.cfg.post_process;
        self.edit_provider = pp.providers.iter().position(|p| p.name == pp.provider).unwrap_or(0);
        self.command = pp.providers.get(self.edit_provider).map(|p| p.command.join("\n")).unwrap_or_default();
        self.name_draft = None;
        // A prompt you are writing outlives a change from outside.
        if !self.draft_open() {
            self.draft_for = "\u{0}".into();
        }
    }

    /// Puts the default file in place of the old one, which stays beside it.
    fn start_over(&mut self) -> Result<(), String> {
        Config::repair()?;
        self.saved = Config::load()?.with_a_model();
        self.broken = false;
        self.error.clear();
        Ok(())
    }

    fn save(&mut self) {
        // A preview keeps its choices off the disk.
        if self.cfg == self.saved || self.welcome_previewing() {
            return;
        }
        let ready = if self.broken { self.start_over() } else { Ok(()) };
        match ready.and_then(|()| self.cfg.save_over(&self.saved)) {
            Ok(()) => {
                self.saved = self.cfg.clone();
                self.saved_at = Some(Instant::now());
                if self.error.starts_with(&tr("Cannot save")) {
                    self.error.clear();
                }
            }
            Err(e) => self.error = trf("Cannot save: {{error}}", &[("error", &e.to_string())]),
        }
        self.mtime = mtime(&Config::path());
    }

    /// Picks up edits made to the files by hand, the CLI or the tray.
    fn reload_if_changed(&mut self) {
        let m = mtime(&Config::path());
        if m != self.mtime {
            self.mtime = m;
            match Config::load().map(Config::with_a_model) {
                Ok(c) => {
                    self.cfg = c.clone();
                    self.broken = false;
                    self.sync_buffers();
                    self.saved = c;
                    self.error.clear();
                }
                Err(e) => {
                    self.error = e;
                    self.broken = true;
                }
            }
        }
        let h = mtime(&history_path());
        if h != self.history_mtime {
            self.history_mtime = h;
            self.reload_history();
        }
    }

    /// Loads the system fonts the interface language needs, and all of them
    /// when `all` (for the language list, which shows every native name).
    fn load_fonts(&mut self, ctx: &egui::Context, all: bool) {
        let code = i18n::code();
        if self.font_lang == code && !(all && !self.all_fonts) {
            return;
        }
        self.font_lang = code.clone();
        let codes: Vec<String> = if all {
            self.all_fonts = true;
            i18n::CODES.iter().map(|c| c.to_string()).collect()
        } else {
            vec![code]
        };
        self.add_fonts(ctx, codes.iter().map(String::as_str));
    }

    fn add_fonts<'a>(&mut self, ctx: &egui::Context, codes: impl Iterator<Item = &'a str>) {
        for c in codes {
            if !self.font_codes.insert(c.into()) {
                continue;
            }
            for path in i18n::font_files(c) {
                if !path.exists() {
                    continue;
                }
                let key = path.to_string_lossy().into_owned();
                if self.fonts.insert(key.clone()) {
                    if let Ok(bytes) = std::fs::read(&path) {
                        ctx.add_font(egui::FontInsert::new(
                            &key,
                            egui::FontData::from_owned(bytes),
                            [FontFamily::Proportional, ui::medium()].map(|family| egui::InsertFontFamily { family, priority: egui::FontPriority::Lowest }).to_vec(),
                        ));
                    }
                }
                break;
            }
        }
    }

    /// The catalog, loaded on first use.
    fn catalog(&mut self) -> &Vec<catalog::Entry> {
        if self.catalog.is_empty() {
            self.catalog = catalog::entries();
            self.custom = custom_models(&self.catalog);
        }
        &self.catalog
    }

    /// Drops everything derived from the catalog, after it changed.
    fn clear_catalog_caches(&mut self) {
        self.catalog.clear();
        self.custom.clear();
        self.picks = None;
        self.rec_langs = None;
    }

    fn recommendable_languages(&mut self) -> Vec<String> {
        self.rec_langs.get_or_insert_with(catalog::recommendable_languages).clone()
    }

    /// The hotkey row with a capture button and a reset to the default.
    fn hotkey(&mut self, ui: &mut egui::Ui, field: &'static str, label: &str, desc: &str) {
        let capturing = self.capturing == Some(field);
        let default = Config::default().hotkeys;
        let (value, def) = match field {
            "transcribe" => (&mut self.cfg.hotkeys.transcribe, default.transcribe),
            "post" => (&mut self.cfg.hotkeys.transcribe_post_process, default.transcribe_post_process),
            "translate" => (&mut self.cfg.hotkeys.transcribe_translate, default.transcribe_translate),
            _ => (&mut self.cfg.hotkeys.cancel, default.cancel),
        };
        let (mut start, mut elsewhere) = (false, false);
        let name = tr(label);
        ui::row(ui, label, desc, |ui| {
            if ui::icon_button_if(ui, *value != def, icons::RESET, trf("Reset {{setting}} to default", &[("setting", &name)])).clicked() {
                *value = def.clone();
            }
            let text = if capturing {
                // The keys held so far, as Handy shows them.
                let held = ui.input(|i| ui::held_keys(i.modifiers, i.key_down(egui::Key::SuperLeft) || i.key_down(egui::Key::SuperRight)));
                RichText::new(if held.is_empty() { tr("Press keys...") } else { format!("{held} + …") }).italics().color(ui::ink(ui, ACCENT))
            } else if value.is_empty() {
                RichText::new("—").weak() // no-tr
            } else {
                RichText::new(ui::pretty_keys(value)).medium()
            };
            let shown = format!("{name}: {}", text.text()); // no-tr
            let b = ui.add(egui::Button::new(text).selected(capturing).min_size(vec2(ui::CTRL_W - 36.0, 30.0)));
            b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &shown));
            if b.clicked() {
                start = true;
            }
            elsewhere = !b.contains_pointer() && ui.input(|i| i.pointer.primary_pressed());
        });
        if capturing && elsewhere {
            self.capturing = None;
            return;
        }
        if start {
            self.capturing = if capturing { None } else { Some(field) };
            self.pressed = None;
        }
        if capturing {
            let win = |i: &egui::InputState| i.key_down(egui::Key::SuperLeft) || i.key_down(egui::Key::SuperRight);
            if let Some((escape, name)) = ui.input(|i| ui::pressed_combo(&i.events, win(i))) {
                self.pressed.get_or_insert((Instant::now(), escape, name));
            }
            // A modifier alone or a mouse button never gets to the window.
            let watched = self.capture.as_mut().and_then(|c| c.poll());
            ui.ctx().request_repaint_after(Duration::from_millis(30));
            let wait = Duration::from_millis(if self.capture.is_some() { 80 } else { 0 });
            let shortcut = watched.map(|w| (false, w)).or_else(|| self.pressed.take_if(|p| p.0.elapsed() >= wait).map(|p| (p.1, p.2)));
            if let Some((escape, name)) = shortcut {
                if !escape {
                    match crate::hotkey::normalize(&name) {
                        Ok(n) => {
                            *value = n;
                            self.error.clear();
                        }
                        Err(e) => self.error = e,
                    }
                }
                self.capturing = None;
            }
        }
    }
}

/// Speech models on disk that are not in the catalog.
fn custom_models(catalog: &[catalog::Entry]) -> Vec<String> {
    crate::config::available_models()
        .into_iter()
        .filter(|m| !catalog.iter().any(|e| e.is_selected(m) || Path::new(m).file_name().is_some_and(|f| f.to_string_lossy() == e.file)))
        .collect()
}

// ----------------------------------------------------------------- window

/// A full-width nav entry with its icon.
fn nav_item(ui: &mut egui::Ui, selected: bool, icon: Icon, text: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let pl = p(ui);
    let dark = ui.visuals().dark_mode;
    let fill = if selected {
        if dark { Color32::from_rgb(64, 36, 52) } else { Color32::from_rgb(250, 222, 236) }
    } else if resp.hovered() {
        ui.visuals().widgets.hovered.bg_fill
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui::focus_ring(ui, &resp, rect.shrink(2.0), 6.0);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, text));
    let color = if selected { if dark { Color32::WHITE } else { Color32::from_rgb(0xa8, 0x2e, 0x69) } } else { pl.text };
    let icon_color = if selected { pl.link } else { pl.weak };
    let (edge, dir, align) = if ui::rtl() { (rect.right_center(), -1.0, Align2::RIGHT_CENTER) } else { (rect.left_center(), 1.0, Align2::LEFT_CENTER) };
    ui::paint_icon(ui, edge + vec2(21.0 * dir, 0.0), 20.0, icon, icon_color);
    ui.painter().text(edge + vec2(42.0 * dir, 0.0), align, text, FontId::new(13.5, ui::medium()), color);
    resp.clicked()
}

impl App {
    /// Shows the page another `hasty settings` asked for, "" for whichever
    /// is open. The welcome stays until it is done.
    fn go_to(&mut self, key: &str) {
        if self.page != Page::Welcome && !key.is_empty() {
            self.page = page_of(key);
        }
        if key == UPDATE {
            self.check_updates();
        }
    }

    fn page_title(&self) -> String {
        PAGES.iter().find(|(p, ..)| *p == self.page).map(|(_, _, n, _)| tr(n)).unwrap_or_default()
    }

    /// What went wrong, and a permission that is gone, above the page and in
    /// sight wherever it is scrolled to.
    fn alerts(&mut self, ui: &mut egui::Ui) {
        if self.asked_permission.elapsed() >= Duration::from_secs(1) {
            self.asked_permission = Instant::now();
            self.no_permission = !(util::microphone_allowed() && util::accessibility_allowed());
            self.secure.look();
            self.secure_closed &= self.secure.is_on();
        }
        let withheld = self.no_permission && self.page != Page::Welcome;
        let hidden = if self.secure.lasts() && !self.secure_closed { crate::hotkey::quiet_under_secure_input(&self.saved) } else { 0 };
        if !withheld && self.error.is_empty() && hidden == 0 {
            return;
        }
        let w = (ui.available_width() - 48.0).min(MAX_W);
        let pad = ((ui.available_width() - w) / 2.0).max(24.0);
        ui.add_space(14.0);
        ui.horizontal_top(|ui| {
            ui.add_space(pad);
            ui::column(ui, |ui| {
                ui.set_width(w);
                if withheld {
                    self.permission_card(ui, true);
                }
                if hidden > 0 {
                    self.secure_card(ui, hidden);
                }
                if self.error.is_empty() {
                    return;
                }
                let mut close = false;
                egui::Frame::new()
                    .fill(DANGER.gamma_multiply(0.15))
                    .stroke(Stroke::new(1.0, DANGER.gamma_multiply(0.5)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.with_layout(ui::trail(Align::Min), |ui| {
                            close = ui::icon_button(ui, icons::CLOSE, tr("Close")).clicked();
                            ui::column(ui, |ui| {
                                let r = ui::wrapped(ui, RichText::new(&self.error).color(ui::ink(ui, DANGER)), true);
                                // A screen reader says it at once.
                                ui.ctx().accesskit_node_builder(r.id, |n| n.set_live(egui::accesskit::Live::Assertive));
                            });
                        });
                    });
                if close {
                    self.error.clear();
                }
            });
        });
    }

    /// Which program may keep `n` shortcuts from hasty, as Handy's banner.
    fn secure_card(&mut self, ui: &mut egui::Ui, n: usize) {
        let count = n.to_string();
        let text = match (&self.secure.holder, n) {
            (Some(name), 1) => trf("{{name}} may be blocking 1 shortcut", &[("name", name)]),
            (Some(name), _) => trf("{{name}} may be blocking {{count}} shortcuts", &[("name", name), ("count", &count)]),
            (None, 1) => tr("macOS is temporarily blocking 1 shortcut"),
            (None, _) => trf("macOS is temporarily blocking {{count}} shortcuts", &[("count", &count)]),
        };
        egui::Frame::new()
            .fill(WARNING.gamma_multiply(0.15))
            .stroke(Stroke::new(1.0, WARNING.gamma_multiply(0.5)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), ui::trail(Align::Center), |ui| {
                    self.secure_closed = ui::icon_button(ui, icons::CLOSE, tr("Dismiss")).clicked();
                    if ui.link(tr("How to fix")).clicked() {
                        crate::update::open_url(crate::secure_input::HELP);
                    }
                    ui::column(ui, |ui| {
                        ui.add_space(5.0);
                        let r = ui::wrapped(ui, RichText::new(&text).medium().color(ui::ink(ui, WARNING)), false);
                        ui.ctx().accesskit_node_builder(r.id, |n| n.set_live(egui::accesskit::Live::Polite));
                    });
                });
            });
        ui.add_space(8.0);
    }

    fn draw_page(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::General => self.page_general(ui),
            Page::Models => self.page_models(ui),
            Page::Advanced => self.page_advanced(ui),
            Page::PostProcess => self.page_post(ui),
            Page::History => self.page_history(ui),
            Page::Debug => self.page_debug(ui),
            Page::About => self.page_about(ui),
            Page::Experimental => self.page_experimental(ui),
            Page::Welcome => self.page_welcome(ui),
        }
    }

    /// Files dragged over the window: an overlay, and on drop, the queue.
    fn drag_and_drop(&mut self, ctx: &egui::Context) {
        let (hovering, dropped) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.clone()));
        let paths: Vec<PathBuf> = dropped.into_iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
        if !paths.is_empty() {
            self.enqueue(paths);
            self.page = Page::History;
        }
        if hovering {
            let rect = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("hasty-drop")));
            let dark = ctx.global_style().visuals.dark_mode;
            let pl = ui::pal(dark);
            painter.rect_filled(rect, 0.0, pl.page.gamma_multiply(0.92));
            let inner = rect.shrink(24.0);
            painter.rect_stroke(inner, 16.0, Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
            painter.text(inner.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, tr("Drop to transcribe"), FontId::proportional(22.0), pl.text);
            painter.text(inner.center() + vec2(0.0, 16.0), Align2::CENTER_CENTER, tr("It'll show up in History."), FontId::proportional(14.0), pl.weak);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.reload_if_changed();
        if self.applied_theme != self.cfg.app.theme {
            self.applied_theme = self.cfg.app.theme.clone();
            ctx.set_theme(match self.applied_theme.as_str() {
                "light" => egui::ThemePreference::Light,
                "dark" => egui::ThemePreference::Dark,
                _ => egui::ThemePreference::System,
            });
        }
        if self.applied_language != self.cfg.app.language {
            self.applied_language = self.cfg.app.language.clone();
            i18n::init(&self.applied_language);
        }
        self.load_fonts(&ctx, false);
        if std::mem::take(&mut self.new_text) {
            let mut scripts: std::collections::BTreeSet<&str> = self.history.iter().flat_map(|e| i18n::scripts_in(&e.text)).collect();
            if let Some((Ok(t) | Err(t), _)) = &self.test_output {
                scripts.extend(i18n::scripts_in(t));
            }
            self.add_fonts(&ctx, scripts.into_iter());
        }
        // What waits for an answer ends with its page.
        if self.shown != self.page {
            self.shown = self.page;
            self.capturing = None;
            self.confirm_delete = None;
            self.name_draft = None;
        }
        // An update restarts it.
        if self.follow_main && !self.installing() && self.relaunch.is_none() && self.main_checked.elapsed() >= Duration::from_secs(1) {
            self.main_checked = Instant::now();
            if !crate::ipc::running() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            self.model_state = crate::ipc::model_state();
        }
        if self.capturing.is_some() != self.hotkeys_off {
            self.hotkeys_off = self.capturing.is_some();
            let plain = self.cfg.hotkeys.implementation != "hook";
            self.capture = if self.hotkeys_off { crate::hotkey::Capture::new(plain) } else { None };
            crate::ipc::send(if self.hotkeys_off { crate::ipc::Command::Suspend } else { crate::ipc::Command::Resume });
        }
        // Debug mode, as in Handy: Ctrl+Shift+D, or Cmd+Shift+D on macOS.
        if self.capturing.is_none() && ctx.input(|i| i.key_pressed(egui::Key::D) && i.modifiers.command && i.modifiers.shift) {
            self.cfg.app.debug_mode = !self.cfg.app.debug_mode;
            if self.page == Page::Debug && !self.cfg.app.debug_mode {
                self.page = Page::General;
            }
        }
        self.pump_downloads(&ctx);
        self.pump_history(&ctx);
        self.pump_update(&ctx);
        while let Some(page) = self.focus.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.go_to(&page);
        }
        let pl = p(ui);
        if self.page == Page::Welcome {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(pl.page)).show(ui, |ui| {
                self.alerts(ui);
                self.page_welcome(ui);
            });
            self.save();
            ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        self.footer(ui);
        let nav = if ui::rtl() { egui::Panel::right("nav") } else { egui::Panel::left("nav") };
        nav
            .exact_size(NAV_W)
            .resizable(false)
            .frame(egui::Frame::new().fill(pl.nav).inner_margin(Margin::symmetric(10, 16)))
            .show(ui, |ui| ui::column(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                    ui.painter().rect_filled(r, 6.0, ui::FILL);
                    ui::paint_icon(ui, r.center(), 15.0, icons::MIC, Color32::WHITE);
                    ui.label(RichText::new("hasty").size(20.0).medium()); // no-tr
                });
                ui.add_space(16.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for (page, icon, name, _) in PAGES {
                    let shown = match page {
                        Page::Experimental => self.cfg.app.experimental,
                        Page::Debug => self.cfg.app.debug_mode,
                        _ => true,
                    };
                    if !shown && self.page != page {
                        continue;
                    }
                    if nav_item(ui, self.page == page, icon, &tr(name)) {
                        self.page = page;
                    }
                }
            }));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pl.page)).show(ui, |ui| {
            self.alerts(ui);
            // Each page keeps its place.
            egui::ScrollArea::vertical().id_salt(self.page as u8).auto_shrink([false, false]).show(ui, |ui| {
                let w = (ui.available_width() - 48.0).min(MAX_W);
                let pad = ((ui.available_width() - w) / 2.0).max(24.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(pad);
                    // A fixed-width column, so right-aligned (RTL) content keeps its margin.
                    ui.allocate_ui_with_layout(vec2(w, ui.available_height()), Layout::top_down(ui::start()), |ui| {
                        ui.set_width(w);
                        ui.add_space(22.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(self.page_title()).heading().medium());
                            // A quiet "Saved" that fades out, so changes feel acknowledged.
                            if let Some(at) = self.saved_at {
                                let age = at.elapsed().as_secs_f32();
                                if age < 2.0 {
                                    let a = (1.0 - (age - 1.2).max(0.0) / 0.8).clamp(0.0, 1.0);
                                    ui.with_layout(ui::trail(Align::Center), |ui| {
                                        ui.label(RichText::new(format!("✔ {}", tr("Saved"))).small().color(ui::ink(ui, GOOD).gamma_multiply(a)));
                                    });
                                    ui.ctx().request_repaint();
                                }
                            }
                        });
                        ui.add_space(10.0);
                        self.draw_page(ui);
                        ui.add_space(24.0);
                    });
                });
            });
        });
        self.drag_and_drop(&ctx);
        self.save();
        // Notice edits made in a text editor, and new history entries.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.leave_work();
    }
}

fn page_of(key: &str) -> Page {
    let key = ALIASES.iter().find(|(a, _)| *a == key).map(|(_, b)| *b).unwrap_or(key);
    match key {
        "welcome" => Page::Welcome,
        _ => PAGES.iter().find(|(.., k)| *k == key).map(|(p, ..)| *p).unwrap_or(Page::General),
    }
}

/// Opens the panel; `page` is a page key such as "models" ("general" if absent).
pub fn run(page: Option<&str>) {
    if !work::only_panel(page) {
        return;
    }
    let key = page.unwrap_or_default().to_string();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let its = stop.clone();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([940.0, 700.0])
            .with_min_inner_size([720.0, 460.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    let creator: eframe::AppCreator = Box::new(move |cc| {
        ui::style(&cc.egui_ctx);
        let mut app = App::new(page_of(&key));
        app.focus = Some(work::watch_focus(cc.egui_ctx.clone(), its));
        app.resume_work();
        if app.cfg.app.update_checks || key == UPDATE {
            app.check_updates();
        }
        Ok(Box::new(app))
    });
    if let Err(e) = eframe::run_native(TITLE, options, creator) {
        crate::log!("settings panel failed: {e}");
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    // A capture left open must not keep the shortcuts off.
    crate::ipc::send(crate::ipc::Command::Resume);
    // Without a tray icon, closing the panel quits hasty, as in Handy. After
    // an update the panel comes back.
    if !work::reopens() {
        crate::ipc::send(crate::ipc::Command::PanelClosed);
    }
    work::finish();
}

/// Whether `hasty settings <key>` names a page (or an older alias).
pub fn known_page(key: &str) -> bool {
    page_keys().contains(&key) || ALIASES.iter().any(|(a, _)| *a == key)
}

/// The page keys `hasty settings <page>` accepts.
pub fn page_keys() -> Vec<&'static str> {
    PAGES.iter().map(|(.., k)| *k).chain(["welcome"]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;

    /// What a screen reader gets: each control of each page has a name.
    #[test]
    fn every_control_has_a_name() {
        let mut app = App::new(Page::General);
        app.cfg = Config { post_process: app.cfg.post_process.clone(), ..Config::default() };
        app.cfg.app.experimental = true;
        app.cfg.app.debug_mode = true;
        app.cfg.output.paste_method = "external_script".into();
        app.cfg.feedback.sound_theme = "custom".into();
        app.no_permission = true;
        app.error = "Text.".into(); // no-tr
        app.cfg.transcription.spoken_languages = vec!["en".into(), "pt".into()];
        app.cfg.transcription.custom_words = vec!["Claude".into()]; // no-tr
        app.history = vec![crate::history::Entry { time: "2026-01-02 03:04:05".into(), text: "Text.".into(), ..Default::default() }]; // no-tr
        app.channels.insert(app.cfg.audio.microphone.clone(), 2);
        app.sync_buffers();
        let ctx = egui::Context::default();
        ctx.set_fonts(ui::fonts());
        ctx.enable_accesskit();
        let (mut unnamed, mut all) = (Vec::new(), Vec::new());
        app.start_welcome(true, Page::General);
        app.welcome.as_mut().unwrap().ask = true;
        let pages = PAGES.iter().map(|p| (p.0, 0)).chain((0..5).map(|step| (Page::Welcome, step)));
        for (page, step) in pages {
            app.page = page;
            app.welcome.as_mut().unwrap().step = step;
            for _ in 0..2 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(940.0, 4000.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    app.footer(ui);
                    app.alerts(ui);
                    app.draw_page(ui);
                });
                out.textures_delta.clear();
                let Some(tree) = out.platform_output.accesskit_update else { continue };
                unnamed.clear();
                let labels: HashMap<_, _> = tree.nodes.iter().map(|(id, n)| (*id, n.label().or(n.value()).unwrap_or_default().to_string())).collect();
                for (_, n) in &tree.nodes {
                    let control = matches!(
                        n.role(),
                        Role::Button | Role::CheckBox | Role::Switch | Role::ComboBox | Role::Slider | Role::SpinButton | Role::TextInput | Role::MultilineTextInput | Role::RadioButton | Role::Link
                    );
                    let named = n.label().is_some_and(|l| !l.trim().is_empty()) || n.labelled_by().iter().any(|id| labels.get(id).is_some_and(|l| !l.is_empty()));
                    if control && !named {
                        unnamed.push(format!("{:?} {step} {:?} {:?} {:?}", app.page_title(), n.role(), n.value(), n.bounds()));
                    }
                }
            }
            all.append(&mut unnamed);
        }
        assert!(all.is_empty(), "{all:#?}");
    }
}
