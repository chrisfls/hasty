//! Settings panel (egui). It runs as its own process (`hasty settings`), so
//! with the panel closed it costs no memory in the dictation process. Every
//! change is written to config.toml at once, keeping the file's comments; the
//! tray process picks it up from there.

use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

use eframe::egui::{self, vec2, Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Margin, RichText, Sense, Stroke, TextStyle};

use crate::config::{self, Config, Prompt, Provider};
use crate::{catalog, history, hotkey, postprocess, sound, util};

pub const TITLE: &str = "hasty settings";

/// Width of the control column on the right of each row.
const CTRL_W: f32 = 240.0;
/// Content column never grows past this, so wide windows stay readable.
const MAX_W: f32 = 700.0;
const NAV_W: f32 = 176.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Audio,
    Model,
    Transcription,
    Output,
    PostProcess,
    History,
    Advanced,
}

const PAGES: [(Page, &str, &str); 8] = [
    (Page::General, "General", "general"),
    (Page::Audio, "Sound & mic", "audio"),
    (Page::Model, "Model", "model"),
    (Page::Transcription, "Transcription", "transcription"),
    (Page::Output, "Output", "output"),
    (Page::PostProcess, "Post-processing", "post"),
    (Page::History, "History", "history"),
    (Page::Advanced, "Advanced", "advanced"),
];

const LANGUAGES: &[(&str, &str)] = &[
    ("auto", "Auto-detect"),
    ("en", "English"),
    ("pt", "Portuguese"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
    ("tr", "Turkish"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh", "Chinese"),
];

struct App {
    cfg: Config,
    saved: Config,
    page: Page,
    error: String,
    /// Which hotkey field waits for a key press.
    capturing: Option<&'static str>,
    mics: Vec<String>,
    models: Vec<String>,
    devices: Option<Vec<(String, String)>>,
    autostart: bool,
    history: Vec<(String, String)>,
    /// Text boxes for list settings, parsed on edit.
    words: String,
    fillers: String,
    command: String,
    edit_provider: usize,
    edit_prompt: usize,
    test_input: String,
    test_output: String,
    test_rx: Option<Receiver<String>>,
    mtime: Option<SystemTime>,
    /// When the last change hit the disk, for the "Saved" note.
    saved_at: Option<std::time::Instant>,
    catalog: Vec<catalog::Entry>,
    downloads: std::collections::HashMap<String, catalog::Download>,
    show_all_models: bool,
    applied_theme: String,
    starred: std::collections::HashSet<String>,
    show_log: bool,
    models_rx: Option<Receiver<Result<Vec<String>, String>>>,
    provider_models: Vec<String>,
    job: Option<(String, Receiver<Result<String, String>>)>,
    file_path: String,
    file_result: String,
}

fn mtime() -> Option<SystemTime> {
    std::fs::metadata(Config::path()).and_then(|m| m.modified()).ok()
}

impl App {
    fn new(page: Page) -> Self {
        let (cfg, error) = match Config::load() {
            Ok(c) => (c, String::new()),
            Err(e) => (Config::default(), format!("{e}. Showing the defaults; fix the file or change a setting here to rewrite it.")),
        };
        let mut a = App {
            saved: cfg.clone(),
            cfg,
            page,
            error,
            capturing: None,
            mics: crate::audio::input_devices(),
            models: config::available_models(),
            devices: None,
            autostart: util::autostart_enabled(),
            history: history::entries(),
            words: String::new(),
            fillers: String::new(),
            command: String::new(),
            edit_provider: 0,
            edit_prompt: 0,
            test_input: "um so I think we should uh ship it tomorrow".into(),
            test_output: String::new(),
            test_rx: None,
            mtime: mtime(),
            saved_at: None,
            catalog: Vec::new(),
            downloads: Default::default(),
            show_all_models: false,
            applied_theme: String::new(),
            starred: history::starred(),
            show_log: false,
            models_rx: None,
            provider_models: Vec::new(),
            job: None,
            file_path: String::new(),
            file_result: String::new(),
        };
        a.sync_buffers();
        a
    }

    /// Fills the list text boxes from the config.
    fn sync_buffers(&mut self) {
        self.words = self.cfg.transcription.custom_words.join(", ");
        self.fillers = self.cfg.transcription.custom_filler_words.join(", ");
        let pp = &self.cfg.post_process;
        self.edit_provider = pp.providers.iter().position(|p| p.name == pp.provider).unwrap_or(0);
        self.edit_prompt = pp.prompts.iter().position(|p| p.name == pp.selected_prompt).unwrap_or(0);
        self.command = pp.providers.get(self.edit_provider).map(|p| p.command.join("\n")).unwrap_or_default();
    }

    fn save(&mut self) {
        if self.cfg == self.saved {
            return;
        }
        match self.cfg.save_over(&self.saved) {
            Ok(()) => {
                self.saved = self.cfg.clone();
                self.error.clear();
                self.saved_at = Some(std::time::Instant::now());
            }
            Err(e) => self.error = format!("Cannot save: {e}"),
        }
        self.mtime = mtime();
    }

    /// Picks up edits made to the file in a text editor.
    fn reload_if_changed(&mut self) {
        let m = mtime();
        if m == self.mtime {
            return;
        }
        self.mtime = m;
        match Config::load() {
            Ok(c) => {
                self.cfg = c.clone();
                self.saved = c;
                self.sync_buffers();
                self.error.clear();
            }
            Err(e) => self.error = e,
        }
    }
}

fn split_list(s: &str) -> Vec<String> {
    s.split([',', '\n']).map(str::trim).filter(|w| !w.is_empty()).map(String::from).collect()
}

// ---------------------------------------------------------------- widgets

fn style(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        use egui::FontFamily::Proportional;
        s.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, Proportional)),
            (TextStyle::Body, FontId::new(14.0, Proportional)),
            (TextStyle::Button, FontId::new(14.0, Proportional)),
            (TextStyle::Small, FontId::new(12.0, Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, egui::FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 5.0);
        s.spacing.interact_size = vec2(40.0, 30.0);
        s.spacing.combo_height = 320.0;
        s.spacing.slider_width = CTRL_W - 60.0;
        s.spacing.scroll.bar_width = 8.0;
        for w in [
            &mut s.visuals.widgets.inactive,
            &mut s.visuals.widgets.hovered,
            &mut s.visuals.widgets.active,
            &mut s.visuals.widgets.open,
        ] {
            w.corner_radius = CornerRadius::same(6);
        }
        // A faint outline so text fields, combos and buttons read as one family.
        let dark = s.visuals.dark_mode;
        let outline = if dark { Color32::from_gray(58) } else { Color32::from_gray(205) };
        s.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, outline);
        s.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, if dark { Color32::from_gray(90) } else { Color32::from_gray(170) });
        s.visuals.extreme_bg_color = if dark { Color32::from_gray(30) } else { Color32::WHITE };
        s.visuals.selection.stroke = Stroke::new(1.5, s.visuals.selection.bg_fill.linear_multiply(1.6));
        s.visuals.handle_shape = egui::style::HandleShape::Circle;
        s.spacing.slider_rail_height = 4.0;
        s.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
        s.visuals.window_corner_radius = CornerRadius::same(8);
        s.visuals.menu_corner_radius = CornerRadius::same(8);
    });
}

/// Card background: a step off the panel colour, in both themes.
fn card_fill(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_gray(38) } else { Color32::from_gray(250) }
}

fn page_fill(dark: bool) -> Color32 {
    if dark { Color32::from_gray(27) } else { Color32::from_gray(238) }
}

fn nav_fill(dark: bool) -> Color32 {
    if dark { Color32::from_gray(22) } else { Color32::from_gray(228) }
}

const ROW_FIRST: &str = "hasty-row-first";

/// A titled group of rows, like a card in Handy.
fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(6.0);
    ui.label(RichText::new(title.to_uppercase()).small().strong().weak());
    ui.add_space(2.0);
    egui::Frame::new()
        .fill(card_fill(ui))
        .stroke(Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.ctx().data_mut(|d| d.insert_temp(Id::new(ROW_FIRST), true));
            add(ui);
        });
    ui.add_space(14.0);
}

/// A thin line between rows in a card; none above the first one.
fn row_divider(ui: &mut egui::Ui) {
    let first = ui.ctx().data_mut(|d| std::mem::replace(d.get_temp_mut_or(Id::new(ROW_FIRST), true), false));
    if !first {
        let r = ui.available_rect_before_wrap();
        let y = r.top();
        let color = ui.visuals().widgets.noninteractive.bg_stroke.color.gamma_multiply(0.5);
        ui.painter().hline(r.left()..=r.right(), y, Stroke::new(1.0, color));
    }
}

/// Secondary text under a label; brighter than egui's "weak" so it stays readable.
fn hint_label(ui: &mut egui::Ui, hint: &str) {
    let color = hint_color(ui);
    ui.label(RichText::new(hint).small().color(color));
}

fn hint_color(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_gray(150) } else { Color32::from_gray(95) }
}

/// Label and hint on the left, the control right-aligned.
fn row(ui: &mut egui::Ui, label: &str, hint: &str, add: impl FnOnce(&mut egui::Ui)) {
    row_divider(ui);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        // Same height with or without a hint, so rows keep one rhythm.
        ui.set_min_height(38.0);
        let text_w = (ui.available_width() - CTRL_W - 16.0).max(150.0);
        if hint.is_empty() {
            ui.label(RichText::new(label).strong());
        } else {
            ui.allocate_ui_with_layout(vec2(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(text_w);
                ui.label(RichText::new(label).strong());
                ui.add_space(-4.0);
                hint_label(ui, hint);
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), add);
    });
    ui.add_space(8.0);
}

/// Label and hint on top, a full-width control below (text areas, lists).
fn row_wide(ui: &mut egui::Ui, label: &str, hint: &str, add: impl FnOnce(&mut egui::Ui)) {
    row_divider(ui);
    ui.add_space(8.0);
    ui.label(RichText::new(label).strong());
    if !hint.is_empty() {
        ui.add_space(-4.0);
        hint_label(ui, hint);
    }
    add(ui);
    ui.add_space(8.0);
}

/// An iOS-style switch.
fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    let mut resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let r = rect.height() / 2.0;
    let off = ui.visuals().widgets.inactive.bg_fill;
    let fill = egui::ecolor::tint_color_towards(off, off).lerp_to_gamma(ui.visuals().selection.bg_fill, t);
    ui.painter().rect_filled(rect, r, fill);
    let x = egui::emath::lerp((rect.left() + r)..=(rect.right() - r), t);
    let knob = if resp.hovered() { Color32::from_gray(255) } else { Color32::from_gray(245) };
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), r - 3.0, knob);
    resp
}

fn toggle(ui: &mut egui::Ui, label: &str, hint: &str, v: &mut bool) -> bool {
    let mut changed = false;
    row(ui, label, hint, |ui| {
        changed = switch(ui, v).changed();
    });
    changed
}

fn choice(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[(&str, &str)]) {
    let shown = options.iter().find(|(v, _)| v == value).map(|(_, l)| l.to_string()).unwrap_or_else(|| value.clone());
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(CTRL_W).show_ui(ui, |ui| {
        for (v, l) in options {
            ui.selectable_value(value, v.to_string(), *l);
        }
    });
}

fn text_field(ui: &mut egui::Ui, value: &mut String, hint: &str) -> egui::Response {
    ui.add_sized([CTRL_W, 30.0], egui::TextEdit::singleline(value).hint_text(hint).margin(vec2(8.0, 6.0)))
}

/// A number box with its unit, the unit outside the box.
fn number<T: egui::emath::Numeric>(ui: &mut egui::Ui, v: &mut T, range: std::ops::RangeInclusive<T>, unit: &str) {
    // A fixed-width unit column keeps every number box on the same edge.
    ui.add_sized([UNIT_W, 30.0], egui::Label::new(RichText::new(unit).color(hint_color(ui))));
    ui.add_sized([96.0, 30.0], egui::DragValue::new(v).range(range).speed(1.0))
        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
        .on_hover_text("Drag or type a value");
}

const UNIT_W: f32 = 22.0;

fn danger_button(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(text).color(Color32::from_rgb(225, 85, 75)))).clicked()
}

/// "ctrl+shift+space" from an egui key event.
fn combo_name(key: egui::Key, m: egui::Modifiers) -> String {
    let mut parts = Vec::new();
    if m.ctrl {
        parts.push("ctrl".to_string());
    }
    if m.alt {
        parts.push("alt".to_string());
    }
    if m.shift {
        parts.push("shift".to_string());
    }
    if m.mac_cmd {
        parts.push("win".to_string());
    }
    parts.push(key.name().to_lowercase().replace(' ', ""));
    parts.join("+")
}

/// "ctrl+shift+space" → "Ctrl + Shift + Space".
fn pretty_keys(s: &str) -> String {
    s.split('+')
        .map(|k| {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// "2026-12-17 07:11:54" → "Today, 07:11", older ones keep the date.
fn friendly_time(t: &str) -> String {
    let (date, clock) = t.split_once(' ').unwrap_or((t, ""));
    let hm = clock.get(..5).unwrap_or(clock);
    if util::now_string().starts_with(date) {
        format!("Today, {hm}")
    } else {
        format!("{date}, {hm}")
    }
}

fn short_model(m: &str) -> String {
    m.rsplit(['/', '\\']).next().unwrap_or(m).trim_end_matches(".gguf").to_string()
}

// ------------------------------------------------------------------ pages

impl App {
    fn hotkey(&mut self, ui: &mut egui::Ui, field: &'static str, label: &str, hint: &str) {
        let capturing = self.capturing == Some(field);
        let value = match field {
            "transcribe" => &mut self.cfg.hotkeys.transcribe,
            "post" => &mut self.cfg.hotkeys.transcribe_post_process,
            _ => &mut self.cfg.hotkeys.cancel,
        };
        let mut start = false;
        row(ui, label, hint, |ui| {
            let text = if capturing {
                RichText::new("Press the keys…").italics()
            } else {
                RichText::new(pretty_keys(value)).monospace()
            };
            let b = egui::Button::new(text).selected(capturing).min_size(vec2(CTRL_W, 30.0));
            if ui.add(b).on_hover_text("Click, then press the new shortcut. Esc cancels.").clicked() {
                start = true;
            }
        });
        if start {
            self.capturing = if capturing { None } else { Some(field) };
        }
        if capturing {
            let pressed = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some((key, m)) = pressed {
                if key != egui::Key::Escape {
                    match hotkey::normalize(&combo_name(key, m)) {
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

    fn page_general(&mut self, ui: &mut egui::Ui) {
        card(ui, "Shortcuts", |ui| {
            self.hotkey(ui, "transcribe", "Transcribe", "Starts and stops a recording.");
            if self.cfg.post_process.enabled {
                self.hotkey(ui, "post", "Transcribe + post-process", "Runs the result through the selected provider.");
            }
            self.hotkey(ui, "cancel", "Cancel", "Taken from other apps only while recording.");
            let h = &mut self.cfg.hotkeys;
            row(ui, "Activation", "How the shortcut records.", |ui| {
                choice(ui, "mode", &mut h.mode, &[
                    ("hold_or_toggle", "Hold or toggle"),
                    ("hold", "Push to talk (hold)"),
                    ("toggle", "Toggle (tap to start and stop)"),
                ]);
            });
            if h.mode == "hold_or_toggle" {
                row(ui, "Hold threshold", "Presses longer than this count as holding.", |ui| {
                    number(ui, &mut h.hold_threshold_ms, 100..=2000, "ms");
                });
            }
        });
        let t = &mut self.cfg.transcription;
        card(ui, "Language", |ui| {
            row(ui, "Spoken language", "Auto-detect works for most models.", |ui| {
                choice(ui, "lang", &mut t.language, LANGUAGES);
            });
            toggle(ui, "Translate to English", "Outputs English whatever you speak, on models that can.", &mut t.translate_to_english);
        });
        card(ui, "App", |ui| {
            if toggle(ui, "Start with the system", "", &mut self.autostart) {
                util::set_autostart(self.autostart);
            }
            toggle(ui, "Show tray icon", "When hidden, run hasty again to open these settings.", &mut self.cfg.app.show_tray_icon);
            row(ui, "Theme", "Colours of this window.", |ui| {
                choice(ui, "ui_theme", &mut self.cfg.app.theme, &[("system", "Follow the system"), ("light", "Light"), ("dark", "Dark")]);
            });
        });
    }

    fn page_audio(&mut self, ui: &mut egui::Ui) {
        let a = &mut self.cfg.audio;
        let mics = &self.mics;
        card(ui, "Microphone", |ui| {
            row(ui, "Microphone", "", |ui| {
                let shown = if a.microphone.is_empty() { "System default".to_string() } else { a.microphone.clone() };
                egui::ComboBox::from_id_salt("mic").selected_text(shown).width(CTRL_W).show_ui(ui, |ui| {
                    ui.selectable_value(&mut a.microphone, String::new(), "System default");
                    for m in mics {
                        ui.selectable_value(&mut a.microphone, m.clone(), m);
                    }
                });
            });
            toggle(ui, "Always-on microphone", "Keeps the mic open between recordings: faster start, but the mic indicator stays on.", &mut a.always_on);
            if !a.always_on {
                toggle(ui, "Keep the mic open briefly", "Leaves it open 30 s after each recording, so quick follow-ups start at once.", &mut a.keep_open);
            }
            toggle(ui, "Mute speakers while recording", "", &mut a.mute_while_recording);
            row(ui, "Extra recording time", "Keeps recording a moment after you stop, so the last word is not cut.", |ui| {
                number(ui, &mut a.extra_buffer_ms, 0..=2000, "ms");
            });
        });
        let out_dev = self.cfg.audio.output_device.clone();
        let f = &mut self.cfg.feedback;
        card(ui, "Feedback", |ui| {
            toggle(ui, "Sounds", "Plays a cue when recording starts and stops.", &mut f.sounds);
            if f.sounds {
                row(ui, "Sound theme", "", |ui| {
                    ui.horizontal(|ui| {
                        ui.set_width(CTRL_W);
                        egui::ComboBox::from_id_salt("theme")
                            .selected_text(match f.sound_theme.as_str() {
                                "pop" => "Pop",
                                "custom" => "Custom",
                                _ => "Marimba",
                            })
                            .width(CTRL_W - 64.0)
                            .show_ui(ui, |ui| {
                                for (v, l) in [("marimba", "Marimba"), ("pop", "Pop"), ("custom", "Custom")] {
                                    ui.selectable_value(&mut f.sound_theme, v.to_string(), l);
                                }
                            });
                        if ui.add_sized([56.0, 30.0], egui::Button::new("Play")).clicked() {
                            sound::preview(f, &out_dev);
                        }
                    });
                });
                if f.sound_theme == "custom" {
                    row(ui, "Start sound", ".wav file", |ui| {
                        text_field(ui, &mut f.custom_start, "C:\\path\\start.wav");
                    });
                    row(ui, "Stop sound", ".wav file", |ui| {
                        text_field(ui, &mut f.custom_stop, "C:\\path\\stop.wav");
                    });
                }
                row(ui, "Volume", "", |ui| {
                    let pct = RichText::new(format!("{:.0}%", f.volume * 100.0)).color(hint_color(ui));
                    ui.add_sized([40.0, 30.0], egui::Label::new(pct));
                    ui.add(egui::Slider::new(&mut f.volume, 0.0..=1.0).show_value(false));
                });
            }
            row(ui, "Recording overlay", "The pill that shows the mic level.", |ui| {
                choice(ui, "overlay", &mut f.overlay_position, &[("bottom", "Bottom"), ("top", "Top"), ("none", "Hidden")]);
            });
        });
    }

    fn page_model(&mut self, ui: &mut egui::Ui) {
        let found = Path::new(&self.cfg.model_path()).exists();
        let e = &mut self.cfg.engine;
        let models = &mut self.models;
        card(ui, "Speech model", |ui| {
            row(ui, "Model", "Models Handy downloaded and .gguf files in the models folder.", |ui| {
                egui::ComboBox::from_id_salt("model").selected_text(short_model(&e.model)).width(CTRL_W).show_ui(ui, |ui| {
                    for m in models.iter() {
                        ui.selectable_value(&mut e.model, m.clone(), short_model(m));
                    }
                });
            });
            row_wide(ui, "Model path", "A Hugging Face path (owner/repo/file.gguf) or a file on disk.", |ui| {
                ui.add(egui::TextEdit::singleline(&mut e.model).desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
                ui.horizontal(|ui| {
                    if found {
                        ui.label(RichText::new("Found on disk").small().color(Color32::from_rgb(80, 170, 90)));
                    } else {
                        ui.label(RichText::new("File not found").small().color(Color32::from_rgb(225, 85, 75)));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Rescan").clicked() {
                            *models = config::available_models();
                        }
                        if ui.button("Open models folder").clicked() {
                            let _ = std::fs::create_dir_all(config::models_dir());
                            util::open_path(&config::models_dir());
                        }
                    });
                });
            });
            row(ui, "Unload model", "Frees its memory after this long without use.", |ui| {
                choice(ui, "unload", &mut e.unload_after, &[
                    ("never", "Never"),
                    ("immediately", "Right after each use"),
                    ("2m", "After 2 minutes"),
                    ("5m", "After 5 minutes"),
                    ("10m", "After 10 minutes"),
                    ("15m", "After 15 minutes"),
                    ("1h", "After 1 hour"),
                ]);
            });
        });
        self.model_catalog(ui);
        let e = &mut self.cfg.engine;
        let devices = &mut self.devices;
        card(ui, "Acceleration", |ui| {
            row(ui, "Accelerator", "", |ui| {
                choice(ui, "accel", &mut e.accelerator, &[("auto", "Auto"), ("gpu", "GPU (Vulkan)"), ("cpu", "CPU")]);
            });
            if e.accelerator != "cpu" {
                let devices = devices.get_or_insert_with(crate::engine::devices);
                row(ui, "GPU", "", |ui| {
                    let shown = devices
                        .iter()
                        .find(|(n, d)| !e.gpu_device.is_empty() && (n.contains(&e.gpu_device) || d.contains(&e.gpu_device)))
                        .map(|(_, d)| d.clone())
                        .unwrap_or_else(|| if e.gpu_device.is_empty() { "Automatic".into() } else { e.gpu_device.clone() });
                    egui::ComboBox::from_id_salt("gpu").selected_text(shown).width(CTRL_W).show_ui(ui, |ui| {
                        ui.selectable_value(&mut e.gpu_device, String::new(), "Automatic");
                        for (n, d) in devices.iter() {
                            if !n.to_lowercase().starts_with("cpu") {
                                ui.selectable_value(&mut e.gpu_device, d.clone(), d);
                            }
                        }
                    });
                });
            }
        });
    }

    /// Handy's catalog: download, use and delete models.
    fn model_catalog(&mut self, ui: &mut egui::Ui) {
        if self.catalog.is_empty() {
            self.catalog = catalog::entries();
        }
        // Collect finished downloads.
        let mut finished = Vec::new();
        for (id, d) in &self.downloads {
            match d.status() {
                catalog::Status::Done => finished.push((id.clone(), None)),
                catalog::Status::Failed(e) => finished.push((id.clone(), Some(e))),
                _ => {}
            }
        }
        for (id, err) in finished {
            self.downloads.remove(&id);
            match err {
                Some(e) => self.error = format!("Download failed: {e}"),
                None => self.models = config::available_models(),
            }
        }
        if !self.downloads.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        let show_all = self.show_all_models;
        let entries: Vec<catalog::Entry> = self
            .catalog
            .iter()
            .filter(|m| show_all || m.recommended || m.installed() || self.downloads.contains_key(&m.id))
            .cloned()
            .collect();
        let hidden = self.catalog.len() - entries.len();
        let mut action: Option<(&'static str, catalog::Entry)> = None;
        card(ui, "Available models", |ui| {
            for m in &entries {
                row_divider(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(54.0);
                    ui.vertical(|ui| {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&m.name).strong());
                            if m.recommended {
                                ui.label(RichText::new("Recommended").small().color(ui.visuals().selection.bg_fill));
                            }
                        });
                        let mut tags = vec![catalog::human_size(m.size)];
                        tags.push(match m.languages.len() {
                            0 => "any language".into(),
                            1 => m.languages[0].to_uppercase(),
                            n => format!("{n} languages"),
                        });
                        if m.caps.translate {
                            tags.push("translates".into());
                        }
                        if m.caps.streaming {
                            tags.push("streaming".into());
                        }
                        ui.label(RichText::new(tags.join("  ·  ")).small().color(hint_color(ui)));
                        if !m.description.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&m.description).small().color(hint_color(ui))).wrap());
                        }
                        ui.add_space(6.0);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(d) = self.downloads.get(&m.id) {
                            if ui.button("Cancel").clicked() {
                                action = Some(("cancel", m.clone()));
                            }
                            let frac = if d.total > 0 { d.received() as f32 / d.total as f32 } else { 0.0 };
                            let text = if d.status() == catalog::Status::Verifying {
                                "Verifying…".to_string()
                            } else {
                                format!("{:.0}%", frac * 100.0)
                            };
                            ui.add(egui::ProgressBar::new(frac.min(1.0)).desired_width(120.0).text(text));
                        } else if m.installed() {
                            if !m.in_hf_cache_only() && danger_button(ui, "Delete") {
                                action = Some(("delete", m.clone()));
                            }
                            if m.is_selected(&self.cfg.engine.model) {
                                ui.label(RichText::new("In use").color(Color32::from_rgb(80, 170, 90)));
                            } else if ui.button("Use").clicked() {
                                action = Some(("use", m.clone()));
                            }
                        } else if ui.button(format!("Download")).clicked() {
                            action = Some(("download", m.clone()));
                        }
                    });
                });
            }
            row_divider(ui);
            ui.horizontal(|ui| {
                ui.set_min_height(38.0);
                let label = if show_all { "Show fewer".to_string() } else { format!("Show all {} models", hidden + entries.len()) };
                if ui.button(label).clicked() {
                    self.show_all_models = !show_all;
                }
                ui.label(RichText::new("Catalog from Handy. Files go to the models folder.").small().color(hint_color(ui)));
            });
        });
        if let Some((what, m)) = action {
            match what {
                "download" => {
                    self.downloads.insert(m.id.clone(), catalog::Download::start(&m));
                }
                "cancel" => {
                    if let Some(d) = self.downloads.remove(&m.id) {
                        d.cancel();
                    }
                }
                "use" => self.cfg.engine.model = m.config_value(),
                "delete" => {
                    if let Err(e) = catalog::delete(&m) {
                        self.error = format!("Cannot delete: {e}");
                    }
                    self.models = config::available_models();
                }
                _ => {}
            }
        }
    }

    fn page_transcription(&mut self, ui: &mut egui::Ui) {
        let t = &mut self.cfg.transcription;
        let fillers = &mut self.fillers;
        let words = &mut self.words;
        card(ui, "Cleanup", |ui| {
            toggle(ui, "Voice activity detection", "Trims silence; takes with no speech skip the model.", &mut t.vad);
            if t.vad {
                row(ui, "VAD threshold", "Higher ignores more background noise.", |ui| {
                    ui.add(egui::Slider::new(&mut t.vad_threshold, 0.05..=0.95).fixed_decimals(2));
                });
            }
            toggle(ui, "Long-form chunking", "Splits long recordings at silences, for models without long-form support.", &mut t.chunk_long_audio);
            toggle(ui, "Remove filler words", "uh, uhm, hmm… and stutters like \"I I I\".", &mut t.remove_filler_words);
            if t.remove_filler_words {
                row(ui, "Extra filler words", "Comma-separated.", |ui| {
                    if text_field(ui, fillers, "like, you know").changed() {
                        t.custom_filler_words = split_list(fillers);
                    }
                });
            }
            toggle(ui, "Append trailing space", "Adds a space after each transcript.", &mut t.append_trailing_space);
        });
        card(ui, "Custom words", |ui| {
            row_wide(ui, "Words", "Names and jargon, comma-separated. Near misses get corrected to them.", |ui| {
                let edit = egui::TextEdit::multiline(words).desired_rows(3).desired_width(f32::INFINITY).hint_text("Kubernetes, Tauri, Handy");
                if ui.add(edit).changed() {
                    t.custom_words = split_list(words);
                }
            });
            row(ui, "Correction threshold", "0 corrects exact matches only; higher corrects looser matches.", |ui| {
                ui.add(egui::Slider::new(&mut t.word_correction_threshold, 0.0..=0.5).fixed_decimals(2));
            });
        });
    }

    fn page_output(&mut self, ui: &mut egui::Ui) {
        let o = &mut self.cfg.output;
        card(ui, "Pasting", |ui| {
            row(ui, "Paste method", "", |ui| {
                choice(ui, "paste", &mut o.paste_method, &[
                    ("ctrl_v", "Clipboard + Ctrl+V"),
                    ("ctrl_shift_v", "Clipboard + Ctrl+Shift+V"),
                    ("shift_insert", "Clipboard + Shift+Insert"),
                    ("direct", "Type the text"),
                    ("external_script", "External script"),
                    ("none", "Don't paste"),
                ]);
            });
            if o.paste_method == "external_script" {
                row(ui, "Script", "Gets the text as its first argument.", |ui| {
                    text_field(ui, &mut o.script, "path to the script");
                });
            }
            row(ui, "Clipboard", "", |ui| {
                choice(ui, "clip", &mut o.clipboard, &[("dont_modify", "Restore what was there"), ("copy", "Keep the transcript")]);
            });
        });
        card(ui, "Timing", |ui| {
            row(ui, "Delay before pasting", "", |ui| {
                number(ui, &mut o.paste_delay_ms, 0..=2000, "ms");
            });
            row(ui, "Delay before restoring the clipboard", "Raise it if apps paste your old clipboard.", |ui| {
                number(ui, &mut o.paste_delay_after_ms, 0..=5000, "ms");
            });
        });
        card(ui, "Auto-submit", |ui| {
            toggle(ui, "Auto-submit", "Presses a key after pasting, to send the message.", &mut o.auto_submit);
            if o.auto_submit {
                row(ui, "Submit key", "", |ui| {
                    choice(ui, "submit", &mut o.auto_submit_key, &[("enter", "Enter"), ("ctrl_enter", "Ctrl+Enter"), ("shift_enter", "Shift+Enter")]);
                });
            }
        });
    }

    fn page_post(&mut self, ui: &mut egui::Ui) {
        let pp = &mut self.cfg.post_process;
        let names: Vec<String> = pp.providers.iter().map(|p| p.name.clone()).collect();
        card(ui, "Setup", |ui| {
            toggle(ui, "Enabled", "Turns on the transcribe + post-process shortcut.", &mut pp.enabled);
            row(ui, "Provider", "Used by the shortcut and the tray menu.", |ui| {
                egui::ComboBox::from_id_salt("provider").selected_text(pp.provider.clone()).width(CTRL_W).show_ui(ui, |ui| {
                    for n in &names {
                        ui.selectable_value(&mut pp.provider, n.clone(), n);
                    }
                });
            });
            row(ui, "Timeout", "", |ui| {
                number(ui, &mut pp.timeout_secs, 1..=600, "s");
            });
        });

        let edit_provider = &mut self.edit_provider;
        let command = &mut self.command;
        if let Some(rx) = &self.models_rx {
            match rx.try_recv() {
                Ok(Ok(list)) => {
                    self.provider_models = list;
                    self.models_rx = None;
                }
                Ok(Err(e)) => {
                    self.error = format!("Cannot list models: {e}");
                    self.models_rx = None;
                }
                Err(_) => ui.ctx().request_repaint_after(Duration::from_millis(200)),
            }
        }
        let models_rx = &mut self.models_rx;
        let provider_models = &mut self.provider_models;
        card(ui, "Providers", |ui| {
            row(ui, "Edit provider", "", |ui| {
                if ui.add_enabled(pp.providers.len() > 1, egui::Button::new("Remove")).clicked() {
                    pp.providers.remove(*edit_provider);
                    *edit_provider = 0;
                    *command = pp.providers[0].command.join("\n");
                }
                if ui.button("Add").clicked() {
                    pp.providers.push(Provider { name: format!("provider {}", pp.providers.len() + 1), kind: "command".into(), ..Default::default() });
                    *edit_provider = pp.providers.len() - 1;
                    command.clear();
                }
                egui::ComboBox::from_id_salt("edit_provider")
                    .selected_text(names.get(*edit_provider).cloned().unwrap_or_default())
                    .width(CTRL_W - 130.0)
                    .show_ui(ui, |ui| {
                        for (i, n) in names.iter().enumerate() {
                            if ui.selectable_label(*edit_provider == i, n).clicked() {
                                *edit_provider = i;
                                *command = pp.providers[i].command.join("\n");
                            }
                        }
                    });
            });
            if let Some(p) = pp.providers.get_mut(*edit_provider) {
                let was = p.name.clone();
                row(ui, "Name", "", |ui| {
                    text_field(ui, &mut p.name, "");
                });
                if p.name != was && pp.provider == was {
                    pp.provider = p.name.clone();
                }
                row(ui, "Kind", "", |ui| {
                    choice(ui, "kind", &mut p.kind, &[
                        ("command", "Command or script"),
                        ("openai", "OpenAI-compatible API"),
                        ("anthropic", "Anthropic API"),
                    ]);
                });
                if p.kind == "command" {
                    row_wide(ui, "Command", "One argument per line. The prompt goes to stdin, the reply comes from stdout; no console window.", |ui| {
                        let edit = egui::TextEdit::multiline(command).code_editor().desired_rows(3).desired_width(f32::INFINITY);
                        if ui.add(edit).changed() {
                            p.command = command.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
                        }
                    });
                } else {
                    row(ui, "Base URL", "", |ui| {
                        text_field(ui, &mut p.base_url, "https://api.example.com/v1");
                    });
                    row(ui, "Model", "", |ui| {
                        ui.horizontal(|ui| {
                            ui.set_width(CTRL_W);
                            let busy = models_rx.is_some();
                            let b = egui::Button::new(if busy { "…" } else { "Fetch" });
                            if ui.add_enabled_ui(!busy, |ui| ui.add_sized([56.0, 30.0], b)).inner.on_hover_text("List the models this provider offers.").clicked() {
                                let (tx, rx) = mpsc::channel();
                                let prov = p.clone();
                                std::thread::spawn(move || {
                                    let _ = tx.send(postprocess::list_models(&prov));
                                });
                                *models_rx = Some(rx);
                                provider_models.clear();
                            }
                            ui.add_sized([CTRL_W - 64.0, 30.0], egui::TextEdit::singleline(&mut p.model).hint_text("model name").margin(vec2(8.0, 6.0)));
                        });
                    });
                    if !provider_models.is_empty() {
                        let list = &*provider_models;
                        row(ui, "Available models", &format!("{} found", list.len()), |ui| {
                            egui::ComboBox::from_id_salt("pmodels").selected_text(p.model.clone()).width(CTRL_W).show_ui(ui, |ui| {
                                for m in list {
                                    ui.selectable_value(&mut p.model, m.clone(), m);
                                }
                            });
                        });
                    }
                    row(ui, "API key", "Or %ENV_VAR% to read it from the environment.", |ui| {
                        ui.add_sized([CTRL_W, 30.0], egui::TextEdit::singleline(&mut p.api_key).password(true).margin(vec2(8.0, 6.0)));
                    });
                }
            }
        });

        let edit_prompt = &mut self.edit_prompt;
        let prompt_names: Vec<String> = pp.prompts.iter().map(|p| p.name.clone()).collect();
        card(ui, "Prompts", |ui| {
            row(ui, "Edit prompt", "", |ui| {
                if ui.add_enabled(pp.prompts.len() > 1, egui::Button::new("Remove")).clicked() {
                    pp.prompts.remove(*edit_prompt);
                    *edit_prompt = 0;
                }
                if ui.button("Add").clicked() {
                    pp.prompts.push(Prompt { name: format!("Prompt {}", pp.prompts.len() + 1), text: "${output}".into() });
                    *edit_prompt = pp.prompts.len() - 1;
                }
                egui::ComboBox::from_id_salt("edit_prompt")
                    .selected_text(prompt_names.get(*edit_prompt).cloned().unwrap_or_default())
                    .width(CTRL_W - 130.0)
                    .show_ui(ui, |ui| {
                        for (i, n) in prompt_names.iter().enumerate() {
                            ui.selectable_value(edit_prompt, i, n);
                        }
                    });
            });
            if let Some(p) = pp.prompts.get_mut(*edit_prompt) {
                let was = p.name.clone();
                let mut active = pp.selected_prompt == p.name;
                row(ui, "Name", "", |ui| {
                    text_field(ui, &mut p.name, "");
                });
                toggle(ui, "Use this prompt", "The one post-processing runs.", &mut active);
                if active || pp.selected_prompt == was {
                    pp.selected_prompt = p.name.clone();
                }
                row_wide(ui, "Text", "${output} becomes the transcript.", |ui| {
                    ui.add(egui::TextEdit::multiline(&mut p.text).desired_rows(8).desired_width(f32::INFINITY));
                });
            }
        });

        card(ui, "Try it", |ui| {
            row_wide(ui, "Sample transcript", "Runs the selected provider and prompt on this text.", |ui| {
                ui.horizontal(|ui| {
                    let running = self.test_rx.is_some();
                    let w = ui.available_width() - 90.0;
                    ui.add_sized([w, 30.0], egui::TextEdit::singleline(&mut self.test_input).margin(vec2(8.0, 6.0)));
                    let label = if running { "Running…" } else { "Run" };
                    if ui.add_enabled(!running, egui::Button::new(label).min_size(vec2(82.0, 30.0))).clicked() {
                        let (tx, rx) = mpsc::channel();
                        let cfg = self.cfg.clone();
                        let input = self.test_input.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(postprocess::run(&cfg, &input).unwrap_or_else(|e| format!("Failed: {e}")));
                        });
                        self.test_rx = Some(rx);
                    }
                });
                if let Some(rx) = &self.test_rx {
                    if let Ok(out) = rx.try_recv() {
                        self.test_output = out;
                        self.test_rx = None;
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(200));
                }
                if !self.test_output.is_empty() {
                    ui.add_space(4.0);
                    ui.label(&self.test_output);
                }
            });
        });
    }

    fn page_history(&mut self, ui: &mut egui::Ui) {
        let out_dev = self.cfg.audio.output_device.clone();
        let h = &mut self.cfg.history;
        card(ui, "Retention", |ui| {
            row(ui, "Entries to keep", "", |ui| {
                number(ui, &mut h.limit, 0..=1000, "");
            });
            row(ui, "Keep recordings", "Saves each take as a .wav beside its transcript.", |ui| {
                choice(ui, "keep", &mut h.keep_recordings, &[
                    ("never", "Never"),
                    ("preserve_limit", "As long as the entry"),
                    ("3d", "3 days"),
                    ("2w", "2 weeks"),
                    ("3m", "3 months"),
                ]);
            });
        });
        // A transcription running in a child process: (entry time or "" for a file, result).
        if let Some((target, rx)) = &self.job {
            match rx.try_recv() {
                Ok(r) => {
                    match (r, target.is_empty()) {
                        (Ok(t), true) => self.file_result = t,
                        (Ok(t), false) => {
                            history::set_text(target, &t);
                            self.history = history::entries();
                        }
                        (Err(e), _) => self.error = format!("Transcription failed: {e}"),
                    }
                    self.job = None;
                }
                Err(_) => ui.ctx().request_repaint_after(Duration::from_millis(250)),
            }
        }
        let busy = self.job.is_some();
        let mut start: Option<(String, std::path::PathBuf)> = None;
        let file_path = &mut self.file_path;
        let file_result = &self.file_result;
        card(ui, "Transcribe a file", |ui| {
            row_wide(ui, "Audio file", "A .wav file, transcribed with the current model and settings.", |ui| {
                ui.horizontal(|ui| {
                    let label = if busy { "Working…" } else { "Transcribe" };
                    let w = ui.available_width() - 110.0;
                    ui.add_sized([w, 30.0], egui::TextEdit::singleline(file_path).hint_text("C:\\path\\audio.wav").margin(vec2(8.0, 6.0)));
                    let go = ui.add_enabled_ui(!busy && !file_path.trim().is_empty(), |ui| ui.add_sized([100.0, 30.0], egui::Button::new(label))).inner;
                    if go.clicked() {
                        start = Some((String::new(), file_path.trim().trim_matches('"').into()));
                    }
                });
                if !file_result.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(file_result).color(ui.visuals().strong_text_color())).wrap());
                    });
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(file_result.clone());
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("RECENT").small().strong().weak());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if danger_button(ui, "Clear all") {
                    history::clear();
                    self.history.clear();
                }
                if ui.button("Open recordings").clicked() {
                    let _ = std::fs::create_dir_all(history::recordings_dir());
                    util::open_path(&history::recordings_dir());
                }
                if ui.button("Refresh").clicked() {
                    self.history = history::entries();
                }
            });
        });
        ui.add_space(4.0);
        let mut delete = None;
        let mut star = None;
        for (time, text) in &self.history {
            let is_starred = self.starred.contains(time);
            egui::Frame::new()
                .fill(card_fill(ui))
                .stroke(Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color.gamma_multiply(0.6)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(friendly_time(time)).small().color(hint_color(ui)));
                        if is_starred {
                            ui.label(RichText::new("Starred").small().color(Color32::from_rgb(220, 160, 40)));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Delete").clicked() {
                                delete = Some(time.clone());
                            }
                            let tip = "Starred entries are never pruned.";
                            if ui.small_button(if is_starred { "Unstar" } else { "Star" }).on_hover_text(tip).clicked() {
                                star = Some((time.clone(), !is_starred));
                            }
                            if ui.small_button("Copy").clicked() {
                                ui.ctx().copy_text(text.clone());
                            }
                            if let Some(wav) = history::recording(time) {
                                let retry = ui.add_enabled(!busy, egui::Button::new("Retry").small());
                                if retry.on_hover_text("Transcribe the recording again with the current model.").clicked() {
                                    start = Some((time.clone(), wav.clone()));
                                }
                                if ui.small_button("Play").clicked() {
                                    sound::play_file(&wav, &out_dev);
                                }
                            }
                        });
                    });
                    ui.label(RichText::new(text).color(ui.visuals().strong_text_color()));
                });
            ui.add_space(8.0);
        }
        if let Some(t) = delete {
            history::delete(&t);
            self.history = history::entries();
            self.starred = history::starred();
        }
        if let Some((target, wav)) = start {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(history::transcribe_file(&wav));
            });
            self.job = Some((target, rx));
            self.file_result.clear();
        }
        if let Some((t, on)) = star {
            history::set_starred(&t, on);
            self.starred = history::starred();
        }
        if self.history.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Nothing yet. Your transcripts show up here.").weak()));
        }
    }

    fn page_advanced(&mut self, ui: &mut egui::Ui) {
        card(ui, "Logging", |ui| {
            row(ui, "Log level", "", |ui| {
                choice(ui, "log", &mut self.cfg.app.log_level, &[("error", "Errors only"), ("info", "Info"), ("debug", "Debug")]);
            });
            row(ui, "Log file", "", |ui| {
                if ui.button("Open").clicked() {
                    util::open_path(&util::log_path());
                }
            });
            toggle(ui, "Show the log here", "The latest lines, updated live.", &mut self.show_log);
            if self.show_log {
                let text = std::fs::read_to_string(util::log_path()).unwrap_or_default();
                let lines: Vec<&str> = text.lines().collect();
                let tail = lines[lines.len().saturating_sub(200)..].join("\n");
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(260.0).stick_to_bottom(true).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(tail).monospace().small()).wrap());
                        });
                    });
                ui.add_space(8.0);
            }
        });
        card(ui, "Files", |ui| {
            row(ui, "Config file", &Config::path().display().to_string(), |ui| {
                if ui.button("Open").clicked() {
                    util::open_path(&Config::path());
                }
            });
            row(ui, "Data folder", "History, recordings and the log.", |ui| {
                if ui.button("Open").clicked() {
                    util::open_path(&Config::dir());
                }
            });
        });
        card(ui, "Reset", |ui| {
            row(ui, "Reset all settings", "Puts every setting back to its default.", |ui| {
                if danger_button(ui, "Reset") {
                    self.cfg = Config::default();
                    self.sync_buffers();
                }
            });
        });
        card(ui, "About", |ui| {
            row(ui, &format!("hasty {}", env!("CARGO_PKG_VERSION")), "Local push-to-talk dictation. A small-footprint Handy clone.", |ui| {
                ui.hyperlink_to("GitHub", "https://github.com/chrisfls/hasty");
            });
        });
    }
}

// ----------------------------------------------------------------- window

/// A full-width, left-aligned nav entry.
fn nav_item(ui: &mut egui::Ui, selected: bool, text: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let v = ui.visuals();
    let fill = if selected {
        v.selection.bg_fill.gamma_multiply(0.35)
    } else if resp.hovered() {
        v.widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 7.0, fill);
    if selected {
        let bar = egui::Rect::from_min_size(rect.left_top() + vec2(0.0, 8.0), vec2(3.0, rect.height() - 16.0));
        ui.painter().rect_filled(bar, 2.0, v.selection.bg_fill);
    }
    let color = if selected { v.strong_text_color() } else { v.text_color() };
    ui.painter().text(rect.left_center() + vec2(14.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(14.0), color);
    resp.clicked()
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.reload_if_changed();
        if self.applied_theme != self.cfg.app.theme {
            self.applied_theme = self.cfg.app.theme.clone();
            ui.ctx().set_theme(match self.applied_theme.as_str() {
                "light" => egui::ThemePreference::Light,
                "dark" => egui::ThemePreference::Dark,
                _ => egui::ThemePreference::System,
            });
        }
        let dark = ui.visuals().dark_mode;
        egui::Panel::left("nav")
            .exact_size(NAV_W)
            .resizable(false)
            .frame(egui::Frame::new().fill(nav_fill(dark)).inner_margin(Margin::symmetric(10, 14)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new("hasty").size(22.0).strong());
                });
                ui.add_space(14.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for (p, name, _) in PAGES {
                    if nav_item(ui, self.page == p, name) {
                        self.page = p;
                        self.capturing = None;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if nav_item(ui, false, "Edit as text…") {
                        util::open_path(&Config::path());
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(page_fill(dark)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let w = (ui.available_width() - 48.0).min(MAX_W);
                    let pad = ((ui.available_width() - w) / 2.0).max(24.0);
                    ui.horizontal_top(|ui| {
                        ui.add_space(pad);
                        ui.vertical(|ui| {
                            ui.set_width(w);
                            ui.add_space(22.0);
                            let title = PAGES.iter().find(|(p, ..)| *p == self.page).map(|(_, n, _)| *n).unwrap_or("");
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(title).heading().strong());
                                // A quiet "Saved" that fades out, so changes feel acknowledged.
                                if let Some(at) = self.saved_at {
                                    let age = at.elapsed().as_secs_f32();
                                    if age < 2.0 {
                                        let a = (1.0 - (age - 1.2).max(0.0) / 0.8).clamp(0.0, 1.0);
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let c = Color32::from_rgb(80, 170, 90).gamma_multiply(a);
                                            ui.label(RichText::new("Saved").small().color(c));
                                        });
                                        ui.ctx().request_repaint();
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            if !self.error.is_empty() {
                                egui::Frame::new()
                                    .fill(Color32::from_rgba_unmultiplied(225, 85, 75, 40))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.colored_label(Color32::from_rgb(225, 85, 75), &self.error);
                                    });
                                ui.add_space(8.0);
                            }
                            match self.page {
                                Page::General => self.page_general(ui),
                                Page::Audio => self.page_audio(ui),
                                Page::Model => self.page_model(ui),
                                Page::Transcription => self.page_transcription(ui),
                                Page::Output => self.page_output(ui),
                                Page::PostProcess => self.page_post(ui),
                                Page::History => self.page_history(ui),
                                Page::Advanced => self.page_advanced(ui),
                            }
                            ui.add_space(24.0);
                        });
                    });
                });
            });
        self.save();
        // Notice edits made in a text editor.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

/// Opens the panel; `page` is a page key such as "model" ("general" if absent).
pub fn run(page: Option<&str>) {
    if !util::single_instance_named("hasty-settings") {
        return;
    }
    let page = PAGES.iter().find(|(_, _, k)| Some(*k) == page).map(|(p, ..)| *p).unwrap_or(Page::General);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([900.0, 660.0])
            .with_min_inner_size([680.0, 440.0]),
        ..Default::default()
    };
    let creator: eframe::AppCreator = Box::new(move |cc| {
        style(&cc.egui_ctx);
        Ok(Box::new(App::new(page)))
    });
    if let Err(e) = eframe::run_native(TITLE, options, creator) {
        crate::log!("settings panel failed: {e}");
    }
    // Without a tray icon, closing the panel quits hasty, as in Handy.
    crate::ipc::send(crate::ipc::Command::PanelClosed);
}
