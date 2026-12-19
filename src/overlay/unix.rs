//! Linux and macOS: the pill is a small egui window in a child process
//! (`hasty overlay`), fed one line per change over its stdin. The child starts
//! with the first take and is stopped five seconds after the pill hides, so
//! idle hasty holds no GPU context. On Wayland the child runs through
//! XWayland, where a window may place itself and stay on top.

use std::io::{BufRead, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;

use super::{label, set, state, State, BOTTOM, TEXT};

static CHILD: Mutex<Option<(Child, ChildStdin)>> = Mutex::new(None);
/// Bumped at each change, so a delayed hide or stop acts only on the latest.
static GEN: AtomicU64 = AtomicU64::new(0);
const NOTICE: Duration = Duration::from_millis(3500);
const LINGER: Duration = Duration::from_secs(5);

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
    let text = match st {
        State::Recording | State::Notice => TEXT.lock().unwrap().clone(),
        State::Hidden => String::new(),
        _ => label(st),
    };
    let text = crate::i18n::visual(&text.replace(['\n', '\r'], " "));
    write(&format!("S {} {} {}\n", st as u8, BOTTOM.load(Ordering::Relaxed), text), st != State::Hidden);
    let later = |after: Duration, f: fn()| {
        std::thread::spawn(move || {
            std::thread::sleep(after);
            if GEN.load(Ordering::Relaxed) == g {
                f();
            }
        });
    };
    match st {
        State::Notice => later(NOTICE, || set(State::Hidden)),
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

#[derive(Default)]
struct Shared {
    state: u8,
    bottom: bool,
    text: String,
    levels: [f32; 24],
}

const BASE_W: f32 = 200.0;
const LIVE_W: f32 = 460.0;
const H: f32 = 36.0;

struct Pill {
    shared: Arc<Mutex<Shared>>,
    shown: Option<(u8, bool, u32)>,
}

impl Pill {
    fn width(&self, s: &Shared, ctx: &egui::Context) -> f32 {
        let text_w = |t: &str| {
            ctx.fonts_mut(|f| f.layout_no_wrap(t.to_string(), egui::FontId::proportional(15.0), egui::Color32::WHITE).size().x)
        };
        match s.state {
            1 if !s.text.is_empty() => LIVE_W,
            0 | 1 => BASE_W,
            5 => (text_w(&s.text) + 48.0).clamp(BASE_W, LIVE_W),
            _ => (text_w(&s.text) + 48.0).max(BASE_W),
        }
    }
}

impl eframe::App for Pill {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let s = self.shared.lock().unwrap();
        let w = self.width(&s, ctx);
        let want = (s.state, s.bottom, w as u32);
        if self.shown == Some(want) {
            return;
        }
        if s.state == 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.shown = Some(want);
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, H)));
        if let Some(m) = ctx.input(|i| i.viewport().monitor_size) {
            let y = if s.bottom { m.y - H - 56.0 } else { 10.0 };
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2((m.x - w) / 2.0, y)));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        self.shown = Some(want);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let s = self.shared.lock().unwrap();
        let rect = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(rect, H / 2.0, egui::Color32::from_rgba_unmultiplied(0x1c, 0x1c, 0x20, 235));
        let cy = rect.center().y;
        let pink = egui::Color32::from_rgb(0xe0, 0x62, 0x9e);
        let dot = match s.state {
            1 => pink,
            5 => egui::Color32::from_rgb(0xf0, 0xb0, 0x40),
            _ => egui::Color32::from_gray(0xa0),
        };
        p.circle_filled(egui::pos2(rect.left() + 16.0, cy), 5.0, dot);
        let font = egui::FontId::proportional(15.0);
        let white = egui::Color32::from_gray(0xf0);
        if s.state == 1 {
            let n = if s.text.is_empty() { 24 } else { 9 };
            let (bx, bw, gap) = (rect.left() + 32.0, 4.0, 2.0);
            for (i, l) in s.levels[24 - n..].iter().enumerate() {
                let a = (l.sqrt() * 2.2).min(1.0);
                let h = 3.0 + a * 22.0;
                let x = bx + i as f32 * (bw + gap);
                p.rect_filled(egui::Rect::from_min_size(egui::pos2(x, cy - h / 2.0), egui::vec2(bw, h)), 2.0, pink);
            }
            if !s.text.is_empty() {
                let left = bx + n as f32 * (bw + gap) + 8.0;
                let max = rect.right() - left - 16.0;
                let chars: Vec<char> = s.text.chars().collect();
                let fits = |from: usize| {
                    let t: String = if from == 0 { s.text.clone() } else { std::iter::once('…').chain(chars[from..].iter().copied()).collect() };
                    let g = p.layout_no_wrap(t, font.clone(), white);
                    (g.size().x <= max, g)
                };
                let (mut lo, mut hi) = (0usize, chars.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if fits(mid).0 {
                        hi = mid;
                    } else {
                        lo = mid + 1;
                    }
                }
                let g = fits(lo).1;
                p.galley(egui::pos2(left, cy - g.size().y / 2.0), g, white);
            }
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        } else {
            let g = p.layout_no_wrap(s.text.clone(), font, white);
            p.galley(egui::pos2(rect.left() + 30.0, cy - g.size().y / 2.0), g, white);
        }
    }
}

fn load_fonts(ctx: &egui::Context) {
    let cfg = crate::config::Config::load().unwrap_or_default();
    let mut codes = vec![crate::i18n::code()];
    let spoken = &cfg.transcription.language;
    if spoken != "auto" && !spoken.is_empty() {
        codes.push(spoken.clone());
    }
    for c in codes {
        if let Some(path) = crate::i18n::font_files(&c).into_iter().find(|p| p.exists()) {
            if let Ok(bytes) = std::fs::read(&path) {
                let key = path.to_string_lossy().into_owned();
                ctx.add_font(egui::FontInsert::new(
                    &key,
                    egui::FontData::from_owned(bytes),
                    vec![egui::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::FontPriority::Lowest }],
                ));
            }
        }
    }
}

/// `hasty overlay`: the pill window, driven by the tray over stdin.
pub fn child_main() -> i32 {
    let cfg = crate::config::Config::load().unwrap_or_default();
    crate::i18n::init(&cfg.app.language);
    let shared = Arc::new(Mutex::new(Shared::default()));
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("hasty overlay")
            .with_app_id("hasty-overlay")
            .with_inner_size([BASE_W, H])
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_always_on_top()
            .with_mouse_passthrough(true)
            .with_taskbar(false)
            .with_active(false)
            .with_visible(false)
            .with_window_type(egui::X11WindowType::Notification),
        ..Default::default()
    };
    let reader = shared.clone();
    let creator: eframe::AppCreator = Box::new(move |cc| {
        load_fonts(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                let mut s = reader.lock().unwrap();
                if let Some(v) = line.strip_prefix("L ") {
                    s.levels.rotate_left(1);
                    s.levels[23] = v.trim().parse().unwrap_or(0.0);
                } else if let Some(rest) = line.strip_prefix("S ") {
                    let mut parts = rest.splitn(3, ' ');
                    let st: u8 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    s.bottom = parts.next() == Some("1");
                    s.text = parts.next().unwrap_or("").to_string();
                    if st != s.state && st == 1 {
                        s.levels = [0.0; 24];
                    }
                    s.state = st;
                }
                drop(s);
                ctx.request_repaint();
            }
            // The tray is gone.
            std::process::exit(0);
        });
        Ok(Box::new(Pill { shared, shown: None }))
    });
    match eframe::run_native("hasty overlay", opts, creator) {
        Ok(()) => 0,
        Err(e) => {
            crate::log!("overlay failed: {e}");
            1
        }
    }
}
