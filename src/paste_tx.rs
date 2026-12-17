//! Reliable paste (output.reliable_paste), ported from Handy's paste_tx
//! (MIT). The plain paste restores the old clipboard after a fixed delay,
//! and a slow app can then paste the old clipboard. This one publishes the
//! transcript with delayed rendering: Windows asks our window for the text
//! (WM_RENDERFORMAT) when an app really reads it, and the old clipboard
//! comes back only after that read, once reads go quiet.
//!
//! Only reads after the paste chord count; earlier ones are clipboard
//! managers. The old clipboard is restored only while we still own the
//! clipboard, so a copy the user made meanwhile wins.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, SetLastError, ERROR_SUCCESS, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::log;

const QUIET: Duration = Duration::from_millis(200);
const TIMEOUT: Duration = Duration::from_secs(8);
const FAILED_TIMEOUT: Duration = Duration::from_millis(500);
const TIMER_ID: usize = 1;

#[derive(Debug)]
struct Tx {
    published_at: Instant,
    injected_at: Option<Instant>,
    injection_failed: bool,
    receipts: Vec<Instant>,
    ownership_lost: bool,
    cancelled: bool,
    submitted: bool,
}

impl Tx {
    fn new() -> Tx {
        Tx {
            published_at: Instant::now(),
            injected_at: None,
            injection_failed: false,
            receipts: Vec::new(),
            ownership_lost: false,
            cancelled: false,
            submitted: false,
        }
    }

    fn last_read(&self) -> Option<Instant> {
        let inj = self.injected_at?;
        self.receipts.iter().copied().rev().find(|t| *t >= inj)
    }

    /// Whether to stop waiting for the target app.
    fn done(&self, now: Instant) -> bool {
        if self.ownership_lost || self.cancelled {
            return true;
        }
        if self.last_read().is_some_and(|l| now.duration_since(l) >= QUIET) {
            return true;
        }
        let limit = if self.injection_failed { FAILED_TIMEOUT } else { TIMEOUT };
        now.duration_since(self.published_at) >= limit
    }
}

struct Shared {
    tx: Mutex<Tx>,
    text: String,
    /// (format, bytes) of the clipboard before the paste.
    snapshot: Mutex<Vec<(u32, Vec<u8>)>>,
    sequence: Mutex<u32>,
    /// Leave the transcript on the clipboard (output.clipboard = "copy").
    keep: bool,
    /// Enter (or its variant) once the app read the text.
    submit: Option<Box<dyn Fn() + Send + Sync>>,
}

static PENDING: Mutex<Option<Arc<Shared>>> = Mutex::new(None);

/// Publishes `text`, then calls `chord` to paste. Err before anything was
/// published, so the caller can fall back to the plain paste.
pub fn paste(text: &str, keep: bool, chord: impl FnOnce(), submit: Option<Box<dyn Fn() + Send + Sync>>) -> Result<(), String> {
    let shared = Arc::new(Shared {
        tx: Mutex::new(Tx::new()),
        text: text.to_string(),
        snapshot: Mutex::new(Vec::new()),
        sequence: Mutex::new(0),
        keep,
        submit,
    });
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let s = shared.clone();
    std::thread::spawn(move || pump(s, ready_tx));
    ready_rx.recv().map_err(|_| "the paste thread died".to_string())??;
    shared.tx.lock().unwrap().injected_at = Some(Instant::now());
    chord();
    Ok(())
}

fn wide_text(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Puts the text on the (already open) clipboard.
unsafe fn render(s: &Shared) {
    let w = wide_text(&s.text);
    let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) else { return };
    let p = GlobalLock(hg) as *mut u16;
    if p.is_null() {
        let _ = GlobalFree(Some(hg));
        return;
    }
    std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
    let _ = GlobalUnlock(hg);
    if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hg.0))).is_err() {
        let _ = GlobalFree(Some(hg));
    }
}

unsafe fn shared_of(hwnd: HWND) -> *const Shared {
    GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = shared_of(hwnd);
    match msg {
        WM_RENDERFORMAT if !p.is_null() => {
            (*p).tx.lock().unwrap().receipts.push(Instant::now());
            if wp.0 as u32 == CF_UNICODETEXT.0 as u32 {
                render(&*p);
            }
            LRESULT(0)
        }
        WM_RENDERALLFORMATS if !p.is_null() => {
            if OpenClipboard(Some(hwnd)).is_ok() {
                if GetClipboardOwner().is_ok_and(|o| o == hwnd) {
                    render(&*p);
                }
                let _ = CloseClipboard();
            }
            LRESULT(0)
        }
        WM_DESTROYCLIPBOARD if !p.is_null() => {
            (*p).tx.lock().unwrap().ownership_lost = true;
            LRESULT(0)
        }
        WM_TIMER if !p.is_null() => {
            tick(&*p);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn submit_once(s: &Shared) {
    let mut tx = s.tx.lock().unwrap();
    if tx.submitted {
        return;
    }
    tx.submitted = true;
    drop(tx);
    if let Some(f) = &s.submit {
        f();
    }
}

fn tick(s: &Shared) {
    let (read, lost) = {
        let mut tx = s.tx.lock().unwrap();
        if !tx.done(Instant::now()) {
            return;
        }
        tx.cancelled = true;
        (tx.last_read().is_some(), tx.ownership_lost)
    };
    if read {
        // Enter only after the app read the transcript.
        submit_once(s);
    } else {
        log!("reliable paste: no app read the clipboard; restoring it anyway");
    }
    let ours = !lost && unsafe { GetClipboardSequenceNumber() } == *s.sequence.lock().unwrap();
    if ours {
        unsafe { settle(s) };
    }
    let mut slot = PENDING.lock().unwrap();
    if slot.as_ref().is_some_and(|p| std::ptr::eq(Arc::as_ptr(p), s)) {
        *slot = None;
    }
    unsafe { PostQuitMessage(0) };
}

/// Puts back the old clipboard, or plain transcript text when kept.
unsafe fn settle(s: &Shared) {
    if OpenClipboard(None).is_err() {
        return;
    }
    let _ = EmptyClipboard();
    if s.keep {
        render(s);
    } else {
        for (format, bytes) in s.snapshot.lock().unwrap().iter() {
            let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { continue };
            let p = GlobalLock(hg) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(hg));
                continue;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(hg);
            if SetClipboardData(*format, Some(HANDLE(hg.0))).is_err() {
                let _ = GlobalFree(Some(hg));
            }
        }
    }
    let _ = CloseClipboard();
}

/// Copies every memory-backed format on the clipboard. GDI formats (bitmap,
/// metafile, palette) are skipped; Windows rebuilds a bitmap from CF_DIB.
unsafe fn snapshot(hwnd: HWND, s: &Shared) -> Result<(), String> {
    OpenClipboard(Some(hwnd)).map_err(|e| format!("OpenClipboard: {e}"))?;
    let mut out = Vec::new();
    let mut f = 0u32;
    loop {
        f = EnumClipboardFormats(f);
        if f == 0 {
            break;
        }
        // CF_BITMAP 2, CF_METAFILEPICT 3, CF_PALETTE 9, CF_ENHMETAFILE 14, CF_OWNERDISPLAY 0x80
        if matches!(f, 2 | 3 | 9 | 14 | 0x80) || (0x0300..=0x03FF).contains(&f) {
            continue;
        }
        let Ok(h) = GetClipboardData(f) else { continue };
        let hg = HGLOBAL(h.0);
        let size = GlobalSize(hg);
        if size == 0 {
            continue;
        }
        let p = GlobalLock(hg) as *const u8;
        if p.is_null() {
            continue;
        }
        out.push((f, std::slice::from_raw_parts(p, size).to_vec()));
        let _ = GlobalUnlock(hg);
    }
    let _ = CloseClipboard();
    *s.snapshot.lock().unwrap() = out;
    Ok(())
}

/// Empties the clipboard and promises the text, hidden from clipboard
/// history and cloud sync.
unsafe fn publish(hwnd: HWND) -> Result<u32, String> {
    OpenClipboard(Some(hwnd)).map_err(|e| format!("OpenClipboard: {e}"))?;
    let r = (|| {
        EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
        for (name, v) in [
            (w!("ExcludeClipboardContentFromMonitorProcessing"), 1u32),
            (w!("CanIncludeInClipboardHistory"), 0),
            (w!("CanUploadToCloudClipboard"), 0),
        ] {
            let format = RegisterClipboardFormatW(name);
            if format == 0 {
                continue;
            }
            let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, 4) else { continue };
            let p = GlobalLock(hg) as *mut u32;
            if !p.is_null() {
                *p = v;
                let _ = GlobalUnlock(hg);
                if SetClipboardData(format, Some(HANDLE(hg.0))).is_err() {
                    let _ = GlobalFree(Some(hg));
                }
            }
        }
        // A NULL handle is a promise; success also reports NULL, so only a
        // nonzero thread error is a failure.
        SetLastError(ERROR_SUCCESS);
        if let Err(e) = SetClipboardData(CF_UNICODETEXT.0 as u32, None) {
            if e.code().is_err() {
                return Err(format!("SetClipboardData: {e}"));
            }
        }
        Ok(())
    })();
    let _ = CloseClipboard();
    r?;
    Ok(GetClipboardSequenceNumber())
}

/// Settles a transaction still waiting, so the next snapshot holds the
/// user's clipboard and not the last transcript.
fn flush_pending() {
    let Some(prev) = PENDING.lock().unwrap().take() else { return };
    let read = {
        let mut tx = prev.tx.lock().unwrap();
        tx.cancelled = true;
        tx.last_read().is_some()
    };
    if read {
        submit_once(&prev);
    }
    if unsafe { GetClipboardSequenceNumber() } == *prev.sequence.lock().unwrap() {
        unsafe { settle(&prev) };
    }
}

fn pump(s: Arc<Shared>, ready: Sender<Result<(), String>>) {
    flush_pending();
    unsafe {
        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            let _ = ready.send(Err("GetModuleHandle failed".into()));
            return;
        };
        static CLASS: Once = Once::new();
        CLASS.call_once(|| {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("hasty-paste"),
                ..Default::default()
            };
            RegisterClassW(&wc);
        });
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("hasty-paste"),
            w!("hasty"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                let _ = ready.send(Err(format!("CreateWindowEx: {e}")));
                return;
            }
        };
        let raw = Arc::into_raw(s.clone());
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        let published = snapshot(hwnd, &s).and_then(|_| {
            publish(hwnd).inspect_err(|_| settle(&s))
        });
        match published {
            Ok(seq) => {
                *s.sequence.lock().unwrap() = seq;
                s.tx.lock().unwrap().published_at = Instant::now();
                *PENDING.lock().unwrap() = Some(s.clone());
                SetTimer(Some(hwnd), TIMER_ID, 25, None);
                let _ = ready.send(Ok(()));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&msg);
                }
                let _ = KillTimer(Some(hwnd), TIMER_ID);
            }
            Err(e) => {
                let _ = ready.send(Err(e));
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        drop(Arc::from_raw(raw));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_a_read_after_the_chord() {
        let now = Instant::now();
        let mut t = Tx::new();
        t.published_at = now - Duration::from_millis(300);
        assert!(!t.done(now));
        t.receipts.push(now - Duration::from_millis(280));
        t.injected_at = Some(now - Duration::from_millis(250));
        assert!(!t.done(now), "a read before the chord does not count");
        t.receipts.push(now - QUIET);
        assert!(t.done(now));
        let mut t = Tx::new();
        t.published_at = now - TIMEOUT;
        assert!(t.done(now));
        let mut t = Tx::new();
        t.published_at = now - FAILED_TIMEOUT;
        t.injection_failed = true;
        assert!(t.done(now));
    }
}
