//! Start/stop cues. Themes are embedded WAVs; volume scales the 16-bit
//! samples in memory. On Windows with the default output device the cue
//! goes through PlaySound, so no audio stream is opened; a chosen output
//! device (feedback.output_device), or another OS, plays it through cpal on
//! a short-lived thread.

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

fn play(data: Vec<u8>, device: &str) {
    #[cfg(windows)]
    if device.is_empty() {
        return play_system(data);
    }
    let device = device.to_string();
    std::thread::spawn(move || {
        if let Err(e) = play_cpal(&data, &device) {
            crate::log!("cannot play cue: {e}");
        }
    });
}

#[cfg(windows)]
fn play_system(data: Vec<u8>) {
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

fn play_cpal(data: &[u8], device: &str) -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let mut r = hound::WavReader::new(std::io::Cursor::new(data)).map_err(|e| e.to_string())?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().map(|s| s.unwrap_or(0.0)).collect(),
        hound::SampleFormat::Int => {
            let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.unwrap_or(0) as f32 / scale).collect()
        }
    };
    let mono: Vec<f32> = raw.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
    let host = cpal::default_host();
    let dev = if device.is_empty() {
        host.default_output_device()
    } else {
        host.devices()
            .ok()
            .and_then(|mut it| it.find(|d| crate::audio::name_of(d).is_some_and(|n| n.contains(device)) && d.supports_output()))
            .or_else(|| host.default_output_device())
    }
    .ok_or("no output device")?;
    let config = dev.default_output_config().map_err(|e| e.to_string())?;
    let rate = config.sample_rate() as usize;
    let out_ch = config.channels() as usize;
    let pcm = std::sync::Arc::new(crate::audio::resample(&mono, spec.sample_rate as usize, rate));
    let secs = pcm.len() as f64 / rate as f64;
    let pos = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let cfg = config.config();
    let err = |e: cpal::Error| {
        if !matches!(e.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied) {
            crate::log!("cue stream error: {e}");
        }
    };
    macro_rules! build {
        ($t:ty) => {{
            let (pcm, pos) = (pcm.clone(), pos.clone());
            dev.build_output_stream(
                cfg,
                move |out: &mut [$t], _: &_| {
                    for frame in out.chunks_mut(out_ch) {
                        let i = pos.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let v = pcm.get(i).copied().unwrap_or(0.0);
                        frame.fill(cpal::Sample::from_sample(v.clamp(-1.0, 1.0)));
                    }
                },
                err,
                None,
            )
        }};
    }
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::I24 => build!(cpal::I24),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::U16 => build!(u16),
        f => return Err(format!("unsupported output format {f:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    std::thread::sleep(std::time::Duration::from_secs_f64(secs + 0.15));
    Ok(())
}

pub fn start(f: &Feedback, device: &str) {
    if let Some(d) = wav(f, false) {
        play(d, device)
    }
}

pub fn stop(f: &Feedback, device: &str) {
    if let Some(d) = wav(f, true) {
        play(d, device)
    }
}

/// Plays a cue from the settings panel.
pub fn preview(f: &Feedback, device: &str) {
    start(f, device)
}

/// Plays a .wav file, such as a saved recording.
pub fn play_file(path: &std::path::Path, device: &str) {
    if let Ok(d) = std::fs::read(path) {
        play(d, device)
    }
}
