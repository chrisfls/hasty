//! macOS: which key types V. A Dvorak or Colemak layout has it elsewhere, and
//! Cmd+V goes by the layout. The Text Input Sources API wants the main thread,
//! so that looks the key up as a take starts and the paste uses what it found.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU16, Ordering};

/// kVK_ANSI_V until the layout has been read.
static V: AtomicU16 = AtomicU16::new(9);

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *const c_void;
    fn TISGetInputSourceProperty(source: *const c_void, key: *const c_void) -> *const c_void;
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    #[allow(clippy::too_many_arguments)]
    fn UCKeyTranslate(layout: *const u8, key: u16, action: u16, modifiers: u32, keyboard: u32, options: u32, dead: *mut u32, max: usize, len: *mut usize, out: *mut u16) -> i32;
    fn LMGetKbdType() -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFRelease(value: *const c_void);
}

pub fn v_key() -> u32 {
    V.load(Ordering::Relaxed) as u32
}

/// Reads the layout in use. Call it on the main thread.
pub fn read_layout() {
    if let Some(k) = find_v() {
        V.store(k, Ordering::Relaxed);
    }
}

/// The key that gives "v" with Command down: non-Latin layouts go back to
/// Latin letters then, and so does "Dvorak - QWERTY ⌘".
fn find_v() -> Option<u16> {
    const DISPLAY: u16 = 3;
    const COMMAND: u32 = 1;
    const NO_DEAD_KEYS: u32 = 1;
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return None;
        }
        // The data belongs to the source, which is released last.
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let layout = if data.is_null() { std::ptr::null() } else { CFDataGetBytePtr(data) };
        let types_v = |key: &u16| {
            let (mut dead, mut len, mut out) = (0, 0, [0u16; 4]);
            let r = UCKeyTranslate(layout, *key, DISPLAY, COMMAND, LMGetKbdType() as u32, NO_DEAD_KEYS, &mut dead, out.len(), &mut len, out.as_mut_ptr());
            r == 0 && len == 1 && out[0] == u16::from(b'v')
        };
        let key = if layout.is_null() { None } else { (0..128).find(types_v) };
        CFRelease(source);
        key
    }
}
