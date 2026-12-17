//! Recording pill drawn with GDI: a layered, click-through, never-focused
//! popup. Replaces Handy's second webview (38 MB) with one HWND.
//!
//! Styles (feedback.overlay_style), as in Handy: `minimal` shows the level
//! meter and the work label; `live` also shows the words as a streaming
//! model hears them; `none` hides the pill. Errors show as a notice for a
//! few seconds whatever the style, unless the position is `none`.

use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
use std::sync::Mutex;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::i18n::t;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum State {
    Hidden = 0,
    Recording = 1,
    Transcribing = 2,
    PostProcessing = 3,
    LoadingModel = 4,
    Notice = 5,
}

static STATE: AtomicU8 = AtomicU8::new(0);
static HWND_: AtomicIsize = AtomicIsize::new(0);
static BOTTOM: AtomicU8 = AtomicU8::new(0);
static LEVELS: Mutex<[f32; 24]> = Mutex::new([0.0; 24]);
/// Live words while recording, or the notice title.
static TEXT: Mutex<String> = Mutex::new(String::new());

const WM_STATE: u32 = WM_APP + 1;
const TIMER: usize = 1;
const TIMER_NOTICE: usize = 2;
const NOTICE_MS: u32 = 3500;
const BASE_W: i32 = 200;
const LIVE_W: i32 = 460;
const H: i32 = 36;

fn post() {
    let h = HWND_.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), WM_STATE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn set(state: State) {
    if state == State::Recording || state == State::Hidden {
        TEXT.lock().unwrap().clear();
    }
    STATE.store(state as u8, Ordering::Relaxed);
    post();
}

/// The words heard so far (live style, streaming models only).
pub fn set_text(text: &str) {
    let mut g = TEXT.lock().unwrap();
    if *g != text {
        *g = text.to_string();
        drop(g);
        if state() == State::Recording {
            post();
        }
    }
}

/// Shows `title` (English; translated here) for a few seconds.
pub fn notice(title: &str) {
    *TEXT.lock().unwrap() = t(title);
    STATE.store(State::Notice as u8, Ordering::Relaxed);
    post();
}

pub fn set_position(bottom: bool) {
    BOTTOM.store(bottom as u8, Ordering::Relaxed);
}

fn state() -> State {
    match STATE.load(Ordering::Relaxed) {
        1 => State::Recording,
        2 => State::Transcribing,
        3 => State::PostProcessing,
        4 => State::LoadingModel,
        5 => State::Notice,
        _ => State::Hidden,
    }
}

fn scale(v: i32) -> i32 {
    v * unsafe { GetDpiForSystem() } as i32 / 96
}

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
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("hasty-overlay"),
            w!("hasty"),
            WS_POPUP,
            0,
            0,
            scale(BASE_W),
            scale(H),
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("overlay window");
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 235, LWA_ALPHA);
        HWND_.store(hwnd.0 as isize, Ordering::Relaxed);
    }
}

fn font(px: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(scale(px), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY, 0, w!("Segoe UI"))
    }
}

/// Width in pixels of `s` in a 15 px font.
fn text_width(s: &str) -> i32 {
    unsafe {
        let dc = GetDC(None);
        let f = font(15, 500);
        let old = SelectObject(dc, f.into());
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &wide, &mut sz);
        SelectObject(dc, old);
        let _ = DeleteObject(f.into());
        ReleaseDC(None, dc);
        sz.cx
    }
}

/// The pill's width for the current state.
fn width() -> i32 {
    match state() {
        State::Recording if !TEXT.lock().unwrap().is_empty() => scale(LIVE_W),
        State::Notice => (text_width(&TEXT.lock().unwrap()) + scale(30 + 18)).clamp(scale(BASE_W), scale(LIVE_W)),
        State::Transcribing | State::PostProcessing | State::LoadingModel => {
            (text_width(&label(state())) + scale(30 + 18)).max(scale(BASE_W))
        }
        _ => scale(BASE_W),
    }
}

fn label(st: State) -> String {
    match st {
        State::PostProcessing => t("Processing..."),
        State::LoadingModel => t("Loading model..."),
        _ => t("Transcribing..."),
    }
}

unsafe fn place(hwnd: HWND) {
    let mut wa = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), Default::default());
    let (w, h) = (width(), scale(H));
    let x = wa.left + (wa.right - wa.left - w) / 2;
    let y = if BOTTOM.load(Ordering::Relaxed) == 1 { wa.bottom - h - scale(48) } else { wa.top + scale(10) };
    let mut cur = RECT::default();
    let _ = GetWindowRect(hwnd, &mut cur);
    if cur.right - cur.left != w {
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, h, h);
        SetWindowRgn(hwnd, Some(rgn), false);
    }
    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_STATE => {
            let st = state();
            if st == State::Hidden {
                let _ = KillTimer(Some(hwnd), TIMER);
                let _ = KillTimer(Some(hwnd), TIMER_NOTICE);
                let _ = ShowWindow(hwnd, SW_HIDE);
                *LEVELS.lock().unwrap() = [0.0; 24];
            } else {
                place(hwnd);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                SetTimer(Some(hwnd), TIMER, 40, None);
                if st == State::Notice {
                    SetTimer(Some(hwnd), TIMER_NOTICE, NOTICE_MS, None);
                } else {
                    let _ = KillTimer(Some(hwnd), TIMER_NOTICE);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_NOTICE => {
            let _ = KillTimer(Some(hwnd), TIMER_NOTICE);
            if state() == State::Notice {
                set(State::Hidden);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if state() == State::Recording {
                let mut l = LEVELS.lock().unwrap();
                l.rotate_left(1);
                l[23] = crate::audio::level();
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// The end of `s` that fits in `max` pixels, with a leading ellipsis.
fn tail_fitting(s: &str, max: i32) -> String {
    if text_width(s) <= max {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    // Binary search on the start index.
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        let cand: String = std::iter::once('…').chain(chars[mid..].iter().copied()).collect();
        if text_width(&cand) <= max {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    std::iter::once('…').chain(chars[lo..].iter().copied()).collect()
}

unsafe fn draw_text(mem: HDC, s: &str, rc: RECT, color: COLORREF, flags: DRAW_TEXT_FORMAT) {
    let mut text: Vec<u16> = s.encode_utf16().collect();
    let f = font(15, 500);
    let f_old = SelectObject(mem, f.into());
    SetBkMode(mem, TRANSPARENT);
    SetTextColor(mem, color);
    let mut tr = rc;
    DrawTextW(mem, &mut text, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | flags);
    SelectObject(mem, f_old);
    let _ = DeleteObject(f.into());
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let mem = CreateCompatibleDC(Some(hdc));
    let bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
    let old = SelectObject(mem, bmp.into());

    let bg = CreateSolidBrush(COLORREF(0x00201c1c));
    FillRect(mem, &rc, bg);
    let _ = DeleteObject(bg.into());

    let st = state();
    let pink = COLORREF(0x009e62e0); // BGR of #e0629e
    let amber = COLORREF(0x0040b0f0); // BGR of #f0b040
    let cy = rc.bottom / 2;
    let dot_color = match st {
        State::Recording => pink,
        State::Notice => amber,
        _ => COLORREF(0x00a0a0a0),
    };
    let dot = CreateSolidBrush(dot_color);
    let r = scale(5);
    let x0 = scale(16);
    let pen_old = SelectObject(mem, GetStockObject(NULL_PEN));
    let br_old = SelectObject(mem, dot.into());
    let _ = Ellipse(mem, x0 - r, cy - r, x0 + r, cy + r);

    match st {
        State::Recording => {
            let live = TEXT.lock().unwrap().clone();
            // Level meter, newest on the right; 9 bars beside live text, as Handy.
            let levels = *LEVELS.lock().unwrap();
            let n = if live.is_empty() { 24 } else { 9 };
            let (bx, bw, gap) = (scale(32), scale(4), scale(2));
            for (i, l) in levels[24 - n..].iter().enumerate() {
                let a = (l.sqrt() * 2.2).min(1.0);
                let hh = (scale(3) as f32 + a * scale(22) as f32) as i32;
                let x = bx + i as i32 * (bw + gap);
                let _ = RoundRect(mem, x, cy - hh / 2, x + bw, cy + hh / 2, bw, bw);
            }
            if !live.is_empty() {
                let left = bx + n as i32 * (bw + gap) + scale(8);
                let max = rc.right - left - scale(16);
                let shown = tail_fitting(&live, max);
                draw_text(mem, &shown, RECT { left, right: rc.right - scale(16), ..rc }, COLORREF(0x00f0f0f0), DT_LEFT);
            }
        }
        State::Notice => {
            let s = TEXT.lock().unwrap().clone();
            draw_text(mem, &s, RECT { left: scale(30), right: rc.right - scale(14), ..rc }, COLORREF(0x00f0f0f0), DT_LEFT | DT_END_ELLIPSIS);
        }
        _ => {
            draw_text(mem, &label(st), RECT { left: scale(30), ..rc }, COLORREF(0x00f0f0f0), DT_LEFT);
        }
    }
    SelectObject(mem, br_old);
    SelectObject(mem, pen_old);
    let _ = DeleteObject(dot.into());

    let _ = BitBlt(hdc, 0, 0, rc.right, rc.bottom, Some(mem), 0, 0, SRCCOPY);
    SelectObject(mem, old);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteDC(mem);
    let _ = EndPaint(hwnd, &ps);
}
