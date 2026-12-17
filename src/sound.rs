//! Start/stop cues, embedded and played by winmm (no audio output stream).

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

static START: &[u8] = include_bytes!("../assets/marimba_start.wav");
static STOP: &[u8] = include_bytes!("../assets/marimba_stop.wav");

fn play(wav: &'static [u8]) {
    unsafe {
        let _ = PlaySoundW(PCWSTR(wav.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

pub fn start() {
    play(START)
}

pub fn stop() {
    play(STOP)
}
