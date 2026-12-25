//! Linux and macOS: the pill is a small egui window in a child process
//! (`hasty overlay`), fed one line per change over its stdin. The child starts
//! with the first take and is stopped five seconds after the pill hides, so
//! idle hasty holds no GPU context. On Wayland the child runs through
//! XWayland, where a window may place itself and stay on top.

use std::io::{BufRead, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, pos2, vec2, Color32};
use serde_json::json;

use super::view::{self, Anchor, Shape, View, BARS};
use super::{label, notice_time, set, state, State, BOTTOM, NOTICE, TEXT};
use crate::i18n;
use crate::ipc;

static CHILD: Mutex<Option<(Child, ChildStdin)>> = Mutex::new(None);
/// Bumped at each change, so a delayed hide or stop acts only on the latest.
static GEN: AtomicU64 = AtomicU64::new(0);
const LINGER: Duration = Duration::from_secs(5);

/// A click on macOS would bring the pill's process to the front, away from
/// the app you dictate into, so there clicks go through the pill.
const CLICKS: bool = cfg!(not(target_os = "macos"));

/// Starts the level sampler; the window itself starts with the first take.
pub fn create() {
    std::thread::Builder::new()
        .name("overlay-levels".into())
        .spawn(|| loop {
            std::thread::sleep(Duration::from_millis(40));
            if state() == State::Recording {
                write(&format!("L {:.4}\n", crate::audio::level()), false);
            }
        })
        .unwrap();
}

pub fn shutdown() {
    if let Some((mut c, stdin)) = CHILD.lock().unwrap().take() {
        drop(stdin);
        let _ = c.kill();
        let _ = c.wait();
    }
}

pub(super) fn post() {
    let st = state();
    let g = GEN.fetch_add(1, Ordering::Relaxed) + 1;
    let (title, advice) = if st == State::Notice { NOTICE.lock().unwrap().clone() } else { (label(st), String::new()) };
    let line = json!({
        "state": st as u8,
        "bottom": BOTTOM.load(Ordering::Relaxed) == 1,
        "secs": super::seconds(),
        "text": *TEXT.lock().unwrap(),
        "label": title,
        "advice": advice,
    });
    write(&format!("S {line}\n"), st != State::Hidden);
    let later = |after: Duration, f: fn()| {
        std::thread::spawn(move || {
            std::thread::sleep(after);
            if GEN.load(Ordering::Relaxed) == g {
                f();
            }
        });
    };
    match st {
        State::Notice => later(notice_time(), || set(State::Hidden)),
        State::Hidden => later(LINGER, shutdown),
        _ => {}
    }
}

fn write(line: &str, start: bool) {
    let mut child = CHILD.lock().unwrap();
    if let Some((_, stdin)) = child.as_mut() {
        if stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).is_ok() {
            return;
        }
        if let Some((mut c, _)) = child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    if !start {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = Command::new(exe);
    cmd.arg("overlay").stdin(Stdio::piped()).stdout(Stdio::null());
    if std::env::var_os("DISPLAY").is_some() {
        cmd.env_remove("WAYLAND_DISPLAY");
    }
    match cmd.spawn() {
        Ok(mut c) => {
            let mut stdin = c.stdin.take().unwrap();
            let _ = stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush());
            *child = Some((c, stdin));
        }
        Err(e) => crate::log!("cannot start the overlay: {e}"),
    }
}

// ------------------------------------------------------- the child process

struct Shared {
    state: State,
    bottom: bool,
    text: String,
    label: String,
    advice: String,
    levels: [f32; BARS],
    /// When the take began, and when the pill appeared.
    began: Instant,
    shown: Instant,
}

struct Pill {
    shared: Arc<Mutex<Shared>>,
    theme: String,
    /// The area of the screen in use, in points, while the pill shows.
    screen: Option<egui::Rect>,
    placed: Option<egui::Rect>,
}

impl Pill {
    fn frame(&self, s: &Shared, ctx: &egui::Context) -> view::Frame {
        let pointer = CLICKS.then(|| ctx.input(|i| i.pointer.latest_pos()).map(|p| (p.x, p.y)));
        let v = View {
            state: s.state,
            text: &s.text,
            label: &s.label,
            advice: &s.advice,
            levels: &s.levels,
            secs: s.began.elapsed().as_secs() as u32,
            clock: s.shown.elapsed().as_secs_f32(),
            dark: match self.theme.as_str() {
                "light" => false,
                "dark" => true,
                _ => ctx.system_theme() != Some(egui::Theme::Light),
            },
            bottom: s.bottom,
            rtl: i18n::is_rtl(),
            pointer,
        };
        view::frame(&v, &|t, size, strong| ctx.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font(size, strong), Color32::WHITE).size().x))
    }
}

fn font(size: f32, strong: bool) -> egui::FontId {
    egui::FontId::new(size, if strong { crate::settings::medium() } else { egui::FontFamily::Proportional })
}

fn color(c: view::Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

impl eframe::App for Pill {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let s = self.shared.lock().unwrap();
        if s.state == State::Hidden {
            if self.placed.take().is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            self.screen = None;
            return;
        }
        let f = self.frame(&s, ctx);
        let screen = self.screen.or_else(|| screen_in_use(ctx.pixels_per_point()));
        self.screen = screen;
        let screen = screen.or_else(|| ctx.input(|i| i.viewport().monitor_size).map(|m| egui::Rect::from_min_size(pos2(0.0, 0.0), m)));
        let size = vec2(f.w.ceil(), f.h);
        let at = screen.map(|r| {
            let y = if s.bottom { r.bottom() - size.y - if cfg!(target_os = "macos") { 15.0 } else { 56.0 } } else { r.top() + 10.0 };
            pos2(r.center().x - size.x / 2.0, y).round()
        });
        let want = egui::Rect::from_min_size(at.unwrap_or_default(), size);
        if self.placed == Some(want) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        if let Some(at) = at {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(at));
        }
        if self.placed.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            if cfg!(not(target_os = "macos")) {
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            }
        }
        #[cfg(target_os = "macos")]
        float();
        self.placed = Some(want);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let s = self.shared.lock().unwrap();
        if s.state == State::Hidden {
            return;
        }
        let f = self.frame(&s, ui.ctx());
        let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(f.w, f.h));
        let mut p = ui.painter().clone();
        p.set_opacity((s.shown.elapsed().as_secs_f32() / 0.12).min(1.0));
        p.rect(rect, f.radius, color(f.back), egui::Stroke::new(1.0, color(f.edge)), egui::StrokeKind::Inside);
        for shape in &f.shapes {
            match shape {
                Shape::Disc { x, y, r, c } => drop(p.circle_filled(pos2(*x, *y), *r, color(*c))),
                Shape::Bar { x, y, w, h, r, c } => drop(p.rect_filled(egui::Rect::from_min_size(pos2(*x, *y), vec2(*w, *h)), *r, color(*c))),
                Shape::Line { a, b, w, c } => {
                    p.line_segment([pos2(a.0, a.1), pos2(b.0, b.1)], egui::Stroke::new(*w, color(*c)));
                    for (x, y) in [*a, *b] {
                        p.circle_filled(pos2(x, y), w / 2.0, color(*c));
                    }
                }
                Shape::Text { x, y, size, strong, c, anchor, s } => {
                    let align = match anchor {
                        Anchor::Left => egui::Align2::LEFT_CENTER,
                        Anchor::Center => egui::Align2::CENTER_CENTER,
                        Anchor::Right => egui::Align2::RIGHT_CENTER,
                    };
                    p.text(pos2(*x, *y), align, i18n::visual(s), font(*size, *strong), color(*c));
                }
            }
        }
        if CLICKS {
            let r = ui.interact(rect, egui::Id::unique("pill"), egui::Sense::click());
            let at = r.interact_pointer_pos().or(r.hover_pos());
            let on_close = at.is_some_and(|p| f.on_close(p.x, p.y));
            if on_close || s.state == State::Notice {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.clicked() {
                if s.state == State::Notice {
                    drop(s);
                    self.shared.lock().unwrap().state = State::Hidden;
                } else if on_close {
                    ipc::send(ipc::Command::Cancel);
                }
            }
        }
        ui.ctx().request_repaint_after(Duration::from_millis(40));
    }
}

/// The screen the pointer is on, in points; None to leave it to egui.
#[cfg(not(target_os = "macos"))]
fn screen_in_use(scale: f32) -> Option<egui::Rect> {
    use x11rb::connection::Connection;
    use x11rb::protocol::{randr::ConnectionExt as _, xproto::ConnectionExt as _};
    let (c, n) = x11rb::connect(None).ok()?;
    let root = c.setup().roots.get(n)?.root;
    let p = c.query_pointer(root).ok()?.reply().ok()?;
    let all = c.randr_get_monitors(root, true).ok()?.reply().ok()?.monitors;
    let here = |m: &&x11rb::protocol::randr::MonitorInfo| {
        (m.x..m.x.saturating_add_unsigned(m.width)).contains(&p.root_x) && (m.y..m.y.saturating_add_unsigned(m.height)).contains(&p.root_y)
    };
    let m = all.iter().find(here).or(all.iter().find(|m| m.primary)).or(all.first())?;
    Some(egui::Rect::from_min_size(pos2(m.x as f32, m.y as f32) / scale, vec2(m.width as f32, m.height as f32) / scale))
}

/// macOS measures in points from the bottom left of the first screen.
#[cfg(target_os = "macos")]
fn screen_in_use(_scale: f32) -> Option<egui::Rect> {
    use objc2_app_kit::{NSEvent, NSScreen};
    let all = NSScreen::screens(objc2::MainThreadMarker::new()?);
    let first = all.iter().next()?.frame();
    let p = NSEvent::mouseLocation();
    let here = all.iter().find(|s| {
        let f = s.frame();
        (f.origin.x..=f.origin.x + f.size.width).contains(&p.x) && (f.origin.y..=f.origin.y + f.size.height).contains(&p.y)
    });
    // Without the menu bar and the Dock.
    let v = here.map(|s| s.visibleFrame()).unwrap_or(first);
    let top = first.size.height - v.origin.y - v.size.height;
    Some(egui::Rect::from_min_size(pos2(v.origin.x as f32, top as f32), vec2(v.size.width as f32, v.size.height as f32)))
}

/// Over every space and full-screen app, as Handy's panel.
#[cfg(target_os = "macos")]
fn float() {
    use objc2_app_kit::{NSApplication, NSStatusWindowLevel, NSWindowCollectionBehavior as Behavior};
    let Some(main) = objc2::MainThreadMarker::new() else { return };
    for w in NSApplication::sharedApplication(main).windows() {
        w.setCollectionBehavior(Behavior::CanJoinAllSpaces | Behavior::FullScreenAuxiliary | Behavior::Stationary | Behavior::IgnoresCycle);
        w.setLevel(NSStatusWindowLevel);
    }
}

fn load_fonts(ctx: &egui::Context, cfg: &crate::config::Config) {
    ctx.set_fonts(crate::settings::fonts());
    let mut codes = vec![i18n::code()];
    let spoken = &cfg.transcription.language;
    if spoken != "auto" && !spoken.is_empty() {
        codes.push(spoken.clone());
    }
    codes.extend(cfg.transcription.spoken_languages.iter().cloned());
    codes.dedup();
    for c in codes {
        if let Some(path) = i18n::font_files(&c).into_iter().find(|p| p.exists()) {
            if let Ok(bytes) = std::fs::read(&path) {
                let key = path.to_string_lossy().into_owned();
                ctx.add_font(egui::FontInsert::new(
                    &key,
                    egui::FontData::from_owned(bytes),
                    [egui::FontFamily::Proportional, crate::settings::medium()].map(|family| egui::InsertFontFamily { family, priority: egui::FontPriority::Lowest }).to_vec(),
                ));
            }
        }
    }
}

/// `hasty overlay`: the pill window, driven by the tray over stdin.
pub fn child_main() -> i32 {
    let cfg = crate::config::Config::load_what_reads().0;
    i18n::init(&cfg.app.language);
    let now = Instant::now();
    let shared = Arc::new(Mutex::new(Shared {
        state: State::Hidden,
        bottom: false,
        text: String::new(),
        label: String::new(),
        advice: String::new(),
        levels: [0.0; BARS],
        began: now,
        shown: now,
    }));
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("hasty overlay")
            .with_app_id("hasty-overlay")
            .with_inner_size([208.0, 40.0])
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_always_on_top()
            .with_mouse_passthrough(!CLICKS)
            .with_taskbar(false)
            .with_active(false)
            .with_visible(false)
            .with_window_type(egui::X11WindowType::Notification)
            // X11: out of the window manager's hands, or some give it the
            // focus and the text has nowhere to go.
            .with_override_redirect(true),
        // The app you dictate into stays in front.
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|b| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            b.with_activation_policy(ActivationPolicy::Accessory).with_activate_ignoring_other_apps(false);
        })),
        ..Default::default()
    };
    let reader = shared.clone();
    let creator: eframe::AppCreator = Box::new(move |cc| {
        load_fonts(&cc.egui_ctx, &cfg);
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                read(&line, &mut reader.lock().unwrap());
                ctx.request_repaint();
            }
            // The tray is gone.
            std::process::exit(0);
        });
        Ok(Box::new(Pill { shared, theme: cfg.app.theme, screen: None, placed: None }))
    });
    match eframe::run_native("hasty overlay", opts, creator) {
        Ok(()) => 0,
        Err(e) => {
            crate::log!("overlay failed: {e}");
            1
        }
    }
}

fn read(line: &str, s: &mut Shared) {
    if let Some(v) = line.strip_prefix("L ") {
        s.levels.rotate_left(1);
        s.levels[BARS - 1] = v.trim().parse().unwrap_or(0.0);
        return;
    }
    let Some(v) = line.strip_prefix("S ").and_then(|v| serde_json::from_str::<serde_json::Value>(v).ok()) else { return };
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let was = std::mem::replace(&mut s.state, State::from(v["state"].as_u64().unwrap_or(0) as u8));
    if was == State::Hidden {
        s.shown = Instant::now();
    }
    if s.state == State::Recording && was != State::Recording {
        s.levels = [0.0; BARS];
        s.began = Instant::now().checked_sub(Duration::from_secs(v["secs"].as_u64().unwrap_or(0))).unwrap_or_else(Instant::now);
    }
    s.bottom = v["bottom"] == true;
    (s.text, s.label, s.advice) = (text("text"), text("label"), text("advice"));
}
