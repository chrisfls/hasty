//! Recording pill drawn with GDI: a layered, click-through, never-focused
//! popup. Replaces Handy's second webview (38 MB) with one HWND.

use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
use std::sync::Mutex;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    Hidden = 0,
    Recording = 1,
    Transcribing = 2,
    PostProcessing = 3,
}

static STATE: AtomicU8 = AtomicU8::new(0);
static HWND_: AtomicIsize = AtomicIsize::new(0);
static BOTTOM: AtomicU8 = AtomicU8::new(0);
static LEVELS: Mutex<[f32; 24]> = Mutex::new([0.0; 24]);

const WM_STATE: u32 = WM_APP + 1;
const TIMER: usize = 1;

pub fn set(state: State) {
    STATE.store(state as u8, Ordering::Relaxed);
    let h = HWND_.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), WM_STATE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn set_position(bottom: bool) {
    BOTTOM.store(bottom as u8, Ordering::Relaxed);
}

fn state() -> State {
    match STATE.load(Ordering::Relaxed) {
        1 => State::Recording,
        2 => State::Transcribing,
        3 => State::PostProcessing,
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
            scale(200),
            scale(36),
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("overlay window");
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 235, LWA_ALPHA);
        let rgn = CreateRoundRectRgn(0, 0, scale(200) + 1, scale(36) + 1, scale(36), scale(36));
        SetWindowRgn(hwnd, Some(rgn), false);
        HWND_.store(hwnd.0 as isize, Ordering::Relaxed);
    }
}

unsafe fn place(hwnd: HWND) {
    let mut wa = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut _ as _), Default::default());
    let (w, h) = (scale(200), scale(36));
    let x = wa.left + (wa.right - wa.left - w) / 2;
    let y = if BOTTOM.load(Ordering::Relaxed) == 1 { wa.bottom - h - scale(48) } else { wa.top + scale(10) };
    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_STATE => {
            if state() == State::Hidden {
                let _ = KillTimer(Some(hwnd), TIMER);
                let _ = ShowWindow(hwnd, SW_HIDE);
                *LEVELS.lock().unwrap() = [0.0; 24];
            } else {
                place(hwnd);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                SetTimer(Some(hwnd), TIMER, 40, None);
                let _ = InvalidateRect(Some(hwnd), None, false);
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
    let cy = rc.bottom / 2;
    // Status dot.
    let dot = CreateSolidBrush(if st == State::Recording { pink } else { COLORREF(0x00a0a0a0) });
    let r = scale(5);
    let x0 = scale(16);
    let pen_old = SelectObject(mem, GetStockObject(NULL_PEN));
    let br_old = SelectObject(mem, dot.into());
    let _ = Ellipse(mem, x0 - r, cy - r, x0 + r, cy + r);

    if st == State::Recording {
        // Level meter: 24 bars, newest on the right.
        let levels = *LEVELS.lock().unwrap();
        let (bx, bw, gap) = (scale(32), scale(4), scale(2));
        for (i, l) in levels.iter().enumerate() {
            let a = (l.sqrt() * 2.2).min(1.0);
            let hh = (scale(3) as f32 + a * scale(22) as f32) as i32;
            let x = bx + i as i32 * (bw + gap);
            let _ = RoundRect(mem, x, cy - hh / 2, x + bw, cy + hh / 2, bw, bw);
        }
    } else {
        let label = if st == State::PostProcessing { "Pós-processando…" } else { "Transcrevendo…" };
        let mut text: Vec<u16> = label.encode_utf16().collect();
        let font = CreateFontW(scale(15), 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let f_old = SelectObject(mem, font.into());
        SetBkMode(mem, TRANSPARENT);
        SetTextColor(mem, COLORREF(0x00f0f0f0));
        let mut tr = RECT { left: scale(30), ..rc };
        DrawTextW(mem, &mut text, &mut tr, DT_SINGLELINE | DT_VCENTER | DT_LEFT);
        SelectObject(mem, f_old);
        let _ = DeleteObject(font.into());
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
