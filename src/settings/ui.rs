//! The panel's look and its small widgets: theme colours, cards, rows,
//! switches, segmented controls and chips. Labels go through `tr`, so every
//! widget shows the interface language.

use std::cell::Cell;

use eframe::egui::{self, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke, TextStyle, Visuals};

use crate::i18n;

pub const ACCENT: Color32 = Color32::from_rgb(0xe0, 0x62, 0x9e);
pub const DANGER: Color32 = Color32::from_rgb(229, 72, 77);
pub const GOOD: Color32 = Color32::from_rgb(76, 175, 80);
/// Width of the control column on the right of each row.
pub const CTRL_W: f32 = 240.0;
pub const UNIT_W: f32 = 22.0;

// ------------------------------------------------------------------ text

/// The interface-language text for `s`, ready to draw.
pub fn tr(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    i18n::visual(&i18n::t(s))
}

/// `tr` with {{name}} placeholders filled in.
pub fn trf(s: &str, args: &[(&str, &str)]) -> String {
    i18n::visual(&i18n::tf(s, args))
}

// ------------------------------------------------------------- direction

/// Whether the panel reads right to left (Arabic, Hebrew). Then rows start
/// on the right and the nav sits on the right, as in Handy.
pub fn rtl() -> bool {
    i18n::is_rtl()
}

/// The side lines start on.
pub fn start() -> Align {
    if rtl() { Align::Max } else { Align::Min }
}

/// The side lines end on.
pub fn end() -> Align {
    if rtl() { Align::Min } else { Align::Max }
}

/// Items in reading order.
pub fn lead(v: Align) -> Layout {
    if rtl() { Layout::right_to_left(v) } else { Layout::left_to_right(v) }
}

/// Items from the far end of the line, for controls at the end of a row.
pub fn trail(v: Align) -> Layout {
    if rtl() { Layout::left_to_right(v) } else { Layout::right_to_left(v) }
}

/// `ui.vertical`, aligned to the side lines start on. Inside it,
/// `ui.horizontal` also follows the reading direction.
pub fn column<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
    ui.scope_builder(egui::UiBuilder::new().layout(Layout::top_down(start())), add)
}

/// Wrapped text. A right-to-left string is already in display order (see
/// `i18n::visual`), so egui breaks it from its logical end; the rows of each
/// paragraph are put back in reading order and aligned to the right.
pub fn wrapped(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>, selectable: bool) -> egui::Response {
    let text = text.into();
    if !i18n::has_rtl(text.text()) {
        return ui.add(egui::Label::new(text).selectable(selectable).wrap());
    }
    let galley = text.into_galley(ui, Some(egui::TextWrapMode::Wrap), ui.available_width(), TextStyle::Body);
    let mut g = (*galley).clone();
    let width = g.rect.width();
    let ys: Vec<f32> = g.rows.iter().map(|r| r.pos.y).collect();
    let mut start = 0;
    for i in 0..g.rows.len() {
        if g.rows[i].ends_with_newline || i + 1 == g.rows.len() {
            g.rows[start..=i].reverse();
            start = i + 1;
        }
    }
    for (r, y) in g.rows.iter_mut().zip(ys) {
        r.pos.y = y;
        r.pos.x = width - r.row.size.x;
    }
    ui.add(egui::Label::new(std::sync::Arc::new(g)).selectable(false))
}

/// A label: a `&str` literal is translated, a `String` is shown as is.
pub trait Txt {
    fn txt(self) -> String;
}

impl Txt for &str {
    fn txt(self) -> String {
        tr(self)
    }
}

impl Txt for String {
    fn txt(self) -> String {
        self
    }
}

impl Txt for &String {
    fn txt(self) -> String {
        self.clone()
    }
}

// --------------------------------------------------------------- palette

pub struct Pal {
    pub page: Color32,
    pub nav: Color32,
    pub card: Color32,
    pub stroke: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub link: Color32,
}

pub fn pal(dark: bool) -> Pal {
    if dark {
        Pal {
            page: Color32::from_rgb(28, 27, 31),
            nav: Color32::from_rgb(22, 21, 24),
            card: Color32::from_rgb(38, 37, 42),
            stroke: Color32::from_rgb(58, 56, 64),
            text: Color32::from_rgb(232, 230, 235),
            weak: Color32::from_rgb(160, 156, 168),
            link: ACCENT,
        }
    } else {
        Pal {
            page: Color32::from_rgb(246, 244, 247),
            nav: Color32::from_rgb(238, 235, 240),
            card: Color32::WHITE,
            stroke: Color32::from_rgb(226, 222, 230),
            text: Color32::from_rgb(31, 29, 34),
            weak: Color32::from_rgb(107, 102, 114),
            link: Color32::from_rgb(0xc2, 0x42, 0x7f),
        }
    }
}

pub fn p(ui: &egui::Ui) -> Pal {
    pal(ui.visuals().dark_mode)
}

pub fn weak(ui: &egui::Ui) -> Color32 {
    p(ui).weak
}

pub fn visuals(dark: bool) -> Visuals {
    let p = pal(dark);
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.page;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.stroke);
    v.extreme_bg_color = if dark { Color32::from_rgb(30, 29, 34) } else { Color32::WHITE };
    v.faint_bg_color = if dark { Color32::from_rgb(33, 32, 37) } else { Color32::from_rgb(250, 248, 251) };
    v.hyperlink_color = p.link;
    v.weak_text_color = Some(p.weak);
    if dark {
        v.selection.bg_fill = Color32::from_rgb(120, 42, 82);
        v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(255, 196, 224));
    } else {
        v.selection.bg_fill = Color32::from_rgb(250, 212, 230);
        v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(0xa8, 0x2e, 0x69));
    }
    let base = if dark { Color32::from_rgb(48, 46, 53) } else { Color32::from_rgb(240, 237, 243) };
    let hover = if dark { Color32::from_rgb(60, 58, 66) } else { Color32::from_rgb(228, 224, 232) };
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.card;
    w.noninteractive.weak_bg_fill = p.card;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.stroke);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.bg_fill = base;
    w.inactive.weak_bg_fill = base;
    w.inactive.bg_stroke = Stroke::new(1.0, p.stroke);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    for x in [&mut w.hovered, &mut w.active, &mut w.open] {
        x.bg_fill = hover;
        x.weak_bg_fill = hover;
        x.bg_stroke = Stroke::new(1.0, ACCENT);
        x.fg_stroke = Stroke::new(1.0, p.text);
    }
    for x in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        x.corner_radius = CornerRadius::same(7);
        x.expansion = 0.0;
    }
    v.handle_shape = egui::style::HandleShape::Circle;
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.slider_trailing_fill = true;
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v
}

pub fn style(ctx: &egui::Context) {
    ctx.set_visuals_of(egui::Theme::Dark, visuals(true));
    ctx.set_visuals_of(egui::Theme::Light, visuals(false));
    ctx.all_styles_mut(|s| {
        use egui::FontFamily::Proportional;
        s.text_styles = [
            (TextStyle::Heading, FontId::new(22.0, Proportional)),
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
        s.spacing.slider_rail_height = 4.0;
        s.spacing.scroll.bar_width = 8.0;
        s.spacing.tooltip_width = 320.0;
    });
}

// ----------------------------------------------------------------- cards

thread_local! {
    /// Whether the next row is the first in its card (no divider above it).
    static FIRST: Cell<bool> = const { Cell::new(true) };
}

/// A titled group of rows.
pub fn card(ui: &mut egui::Ui, title: impl Txt, add: impl FnOnce(&mut egui::Ui)) {
    let title = title.txt();
    if !title.is_empty() {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(RichText::new(title.to_uppercase()).small().strong().color(weak(ui)));
        });
        ui.add_space(2.0);
    }
    let pl = p(ui);
    egui::Frame::new()
        .fill(pl.card)
        .stroke(Stroke::new(1.0, pl.stroke))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            FIRST.set(true);
            add(ui);
        });
    ui.add_space(16.0);
}

/// A plain frame like a card's, for lists that are not rows.
pub fn panel_frame(ui: &egui::Ui) -> egui::Frame {
    let pl = p(ui);
    egui::Frame::new().fill(pl.card).stroke(Stroke::new(1.0, pl.stroke)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(14))
}

/// A thin line between rows in a card; none above the first one.
pub fn divider(ui: &mut egui::Ui) {
    if !FIRST.replace(false) {
        let r = ui.available_rect_before_wrap();
        let c = p(ui).stroke;
        ui.painter().hline(r.left()..=r.right(), r.top(), Stroke::new(1.0, c));
    }
}

/// A small circled "i"; hovering it shows `text`.
pub fn info(ui: &mut egui::Ui, text: &str) {
    if text.is_empty() {
        return;
    }
    let (rect, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    let c = if resp.hovered() { ACCENT } else { weak(ui) };
    ui.painter().circle_stroke(rect.center(), 7.0, Stroke::new(1.2, c));
    ui.painter().text(rect.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, "i", FontId::proportional(10.5), c);
    resp.on_hover_ui(|ui| {
        ui.set_max_width(320.0);
        wrapped(ui, text, false);
    });
}

/// Label and info icon on the left, the control right-aligned.
pub fn row(ui: &mut egui::Ui, label: impl Txt, desc: impl Txt, add: impl FnOnce(&mut egui::Ui)) {
    let (label, desc) = (label.txt(), desc.txt());
    divider(ui);
    let w = ui.available_width();
    ui.allocate_ui_with_layout(vec2(w, 46.0), lead(Align::Center), |ui| {
        ui.set_min_size(vec2(w, 46.0));
        ui.label(RichText::new(label).strong());
        info(ui, &desc);
        ui.with_layout(trail(Align::Center), add);
    });
}

/// Label on top, a full-width control below (text areas, lists).
pub fn row_wide(ui: &mut egui::Ui, label: impl Txt, desc: impl Txt, add: impl FnOnce(&mut egui::Ui)) {
    let (label, desc) = (label.txt(), desc.txt());
    divider(ui);
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).strong());
        info(ui, &desc);
    });
    ui.add_space(2.0);
    add(ui);
    ui.add_space(10.0);
}

/// A line of secondary text inside a card, under the row it explains.
pub fn note(ui: &mut egui::Ui, text: impl Txt) {
    let text = text.txt();
    let c = weak(ui);
    wrapped(ui, RichText::new(text).small().color(c), false);
}

// --------------------------------------------------------------- controls

/// An iOS-style switch.
pub fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    let mut resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let r = rect.height() / 2.0;
    let off = if ui.visuals().dark_mode { Color32::from_rgb(70, 67, 76) } else { Color32::from_rgb(214, 209, 219) };
    let fill = off.lerp_to_gamma(ACCENT, t);
    ui.painter().rect_filled(rect, r, fill);
    // The knob moves toward the end of the line, as Handy's does in RTL.
    let x = egui::emath::lerp((rect.left() + r)..=(rect.right() - r), if rtl() { 1.0 - t } else { t });
    let knob = if resp.hovered() { Color32::WHITE } else { Color32::from_gray(248) };
    ui.painter().circle_filled(egui::pos2(x, rect.center().y + 0.5), r - 3.0, Color32::from_black_alpha(40));
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), r - 3.0, knob);
    resp
}

pub fn toggle(ui: &mut egui::Ui, label: impl Txt, desc: impl Txt, v: &mut bool) -> bool {
    let mut changed = false;
    row(ui, label, desc, |ui| {
        changed = switch(ui, v).changed();
    });
    changed
}

/// Side-by-side options, the selected one filled. `opts`: (value, label,
/// tooltip); labels and tooltips are translated.
pub fn segmented(ui: &mut egui::Ui, value: &mut String, opts: &[(&str, &str, &str)]) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(CTRL_W, 30.0), Sense::hover());
    let pl = p(ui);
    let base = ui.visuals().widgets.inactive.bg_fill;
    ui.painter().rect(rect, 8.0, base, Stroke::new(1.0, pl.stroke), egui::StrokeKind::Inside);
    let n = opts.len().max(1) as f32;
    let w = (rect.width() - 4.0) / n;
    let mut changed = false;
    for (i, (v, label, tip)) in opts.iter().enumerate() {
        let slot = if rtl() { opts.len() - 1 - i } else { i };
        let r = egui::Rect::from_min_size(rect.left_top() + vec2(2.0 + w * slot as f32, 2.0), vec2(w, rect.height() - 4.0));
        let id = ui.scope_id().with(("seg", *v, i));
        let mut resp = ui.interact(r, id, Sense::click());
        if !tip.is_empty() {
            resp = resp.on_hover_text(tr(tip));
        }
        let selected = value == v;
        if resp.clicked() && !selected {
            *value = v.to_string();
            changed = true;
        }
        let t = ui.ctx().animate_bool_responsive(id, selected);
        if t > 0.0 {
            ui.painter().rect_filled(r, 6.0, ACCENT.gamma_multiply(t));
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 6.0, ui.visuals().widgets.hovered.bg_fill);
        }
        let color = if selected { Color32::WHITE } else { pl.text };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, tr(label), FontId::proportional(13.0), color);
    }
    changed
}

/// A drop-down of fixed options; labels are translated.
pub fn choice(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[(&str, &str)]) -> bool {
    let shown = options.iter().find(|(v, _)| v == value).map(|(_, l)| tr(l)).unwrap_or_else(|| value.clone());
    let before = value.clone();
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(CTRL_W).show_ui(ui, |ui| {
        for (v, l) in options {
            ui.selectable_value(value, v.to_string(), tr(l));
        }
    });
    *value != before
}

pub fn text_field(ui: &mut egui::Ui, value: &mut String, hint: &str) -> egui::Response {
    ui.add_sized([CTRL_W, 30.0], egui::TextEdit::singleline(value).hint_text(hint).margin(vec2(8.0, 6.0)))
}

/// A number box with its unit outside the box.
pub fn number<T: egui::emath::Numeric>(ui: &mut egui::Ui, v: &mut T, range: std::ops::RangeInclusive<T>, unit: &str) {
    let c = weak(ui);
    ui.add_sized([UNIT_W.max(unit.chars().count() as f32 * 7.5), 30.0], egui::Label::new(RichText::new(unit).color(c)));
    ui.add_sized([96.0, 30.0], egui::DragValue::new(v).range(range).speed(1.0)).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
}

/// A slider with its value shown beside it.
pub fn slider(ui: &mut egui::Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, shown: String) {
    let c = weak(ui);
    ui.add_sized([44.0, 30.0], egui::Label::new(RichText::new(shown).color(c)));
    ui.add(egui::Slider::new(v, range).show_value(false));
}

pub fn danger_button(ui: &mut egui::Ui, text: impl Txt) -> bool {
    ui.add(egui::Button::new(RichText::new(text.txt()).color(DANGER))).clicked()
}

pub fn accent_button(ui: &mut egui::Ui, text: impl Txt) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text.txt()).color(Color32::WHITE).strong()).fill(ACCENT).stroke(Stroke::NONE))
}

/// A frameless icon button with a tooltip.
pub fn icon_button(ui: &mut egui::Ui, icon: &str, tip: String) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(icon).size(15.0)).frame(false).min_size(vec2(26.0, 26.0))).on_hover_text(tip)
}

/// A small rounded tag.
pub fn chip(ui: &mut egui::Ui, text: impl Txt, color: Color32) -> egui::Response {
    let text = text.txt();
    egui::Frame::new()
        .fill(color.gamma_multiply(0.18))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(7, 1))
        .show(ui, |ui| ui.label(RichText::new(text).small().color(color)))
        .response
}

/// A removable chip: returns true when its × was clicked.
pub fn removable_chip(ui: &mut egui::Ui, text: &str, tip: String) -> bool {
    let mut removed = false;
    let fill = ui.visuals().widgets.inactive.bg_fill;
    let stroke = p(ui).stroke;
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(if rtl() { Margin { left: 4, right: 10, top: 2, bottom: 2 } } else { Margin { left: 10, right: 4, top: 2, bottom: 2 } })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(text);
            let b = egui::Button::new(RichText::new("×").small()).frame(false).min_size(vec2(18.0, 18.0)); // no-tr
            removed = ui.add(b).on_hover_text(tip).clicked();
        });
    removed
}

/// A file path cut to fit the control column, keeping its end (the part
/// that tells folders apart); the whole of it on hover.
pub fn path_label(ui: &mut egui::Ui, path: &std::path::Path) -> egui::Response {
    let full = path.display().to_string();
    let font = FontId::monospace(11.5);
    let char_w = ui.fonts_mut(|f| f.glyph_width(&font, 'a')).max(1.0);
    let max = ((CTRL_W - 70.0) / char_w) as usize;
    let n = full.chars().count();
    let shown = if n > max { format!("…{}", full.chars().skip(n - max + 1).collect::<String>()) } else { full.clone() };
    ui.add(egui::Label::new(RichText::new(shown).font(font).color(weak(ui))).selectable(false)).on_hover_text(full)
}

/// Section title inside a page (not a card).
pub fn section(ui: &mut egui::Ui, title: impl Txt) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(RichText::new(title.txt().to_uppercase()).small().strong().color(weak(ui)));
    });
    ui.add_space(2.0);
}

/// "ctrl+shift+space" → "Ctrl + Shift + Space".
pub fn pretty_keys(s: &str) -> String {
    s.split('+')
        .map(|k| {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// "ctrl+shift+space" from an egui key event.
pub fn combo_name(key: egui::Key, m: egui::Modifiers) -> String {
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

pub fn short_model(m: &str) -> String {
    m.rsplit(['/', '\\']).next().unwrap_or(m).trim_end_matches(".gguf").to_string()
}
