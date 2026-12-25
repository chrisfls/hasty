//! The panel's look and its small widgets: theme colours, cards, rows,
//! switches, segmented controls and chips. Labels go through `tr`, so every
//! widget shows the interface language.

use std::cell::{Cell, RefCell};

use eframe::egui::{self, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Margin, RichText, Role, Sense, Stroke, TextStyle, Visuals, WidgetInfo};

use super::icons::{self, Icon};
use crate::i18n;

// For lines, dots and tints. Text in these colours goes through `ink`, and
// white text sits on the two fills, so all of it stays readable.
pub const ACCENT: Color32 = Color32::from_rgb(0xe0, 0x62, 0x9e);
pub const DANGER: Color32 = Color32::from_rgb(229, 72, 77);
pub const WARNING: Color32 = Color32::from_rgb(214, 160, 30);
pub const GOOD: Color32 = Color32::from_rgb(76, 175, 80);
pub const FILL: Color32 = Color32::from_rgb(0xc2, 0x42, 0x7f);
pub const DANGER_FILL: Color32 = Color32::from_rgb(0xc6, 0x2a, 0x2f);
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

/// Wrapped text. A right-to-left string already has its words in display order (see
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
            link: Color32::from_rgb(0xee, 0x8f, 0xbb),
        }
    } else {
        Pal {
            page: Color32::from_rgb(246, 244, 247),
            nav: Color32::from_rgb(238, 235, 240),
            card: Color32::WHITE,
            stroke: Color32::from_rgb(226, 222, 230),
            text: Color32::from_rgb(31, 29, 34),
            weak: Color32::from_rgb(107, 102, 114),
            link: Color32::from_rgb(0xb0, 0x35, 0x70),
        }
    }
}

pub fn p(ui: &egui::Ui) -> Pal {
    pal(ui.visuals().dark_mode)
}

pub fn weak(ui: &egui::Ui) -> Color32 {
    p(ui).weak
}

/// WCAG relative luminance.
fn luminance(c: Color32) -> f32 {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `c` made dark or light enough to read as text in this theme, also on a
/// faint tint of itself, as chips have.
fn ink_in(dark: bool, c: Color32) -> Color32 {
    let pl = pal(dark);
    let ground = if dark { pl.card } else { pl.page };
    let tint = ground.lerp_to_gamma(c, 0.18);
    let end = if dark { Color32::WHITE } else { Color32::BLACK };
    (0..20).map(|i| c.lerp_to_gamma(end, i as f32 * 0.05)).find(|x| contrast(*x, tint) >= 4.5).unwrap_or(end)
}

pub fn ink(ui: &egui::Ui, c: Color32) -> Color32 {
    ink_in(ui.visuals().dark_mode, c)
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
    // Also what a widget with the keyboard focus looks like.
    w.active.bg_stroke = Stroke::new(2.0, p.link);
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

/// The heavier cut of the panel's font.
pub fn medium() -> FontFamily {
    FontFamily::Name("medium".into()) // no-tr
}

/// Weight for text that leads: egui's `strong` only changes the colour.
pub trait Weight {
    fn medium(self) -> RichText;
}

impl Weight for RichText {
    fn medium(self) -> RichText {
        self.family(medium()).strong()
    }
}

/// Has egui ask the system for a font whenever text needs one that `fonts`
/// lacks. `language` chooses between the forms of Chinese, Japanese and Korean
/// characters.
pub fn system_fonts(ctx: &egui::Context, language: &str) {
    let provider = egui_system_font_provider::SystemFontProvider::new().with_locale(Some(language));
    ctx.set_font_providers(vec![std::sync::Arc::new(provider)]);
}

/// Inter for what it covers, then egui's fonts (symbols, emoji).
pub fn fonts() -> egui::FontDefinitions {
    let mut f = egui::FontDefinitions::default();
    f.font_data.insert("inter".into(), egui::FontData::from_static(include_bytes!("../../assets/fonts/Inter-Regular.ttf")).into()); // no-tr
    f.font_data.insert("inter-medium".into(), egui::FontData::from_static(include_bytes!("../../assets/fonts/Inter-Medium.ttf")).into()); // no-tr
    let rest = f.families.entry(FontFamily::Proportional).or_default();
    let mut heavy = rest.clone();
    rest.insert(0, "inter".into()); // no-tr
    heavy.insert(0, "inter-medium".into()); // no-tr
    f.families.insert(medium(), heavy);
    f
}

pub fn style(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_visuals_of(egui::Theme::Dark, visuals(true));
    ctx.set_visuals_of(egui::Theme::Light, visuals(false));
    ctx.all_styles_mut(|s| {
        use egui::FontFamily::Proportional;
        s.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, Proportional)),
            (TextStyle::Body, FontId::new(13.5, Proportional)),
            (TextStyle::Button, FontId::new(13.5, Proportional)),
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
    /// The label of the row being drawn, which names its controls to a
    /// screen reader.
    static LABEL: RefCell<String> = const { RefCell::new(String::new()) };
}

/// A titled group of rows.
pub fn card(ui: &mut egui::Ui, title: impl Txt, add: impl FnOnce(&mut egui::Ui)) {
    let title = title.txt();
    if !title.is_empty() {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(RichText::new(title.to_uppercase()).small().medium().color(weak(ui)));
        });
        ui.add_space(2.0);
    }
    let pl = p(ui);
    egui::Frame::new()
        .fill(pl.card)
        .stroke(Stroke::new(1.0, pl.stroke))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 1))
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

/// Draws `icon` centred in `rect`, `size` points wide.
pub fn paint_icon(ui: &egui::Ui, center: egui::Pos2, size: f32, icon: Icon, color: Color32) {
    let k = size / 24.0;
    let stroke = Stroke::new((2.0 * k).max(1.2), color);
    for line in icon {
        let pts: Vec<egui::Pos2> = line.iter().map(|(x, y)| center + vec2((x - 12.0) * k, (y - 12.0) * k)).collect();
        let closed = pts.len() > 2 && pts.first().zip(pts.last()).is_some_and(|(a, b)| a.distance(*b) < 0.1);
        let shape = if closed { egui::Shape::closed_line(pts[..pts.len() - 1].to_vec(), stroke) } else { egui::Shape::line(pts, stroke) };
        ui.painter().add(shape);
    }
}

/// An icon as part of a line of text.
pub fn icon(ui: &mut egui::Ui, icon: Icon, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_icon(ui, rect.center(), size, icon, color);
    resp
}

/// The outline of the widget that has the keyboard.
pub fn focus_ring(ui: &egui::Ui, resp: &egui::Response, rect: egui::Rect, radius: f32) {
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), radius + 2.0, Stroke::new(2.0, p(ui).link), egui::StrokeKind::Outside);
    }
}

/// Names a control after the row it is in, for screen readers.
fn row_label() -> String {
    LABEL.with_borrow(|l| l.clone())
}

/// A small circled "i"; hovering it, or moving to it with Tab, shows `text`.
pub fn info(ui: &mut egui::Ui, text: &str) {
    if text.is_empty() {
        return;
    }
    let (rect, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::focusable_noninteractive());
    let c = if resp.hovered() || resp.has_focus() { p(ui).link } else { weak(ui) };
    paint_icon(ui, rect.center(), 14.0, icons::INFO, c);
    focus_ring(ui, &resp, rect, 8.0);
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    let show = |ui: &mut egui::Ui| {
        ui.set_max_width(320.0);
        wrapped(ui, text, false);
    };
    if resp.has_focus() {
        resp.show_tooltip_ui(show);
    } else {
        resp.on_hover_ui(show);
    }
}

const ROW_H: f32 = 45.0;

/// Label and info icon on the left, the control right-aligned.
pub fn row(ui: &mut egui::Ui, label: impl Txt, desc: impl Txt, add: impl FnOnce(&mut egui::Ui)) {
    let (label, desc) = (label.txt(), desc.txt());
    divider(ui);
    LABEL.set(label.clone());
    let w = ui.available_width();
    ui.allocate_ui_with_layout(vec2(w, ROW_H), lead(Align::Center), |ui| {
        ui.set_min_size(vec2(w, ROW_H));
        ui.label(RichText::new(label).medium());
        info(ui, &desc);
        ui.with_layout(trail(Align::Center), add);
    });
    // Rows touch: each has its own room, as Handy's.
    ui.add_space(-ui.spacing().item_spacing.y);
}

/// Label on top, a full-width control below (text areas, lists).
pub fn row_wide(ui: &mut egui::Ui, label: impl Txt, desc: impl Txt, add: impl FnOnce(&mut egui::Ui)) {
    let (label, desc) = (label.txt(), desc.txt());
    divider(ui);
    LABEL.set(label.clone());
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).medium());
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
    let name = row_label();
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), *on, &name));
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let r = rect.height() / 2.0;
    let off = if ui.visuals().dark_mode { Color32::from_rgb(70, 67, 76) } else { Color32::from_rgb(214, 209, 219) };
    let fill = off.lerp_to_gamma(FILL, t);
    ui.painter().rect_filled(rect, r, fill);
    // The knob moves toward the end of the line, as Handy's does in RTL.
    let x = egui::emath::lerp((rect.left() + r)..=(rect.right() - r), if rtl() { 1.0 - t } else { t });
    let knob = if resp.hovered() { Color32::WHITE } else { Color32::from_gray(248) };
    ui.painter().circle_filled(egui::pos2(x, rect.center().y + 0.5), r - 3.0, Color32::from_black_alpha(40));
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), r - 3.0, knob);
    focus_ring(ui, &resp, rect, r);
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
        let name = format!("{}: {}", row_label(), tr(label)); // no-tr
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), selected, &name));
        if resp.clicked() && !selected {
            *value = v.to_string();
            changed = true;
        }
        let t = ui.ctx().animate_bool_responsive(id, selected);
        if t > 0.0 {
            ui.painter().rect_filled(r, 6.0, FILL.gamma_multiply(t));
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 6.0, ui.visuals().widgets.hovered.bg_fill);
        }
        let color = if selected { Color32::WHITE } else { pl.text };
        let family = if selected { medium() } else { FontFamily::Proportional };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, tr(label), FontId::new(13.0, family), color);
        focus_ring(ui, &resp, r.shrink(2.0), 5.0);
    }
    changed
}

/// A drop-down with Handy's chevron.
pub fn combo(id: impl egui::AsIdSalt) -> egui::ComboBox<'static> {
    egui::ComboBox::from_id_salt(id).truncate().icon(|ui, rect, visuals, _open| paint_icon(ui, rect.center(), 15.0, icons::CHEVRON_DOWN, visuals.fg_stroke.color))
}

/// Tells a screen reader which row the drop-down `r` belongs to.
pub fn named(r: &egui::Response, shown: &str) {
    let name = format!("{}: {shown}", row_label()); // no-tr
    r.widget_info(|| WidgetInfo::labeled(Role::ComboBox, r.enabled(), &name));
}

/// Names a text or number box for a screen reader, `None` after its row, and
/// gives it the menu a right click opens.
pub fn label(r: egui::Response, name: Option<String>) -> egui::Response {
    text_menu(&r);
    let name = name.unwrap_or_else(row_label);
    r.ctx.accesskit_node_builder(r.id, |n| n.set_label(name));
    r
}

/// Cut, copy and paste on a right click in the text box `r`.
fn text_menu(r: &egui::Response) {
    use egui::text::{CCursor, CCursorRange};
    use egui::ViewportCommand::{RequestCopy, RequestCut, RequestPaste};
    // A box in a menu has none: it would close the menu it is in.
    let Some(mut s) = egui::TextEdit::load_state(&r.ctx, r.id).filter(|_| r.layer_id.order < egui::Order::Foreground) else { return };
    // To egui a right click is a click like any other, which drops what is
    // selected. So the selection from before it comes back.
    let kept = r.id.with("selection"); // no-tr
    if r.ctx.input(|i| i.pointer.secondary_down()) {
        if let Some(range) = r.ctx.data(|d| d.get_temp::<CCursorRange>(kept)) {
            s.cursor.set_char_range(Some(range));
            s.clone().store(&r.ctx, r.id);
        }
    } else {
        let range = s.cursor.char_range().filter(|c| r.has_focus() && !c.is_empty());
        r.ctx.data_mut(|d| match range {
            Some(range) => drop(d.insert_temp(kept, range)),
            None => d.remove::<CCursorRange>(kept),
        });
    }
    r.context_menu(|ui| {
        ui.set_min_width(120.0);
        let some = s.cursor.char_range().is_some_and(|c| !c.is_empty());
        for (name, on, command) in [("Cut", some, Some(RequestCut)), ("Copy", some, Some(RequestCopy)), ("Paste", true, Some(RequestPaste)), ("Select All", true, None)] {
            if !ui.add_enabled(on, egui::Button::new(tr(name)).frame(false).min_size(vec2(120.0, 26.0))).clicked() {
                continue;
            }
            // The menu took the focus.
            r.request_focus();
            match command {
                Some(c) => ui.send_viewport_cmd(c),
                None => {
                    s.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(usize::MAX))));
                    s.clone().store(ui.ctx(), r.id);
                }
            }
            ui.close();
        }
    });
}

/// A drop-down of fixed options; labels are translated.
pub fn choice(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[(&str, &str)]) -> bool {
    let shown = options.iter().find(|(v, _)| v == value).map(|(_, l)| tr(l)).unwrap_or_else(|| value.clone());
    let before = value.clone();
    let r = combo(id).selected_text(&shown).width(CTRL_W).show_ui(ui, |ui| {
        for (v, l) in options {
            ui.selectable_value(value, v.to_string(), tr(l));
        }
    });
    named(&r.response, &shown);
    *value != before
}

pub fn text_field(ui: &mut egui::Ui, value: &mut String, hint: &str) -> egui::Response {
    label(ui.add_sized([CTRL_W, 30.0], egui::TextEdit::singleline(value).hint_text(hint).margin(vec2(8.0, 6.0))), None)
}

/// A number box with its unit outside the box.
pub fn number<T: egui::emath::Numeric>(ui: &mut egui::Ui, v: &mut T, range: std::ops::RangeInclusive<T>, unit: &str) {
    let c = weak(ui);
    ui.add_sized([UNIT_W.max(unit.chars().count() as f32 * 7.5), 30.0], egui::Label::new(RichText::new(unit).color(c)));
    label(ui.add_sized([96.0, 30.0], egui::DragValue::new(v).range(range).speed(1.0)), None).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
}

/// A slider with its value beside it and, given a default, a reset button.
pub fn slider<T: egui::emath::Numeric>(ui: &mut egui::Ui, v: &mut T, range: std::ops::RangeInclusive<T>, step: f64, default: Option<T>, show: impl Fn(f64) -> String) {
    let name = row_label();
    if let Some(d) = default {
        if icon_button_if(ui, *v != d, icons::RESET, trf("Reset {{setting}} to default", &[("setting", &name)])).clicked() {
            *v = d;
        }
    }
    let shown = show(v.to_f64());
    ui.add_sized([52.0, 30.0], egui::Label::new(RichText::new(shown).medium()));
    let taken = if default.is_some() { 98.0 } else { 60.0 };
    ui.spacing_mut().slider_width = CTRL_W - taken;
    // A value set by hand beyond the slider's ends stays as it is.
    let s = egui::Slider::new(v, range).step_by(step).show_value(false).trailing_fill(true).clamping(egui::SliderClamping::Never);
    // The handle takes its size from the row height.
    ui.spacing_mut().interact_size.y = 20.0;
    let r = ui.add(s);
    let now = v.to_f64();
    r.widget_info(|| WidgetInfo::slider(ui.is_enabled(), now, &name));
}

pub fn danger_button(ui: &mut egui::Ui, text: impl Txt) -> bool {
    ui.add(egui::Button::new(RichText::new(text.txt()).color(ink(ui, DANGER)))).clicked()
}

/// A red button that asks once more before it counts; `asked` holds `id`
/// meanwhile.
pub fn confirmed(ui: &mut egui::Ui, asked: &mut Option<String>, id: &str, label: &str) -> bool {
    if asked.as_deref() != Some(id) {
        if danger_button(ui, label) {
            *asked = Some(id.into());
        }
        return false;
    }
    let yes = ui.add(egui::Button::new(RichText::new(tr(label)).color(Color32::WHITE)).fill(DANGER_FILL)).clicked();
    let no = ui.button(tr("Cancel")).clicked();
    if yes || no {
        *asked = None;
    }
    yes
}

pub fn accent_button(ui: &mut egui::Ui, text: impl Txt) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text.txt()).color(Color32::WHITE).medium()).fill(FILL).stroke(Stroke::NONE))
}

/// A frameless icon button with a tooltip.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tip: String) -> egui::Response {
    icon_button_tinted(ui, true, icon, tip, None)
}

/// An `icon_button` that is greyed out unless `enabled`.
pub fn icon_button_if(ui: &mut egui::Ui, enabled: bool, icon: Icon, tip: String) -> egui::Response {
    icon_button_tinted(ui, enabled, icon, tip, None)
}

pub fn icon_button_tinted(ui: &mut egui::Ui, enabled: bool, icon: Icon, tip: String, tint: Option<Color32>) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &tip));
        if resp.hovered() {
            ui.painter().rect_filled(rect, 7.0, ui.visuals().widgets.hovered.bg_fill);
        }
        let color = tint.unwrap_or(if resp.hovered() { p(ui).text } else { weak(ui) });
        paint_icon(ui, rect.center(), 16.0, icon, color);
        focus_ring(ui, &resp, rect.shrink(2.0), 5.0);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip)
    })
    .inner
}

/// A button with an icon before its text; `primary` fills it.
pub fn button(ui: &mut egui::Ui, enabled: bool, icon: Icon, text: impl Txt, primary: bool) -> egui::Response {
    let text = text.txt();
    ui.add_enabled_ui(enabled, |ui| {
        let font = FontId::new(13.5, if primary { medium() } else { FontFamily::Proportional });
        let color = if primary { Color32::WHITE } else { p(ui).text };
        let galley = ui.painter().layout_no_wrap(text.clone(), font, color);
        let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 46.0, 32.0), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &text));
        let w = if resp.hovered() { &ui.visuals().widgets.hovered } else { &ui.visuals().widgets.inactive };
        let (fill, stroke) = if primary {
            (if resp.hovered() { FILL.lerp_to_gamma(Color32::BLACK, 0.1) } else { FILL }, Stroke::NONE)
        } else {
            (w.bg_fill, w.bg_stroke)
        };
        ui.painter().rect(rect, 7.0, fill, stroke, egui::StrokeKind::Inside);
        let (ix, tx) = if rtl() { (rect.right() - 20.0, rect.left() + 13.0) } else { (rect.left() + 20.0, rect.left() + 33.0) };
        paint_icon(ui, egui::pos2(ix, rect.center().y), 16.0, icon, color);
        ui.painter().galley(egui::pos2(tx, rect.center().y - galley.size().y / 2.0), galley, color);
        focus_ring(ui, &resp, rect, 7.0);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
}

/// A small rounded tag.
pub fn chip(ui: &mut egui::Ui, text: impl Txt, color: Color32) -> egui::Response {
    let text = text.txt();
    let ink = ink(ui, color);
    let galley = ui.painter().layout_no_wrap(text.clone(), FontId::new(11.5, medium()), ink);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 14.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, 6.0, color.gamma_multiply(0.18));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
    resp
}

/// A removable chip: returns true when its × was clicked. Without `tip` it
/// has none and stays.
pub fn removable_chip(ui: &mut egui::Ui, text: &str, tip: String) -> bool {
    let pl = p(ui);
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(13.0), pl.text);
    let end = if tip.is_empty() { 20.0 } else { 40.0 };
    let (rect, label) = ui.allocate_exact_size(vec2(galley.size().x + end, 28.0), Sense::hover());
    label.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    let fill = ui.visuals().widgets.inactive.bg_fill;
    ui.painter().rect(rect, 8.0, fill, Stroke::new(1.0, pl.stroke), egui::StrokeKind::Inside);
    let side = vec2(24.0, 24.0);
    let (x, at) = if rtl() { (rect.right() - 10.0 - galley.size().x, rect.left() + 15.0) } else { (rect.left() + 10.0, rect.right() - 15.0) };
    ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, pl.text);
    if tip.is_empty() {
        return false;
    }
    let close = egui::Rect::from_center_size(egui::pos2(at, rect.center().y), side);
    let resp = ui.interact(close, label.id.with("x"), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &tip));
    paint_icon(ui, close.center(), 14.0, icons::CLOSE, if resp.hovered() { pl.link } else { pl.weak });
    focus_ring(ui, &resp, close.shrink(3.0), 5.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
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

/// "ctrl+shift_left+space" → "Ctrl + Left Shift + Space", as on the keys of
/// this system.
pub fn pretty_keys(s: &str) -> String {
    let name = |k: &str| match k {
        "alt" if cfg!(target_os = "macos") => "Option".to_string(), // no-tr
        "win" | "super" | "meta" | "cmd" | "command" if cfg!(target_os = "macos") => "Command".into(), // no-tr
        "win" | "meta" if cfg!(target_os = "linux") => "Super".into(), // no-tr
        "fn" => "fn".into(), // no-tr
        _ => {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    };
    let side = |k: &str| match k.rsplit_once('_') {
        Some((k, "left")) => format!("Left {}", name(k)), // no-tr
        Some((k, "right")) => format!("Right {}", name(k)), // no-tr
        _ => name(&k.replace('_', " ")),
    };
    s.split('+').map(side).collect::<Vec<_>>().join(" + ")
}

/// The modifiers held down, as `pretty_keys` writes them.
pub fn held_keys(m: egui::Modifiers, win: bool) -> String {
    let mods = [(m.ctrl, "ctrl"), (m.alt, "alt"), (m.shift, "shift"), (m.mac_cmd || win, "win")];
    let held: Vec<&str> = mods.into_iter().filter(|(on, _)| *on).map(|(_, n)| n).collect();
    pretty_keys(&held.join("+"))
}

/// "ctrl+shift+space" from an egui key event.
/// The shortcut pressed, and whether it is Escape. Pressing Ctrl for Ctrl+K
/// is a key event of its own, which does not count. `win` tells that the
/// Windows key is down, which egui's modifiers know only on macOS.
pub fn pressed_combo(events: &[egui::Event], win: bool) -> Option<(bool, String)> {
    use egui::Key::*;
    let win_event = |e: &egui::Event| match e {
        egui::Event::Key { key: SuperLeft | SuperRight, pressed, .. } => Some(*pressed),
        _ => None,
    };
    events.iter().enumerate().find_map(|(i, e)| match e {
        egui::Event::Key { key: ShiftLeft | ShiftRight | ControlLeft | ControlRight | AltLeft | AltRight | SuperLeft | SuperRight | Fn, .. } => None,
        egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
            // A quick press may start or end among these events.
            let win = events[..i].iter().rev().find_map(win_event).or_else(|| events[i..].iter().find_map(win_event).map(|p| !p)).unwrap_or(win);
            let name = combo_name(*key, *modifiers, win);
            // Shift+1 reads "!", which names no key, but the 1 does.
            let by_place = physical_key.map(|k| combo_name(k, *modifiers, win)).filter(|n| crate::hotkey::normalize(&name).is_err() && crate::hotkey::normalize(n).is_ok());
            Some((*key == Escape, by_place.unwrap_or(name)))
        }
        _ => None,
    })
}

fn combo_name(key: egui::Key, m: egui::Modifiers, win: bool) -> String {
    let mods = [(m.ctrl, "ctrl"), (m.alt, "alt"), (m.shift, "shift"), (m.mac_cmd || win, "win")];
    let mut parts: Vec<String> = mods.into_iter().filter(|(on, _)| *on).map(|(_, n)| n.into()).collect();
    parts.push(key.name().to_lowercase().replace(' ', ""));
    parts.join("+")
}

pub fn short_model(m: &str) -> String {
    m.rsplit(['/', '\\']).next().unwrap_or(m).trim_end_matches(".gguf").trim_end_matches(".bin").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_waits_for_its_key() {
        use egui::{Key, Modifiers};
        let press = |key, place, modifiers| egui::Event::Key { key, physical_key: Some(place), pressed: true, repeat: false, modifiers };
        let seen = |e: &[egui::Event], win| pressed_combo(e, win).map(|(_, name)| name);
        let ctrl = press(Key::ControlLeft, Key::ControlLeft, Modifiers::NONE);
        assert_eq!(seen(std::slice::from_ref(&ctrl), false), None);
        assert_eq!(seen(&[ctrl, press(Key::K, Key::K, Modifiers::CTRL)], false).unwrap(), "ctrl+k");
        assert_eq!(seen(&[press(Key::F9, Key::F9, Modifiers::NONE)], true).unwrap(), "win+f9");
        let win = |pressed| egui::Event::Key { key: Key::SuperLeft, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        assert_eq!(seen(&[win(true), press(Key::F9, Key::F9, Modifiers::NONE)], false).unwrap(), "win+f9");
        assert_eq!(seen(&[press(Key::F9, Key::F9, Modifiers::NONE), win(false)], false).unwrap(), "win+f9");
        assert_eq!(seen(&[win(false), press(Key::F9, Key::F9, Modifiers::NONE)], false).unwrap(), "f9");
        assert_eq!(seen(&[press(Key::Exclamationmark, Key::Num1, Modifiers::SHIFT)], false).unwrap(), "shift+1");
        // By its name, not its place, on a French keyboard.
        assert_eq!(seen(&[press(Key::A, Key::Q, Modifiers::ALT)], false).unwrap(), "alt+a");
    }

    #[test]
    fn coloured_text_is_readable() {
        for dark in [false, true] {
            let pl = pal(dark);
            for c in [ACCENT, DANGER, GOOD, WARNING, Color32::from_rgb(90, 140, 230)] {
                let ink = ink_in(dark, c);
                assert!(contrast(ink, pl.card) >= 4.5 && contrast(ink, pl.card.lerp_to_gamma(c, 0.18)) >= 4.4, "{c:?} dark {dark}");
            }
            for ground in [pl.card, pl.page, pl.nav] {
                assert!(contrast(pl.text, ground) >= 7.0);
                assert!(contrast(pl.weak, ground) >= 4.5, "weak text, dark {dark}");
                assert!(contrast(pl.link, ground) >= 4.5, "links, dark {dark}");
            }
        }
        for fill in [FILL, DANGER_FILL] {
            assert!(contrast(Color32::WHITE, fill) >= 4.5);
        }
    }
}
