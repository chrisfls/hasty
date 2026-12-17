//! Start/stop cues. Themes are embedded WAVs; volume scales the 16-bit
//! samples in memory, so no audio output stream is ever opened.

use crate::config::Feedback;

static MARIMBA: [&[u8]; 2] = [include_bytes!("../assets/marimba_start.wav"), include_bytes!("../assets/marimba_stop.wav")];
static POP: [&[u8]; 2] = [include_bytes!("../assets/pop_start.wav"), include_bytes!("../assets/pop_stop.wav")];

fn wav(f: &Feedback, stop: bool) -> Option<Vec<u8>> {
    let i = stop as usize;
    let mut data = match f.sound_theme.as_str() {
        "pop" => POP[i].to_vec(),
        "custom" => std::fs::read(if stop { &f.custom_stop } else { &f.custom_start }).ok()?,
        _ => MARIMBA[i].to_vec(),
    };
    let vol = f.volume.clamp(0.0, 1.0);
    if vol < 0.999 {
        scale(&mut data, vol);
    }
    Some(data)
}

/// Scales 16-bit PCM samples in place; leaves other formats alone.
fn scale(d: &mut [u8], vol: f32) {
    if d.len() < 12 || &d[..4] != b"RIFF" {
        return;
    }
    let mut i = 12;
    let mut bits = 0;
    while i + 8 <= d.len() {
        let id = [d[i], d[i + 1], d[i + 2], d[i + 3]];
        let len = u32::from_le_bytes([d[i + 4], d[i + 5], d[i + 6], d[i + 7]]) as usize;
        let body = i + 8;
        if &id == b"fmt " && body + 16 <= d.len() {
            bits = u16::from_le_bytes([d[body + 14], d[body + 15]]);
        }
        if &id == b"data" && bits == 16 {
            let end = (body + len).min(d.len());
            for s in d[body..end].chunks_exact_mut(2) {
                let v = (i16::from_le_bytes([s[0], s[1]]) as f32 * vol) as i16;
                s.copy_from_slice(&v.to_le_bytes());
            }
            return;
        }
        i = body + len + (len & 1);
    }
}

#[cfg(windows)]
fn play(data: Vec<u8>) {
    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // SND_ASYNC reads the buffer while playing, so it must outlive the call.
    static mut CUR: Vec<u8> = Vec::new();
    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, SND_NODEFAULT); // stop the previous cue
        let cur = &mut *std::ptr::addr_of_mut!(CUR);
        *cur = data;
        let _ = PlaySoundW(PCWSTR(cur.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

#[cfg(not(windows))]
fn play(_data: Vec<u8>) {}

pub fn start(f: &Feedback) {
    if let Some(d) = wav(f, false) {
        play(d)
    }
}

pub fn stop(f: &Feedback) {
    if let Some(d) = wav(f, true) {
        play(d)
    }
}

/// Plays a cue from the settings panel.
pub fn preview(f: &Feedback) {
    start(f)
}

/// Plays a .wav file, such as a saved recording.
pub fn play_file(path: &std::path::Path) {
    if let Ok(d) = std::fs::read(path) {
        play(d)
    }
}
