//! Windows: the pill in a layered, never-focused popup on the main thread.
//! Shapes are drawn by overlay/raster.rs and text by GDI, into one bitmap
//! whose edges fade into the screen.

use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::raster::{round_rect, Canvas};
use super::view::{self, Anchor, Frame, Rgb, Shape, View, BARS};
use super::{label, notice_time, set, state, State, BOTTOM, NOTICE, TEXT};
use crate::{i18n, ipc, util};

static HWND_: AtomicIsize = AtomicIsize::new(0);

const WM_STATE: u32 = WM_APP + 1;
const TIMER: usize = 1;
const TIMER_NOTICE: usize = 2;

/// What the pill keeps while it shows.
struct Pill {
    shown: Instant,
    /// The work area of the screen in use, in pixels, and its scale.
    area: RECT,
    scale: f32,
    dark: bool,
    levels: [f32; BARS],
    pointer: Option<(f32, f32)>,
}

static PILL: Mutex<Option<Pill>> = Mutex::new(None);

pub(super) fn post() {
    let h = HWND_.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), WM_STATE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn shutdown() {}

/// Creates the window on the calling (message-pumping) thread.
pub fn create() {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("hasty-overlay"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(style, w!("hasty-overlay"), w!("hasty"), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None).expect("overlay window");
        HWND_.store(hwnd.0 as isize, Ordering::Relaxed);
        // This window also hears that the computer woke or was unlocked.
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
    }
}

impl Pill {
    /// On the screen the pointer is on.
    fn new() -> Pill {
        let mut p = POINT::default();
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut dpi_y) = (96, 96);
        unsafe {
            let _ = GetCursorPos(&mut p);
            let m = MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY);
            let _ = GetMonitorInfoW(m, &mut info);
            let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        }
        let dark = match crate::config::Config::load_what_reads().0.app.theme.as_str() {
            "light" => false,
            "dark" => true,
            _ => !util::system_is_light(),
        };
        Pill { shown: Instant::now(), area: info.rcWork, scale: dpi as f32 / 96.0, dark, levels: [0.0; BARS], pointer: None }
    }

    fn frame(&self, text: &Text) -> Frame {
        let st = state();
        let (title, advice) = if st == State::Notice { NOTICE.lock().unwrap().clone() } else { (label(st), String::new()) };
        let live = TEXT.lock().unwrap().clone();
        let v = View {
            state: st,
            text: &live,
            label: &title,
            advice: &advice,
            levels: &self.levels,
            secs: super::seconds(),
            clock: self.shown.elapsed().as_secs_f32(),
            dark: self.dark,
            bottom: BOTTOM.load(Ordering::Relaxed) == 1,
            rtl: i18n::is_rtl(),
            pointer: Some(self.pointer),
        };
        view::frame(&v, &|s, size, strong| text.width(s, size, strong))
    }

    /// Draws the pill as it is now and puts it on its screen.
    fn show(&self, hwnd: HWND) {
        let text = Text::new(self.scale);
        let f = self.frame(&text);
        let b = Bitmap::new((f.w * self.scale).ceil() as i32, (f.h * self.scale).ceil() as i32);
        paint(&f, &b, &text);
        let gap = |v: f32| (v * self.scale) as i32;
        let x = self.area.left + (self.area.right - self.area.left - b.w) / 2;
        let y = if BOTTOM.load(Ordering::Relaxed) == 1 { self.area.bottom - b.h - gap(40.0) } else { self.area.top + gap(10.0) };
        let fade = (self.shown.elapsed().as_secs_f32() / 0.12).min(1.0);
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (fade * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe {
            let (at, size, from) = (POINT { x, y }, SIZE { cx: b.w, cy: b.h }, POINT::default());
            let _ = UpdateLayeredWindow(hwnd, None, Some(&at), Some(&size), Some(b.dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }
}

/// Text in Segoe UI at the screen's scale.
struct Text {
    dc: HDC,
    scale: f32,
    fonts: Mutex<HashMap<(i32, bool), HFONT>>,
}

impl Text {
    fn new(scale: f32) -> Text {
        Text { dc: unsafe { CreateCompatibleDC(None) }, scale, fonts: Default::default() }
    }

    fn font(&self, size: f32, strong: bool) -> HFONT {
        let px = (size * self.scale).round() as i32;
        *self.fonts.lock().unwrap().entry((px, strong)).or_insert_with(|| unsafe {
            // Grey edges: coloured ones need to know what is behind.
            CreateFontW(-px, 0, 0, 0, if strong { 600 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"))
        })
    }

    /// In points.
    fn width(&self, s: &str, size: f32, strong: bool) -> f32 {
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut sz = SIZE::default();
        unsafe {
            SelectObject(self.dc, self.font(size, strong).into());
            let _ = GetTextExtentPoint32W(self.dc, &wide, &mut sz);
        }
        sz.cx as f32 / self.scale
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            for f in self.fonts.lock().unwrap().values() {
                let _ = DeleteObject((*f).into());
            }
        }
    }
}

/// A 32-bit bitmap, top row first, with a DC to draw text into it.
struct Bitmap {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Bitmap {
    fn new(w: i32, h: i32) -> Bitmap {
        let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).expect("overlay bitmap");
            let old = SelectObject(dc, bmp.into());
            Bitmap { dc, bmp, old, bits: bits as *mut u8, w, h }
        }
    }

    fn pixels(&self) -> &mut [u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize)
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn colorref(c: Rgb) -> COLORREF {
    COLORREF(u32::from_le_bytes([c[0], c[1], c[2], 0]))
}

/// The frame as premultiplied BGRA.
fn paint(f: &Frame, b: &Bitmap, text: &Text) {
    let k = text.scale;
    let (w, h) = (b.w as usize, b.h as usize);
    let mut c = Canvas::new(w, h, k);
    // Square and opaque first, for the text's edges; the corners come last.
    c.px.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[f.back[0], f.back[1], f.back[2], 255]));
    f.shapes.iter().for_each(|s| c.draw(s));
    let px = b.pixels();
    for (to, from) in px.chunks_exact_mut(4).zip(c.px.chunks_exact(4)) {
        to.copy_from_slice(&[from[2], from[1], from[0], 255]);
    }
    for s in &f.shapes {
        let Shape::Text { x, y, size, strong, c, anchor, s } = s else { continue };
        let own = text.width(s, *size, *strong);
        let left = match anchor {
            Anchor::Left => *x,
            Anchor::Center => x - own / 2.0,
            Anchor::Right => x - own,
        };
        let line = size * 0.9;
        let mut rc = RECT { left: (left * k).round() as i32, right: ((left + own) * k).ceil() as i32 + 2, top: ((y - line) * k) as i32, bottom: ((y + line) * k) as i32 };
        let mut wide: Vec<u16> = s.encode_utf16().collect();
        let reading = if i18n::has_rtl(s) { DT_RTLREADING } else { DRAW_TEXT_FORMAT(0) };
        unsafe {
            SelectObject(b.dc, text.font(*size, *strong).into());
            SetBkMode(b.dc, TRANSPARENT);
            SetTextColor(b.dc, colorref(*c));
            DrawTextW(b.dc, &mut wide, &mut rc, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_NOCLIP | reading);
        }
    }
    let edge = [f.edge[2], f.edge[1], f.edge[0]];
    let outer = [0.0, 0.0, f.w * k, f.h * k];
    for (i, p) in b.pixels().chunks_exact_mut(4).enumerate() {
        let away = round_rect((i % w) as f32 + 0.5, (i / w) as f32 + 0.5, outer, f.radius * k);
        let alpha = (0.5 - away).clamp(0.0, 1.0);
        // The last pixel or so before the end is the border.
        let border = (away + k.max(1.0) + 0.5).clamp(0.0, 1.0);
        for j in 0..3 {
            p[j] = ((p[j] as f32 + (edge[j] as f32 - p[j] as f32) * border) * alpha) as u8;
        }
        p[3] = (alpha * 255.0) as u8;
    }
}

/// Lends the pill to `f` with the lock free meanwhile: showing or moving the
/// window sends it messages, which come back to `wndproc` before the call ends.
fn with_pill(f: impl FnOnce(&mut Option<Pill>)) -> LRESULT {
    let lock = || PILL.lock().unwrap_or_else(|p| p.into_inner());
    let mut pill = lock().take();
    f(&mut pill);
    *lock() = pill;
    LRESULT(0)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_POWERBROADCAST | WM_WTSSESSION_CHANGE => {
            let back = if msg == WM_POWERBROADCAST {
                [PBT_APMRESUMESUSPEND, PBT_APMRESUMEAUTOMATIC].contains(&(wp.0 as u32))
            } else {
                [WTS_CONSOLE_CONNECT, WTS_REMOTE_CONNECT, WTS_SESSION_UNLOCK].contains(&(wp.0 as u32))
            };
            if back {
                crate::hotkey::reinstall();
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_STATE => with_pill(|pill| {
            let st = state();
            let _ = KillTimer(Some(hwnd), TIMER_NOTICE);
            if st == State::Hidden {
                let _ = KillTimer(Some(hwnd), TIMER);
                let _ = ShowWindow(hwnd, SW_HIDE);
                *pill = None;
                return;
            }
            if pill.is_none() {
                SetTimer(Some(hwnd), TIMER, 40, None);
            }
            pill.get_or_insert_with(Pill::new).show(hwnd);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            if st == State::Notice {
                SetTimer(Some(hwnd), TIMER_NOTICE, notice_time().as_millis() as u32, None);
            }
        }),
        WM_TIMER if wp.0 == TIMER_NOTICE => {
            let _ = KillTimer(Some(hwnd), TIMER_NOTICE);
            if state() == State::Notice {
                set(State::Hidden);
            }
            LRESULT(0)
        }
        WM_TIMER => with_pill(|pill| {
            let Some(p) = pill else { return };
            if state() == State::Recording {
                p.levels.rotate_left(1);
                p.levels[BARS - 1] = crate::audio::level();
            }
            // Layered windows get no message when the pointer leaves.
            let (mut at, mut rc) = (POINT::default(), RECT::default());
            let _ = GetCursorPos(&mut at);
            let _ = GetWindowRect(hwnd, &mut rc);
            let inside = (rc.left..rc.right).contains(&at.x) && (rc.top..rc.bottom).contains(&at.y);
            p.pointer = inside.then(|| ((at.x - rc.left) as f32 / p.scale, (at.y - rc.top) as f32 / p.scale));
            p.show(hwnd);
        }),
        WM_LBUTTONDOWN => with_pill(|pill| {
            let Some(p) = pill else { return };
            let (x, y) = ((lp.0 & 0xffff) as i16 as f32, (lp.0 >> 16 & 0xffff) as i16 as f32);
            let on_close = p.frame(&Text::new(p.scale)).on_close(x / p.scale, y / p.scale);
            if state() == State::Notice {
                set(State::Hidden);
            } else if on_close {
                ipc::dispatch(ipc::Command::Cancel);
            }
        }),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real window: shows, moves on and hides, all without hanging.
    #[test]
    fn shows_and_hides() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            create();
            let hwnd = HWND(HWND_.load(Ordering::Relaxed) as _);
            for st in [State::Recording, State::Transcribing, State::Hidden] {
                set(st);
                let until = Instant::now() + std::time::Duration::from_millis(200);
                while Instant::now() < until {
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                // Not IsWindowVisible, which is false on a desktop nobody sees.
                let _ = tx.send(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0);
            }
        });
        let next = || rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the window hangs");
        assert_eq!([next(), next(), next()], [true, true, false]);
    }

    /// Draws the pill off screen: opaque inside, clear at the corners, with
    /// text on it. HASTY_PILL_SHOTS names a folder to keep the pictures in.
    #[test]
    fn paints_every_state() {
        let words = "The quick brown fox jumps over the lazy dog, and then it goes on to say a few more things that take three whole lines of text to show in the card.";
        let advice = "Your microphone sent only silence. Check that it isn't muted, or choose a different microphone in Settings.";
        let mut levels = [0.0; BARS];
        levels.iter_mut().enumerate().for_each(|(i, l)| *l = 0.02 * i as f32);
        let all = [
            ("arming", State::Recording, "", "", ""),
            ("recording", State::Recording, "", "", ""),
            ("live", State::Recording, words, "", ""),
            ("working", State::Transcribing, "", "Transcribing...", ""),
            ("live-working", State::PostProcessing, words, "Processing...", ""),
            ("notice", State::Notice, "", "Microphone Is Silent", advice),
        ];
        for (name, st, text, title, advice) in all {
            for (dark, scale) in [(true, 1.0), (false, 1.5)] {
                let t = Text::new(scale);
                let v = View { state: st, text, label: title, advice, levels: &levels, secs: (name != "arming").then_some(65), clock: 1.0, dark, bottom: true, rtl: false, pointer: Some(None) };
                let f = view::frame(&v, &|s, size, strong| t.width(s, size, strong));
                let b = Bitmap::new((f.w * scale).ceil() as i32, (f.h * scale).ceil() as i32);
                paint(&f, &b, &t);
                let px = b.pixels();
                let middle = ((b.h / 2 * b.w + b.w / 2) * 4) as usize;
                assert_eq!((px[3], px[middle + 3]), (0, 255), "{name}");
                if let Some(dir) = std::env::var_os("HASTY_PILL_SHOTS") {
                    let size = 54 + px.len() as u32;
                    let mut out = b"BM".to_vec();
                    [size, 0, 54, 40, b.w as u32, -b.h as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].iter().for_each(|v| out.extend(v.to_le_bytes()));
                    out.extend(&*px);
                    std::fs::write(std::path::Path::new(&dir).join(format!("{name}-{}.bmp", if dark { "dark" } else { "light" })), out).unwrap();
                }
            }
        }
    }
}
