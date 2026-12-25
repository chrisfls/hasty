//! Start/stop cues. Themes are embedded WAVs; volume scales the 16-bit
//! samples in memory. On Windows with the default output device the cue
//! goes through PlaySound, so no audio stream is opened; a chosen output
//! device (feedback.output_device), or another OS, plays it through cpal on
//! a short-lived thread.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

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

/// Plays a cue; returns how long it takes.
fn play(data: Vec<u8>, device: &str) -> Duration {
    let secs = hound::WavReader::new(&data[..]).map_or(0.0, |r| r.duration() as f64 / r.spec().sample_rate.max(1) as f64);
    let takes = Duration::from_secs_f64(secs);
    #[cfg(windows)]
    if device.is_empty() {
        play_system(data);
        return takes;
    }
    let device = device.to_string();
    std::thread::spawn(move || {
        if let Err(e) = play_cpal(&data, &device) {
            crate::log!("cannot play cue: {e}");
        }
    });
    takes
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
    let (pcm, rate) = read_wav(std::io::Cursor::new(data))?;
    let (done, ended) = flag();
    let next = |out: usize| {
        let pcm = crate::audio::resample(&pcm, rate, out);
        // The last buffers still have to reach the speaker.
        let end = pcm.len() + out * 3 / 20;
        let mut i = 0;
        move || {
            i += 1;
            if i > end {
                ended.store(true, Relaxed);
            }
            pcm.get(i - 1).copied().unwrap_or(0.0)
        }
    };
    output(device, next, &done)
}

fn flag() -> (Arc<AtomicBool>, Arc<AtomicBool>) {
    let f = Arc::new(AtomicBool::new(false));
    (f.clone(), f)
}

/// A WAV as mono samples and their rate.
fn read_wav(r: impl std::io::Read) -> Result<(Vec<f32>, usize), String> {
    let mut r = hound::WavReader::new(r).map_err(|e| e.to_string())?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().map(|s| s.unwrap_or(0.0)).collect(),
        hound::SampleFormat::Int => {
            let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.unwrap_or(0) as f32 / scale).collect()
        }
    };
    let mono = if ch == 1 { raw } else { raw.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect() };
    Ok((mono, spec.sample_rate as usize))
}

/// Plays what `source` gives, a function of the device's rate that returns
/// one mono sample per call, until `done`.
fn output<N: FnMut() -> f32 + Send + 'static>(device: &str, source: impl FnOnce(usize) -> N, done: &AtomicBool) -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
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
    let channels = config.channels() as usize;
    let mut next = source(config.sample_rate() as usize);
    let cfg = config.config();
    let broken = Arc::new(AtomicBool::new(false));
    let gone = broken.clone();
    let err = move |e: cpal::Error| {
        if !matches!(e.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied) {
            crate::log!("sound stream error: {e}");
            gone.store(true, Relaxed);
        }
    };
    macro_rules! build {
        ($t:ty) => {
            dev.build_output_stream(
                cfg,
                move |out: &mut [$t], _: &_| {
                    for frame in out.chunks_mut(channels) {
                        frame.fill(cpal::Sample::from_sample(next().clamp(-1.0, 1.0)));
                    }
                },
                err,
                None,
            )
        };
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
    while !done.load(Relaxed) && !broken.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// A saved recording being played, paused or moved through.
pub struct Player {
    pcm: Arc<Vec<f32>>,
    rate: usize,
    device: String,
    /// Where the playback is, in samples of the recording (f64 bits).
    pos: Arc<AtomicU64>,
    /// Set to end the stream under way, and by it when it ends.
    stopped: Arc<AtomicBool>,
}

impl Player {
    pub fn open(path: &std::path::Path, device: &str) -> Result<Player, String> {
        let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let (pcm, rate) = read_wav(std::io::BufReader::new(f))?;
        Ok(Player { pcm: Arc::new(pcm), rate, device: device.into(), pos: Default::default(), stopped: Arc::new(AtomicBool::new(true)) })
    }

    pub fn playing(&self) -> bool {
        !self.stopped.load(Relaxed)
    }

    pub fn secs(&self) -> f32 {
        self.pcm.len() as f32 / self.rate as f32
    }

    pub fn position(&self) -> f32 {
        (f64::from_bits(self.pos.load(Relaxed)) as f32 / self.rate as f32).min(self.secs())
    }

    pub fn pause(&mut self) {
        self.stopped.store(true, Relaxed);
    }

    pub fn seek(&mut self, secs: f32) {
        let on = self.playing();
        self.pause();
        self.pos = Arc::new(AtomicU64::new((secs.clamp(0.0, self.secs()) as f64 * self.rate as f64).to_bits()));
        if on {
            self.play();
        }
    }

    /// Plays on from where it is, or from the start once at the end.
    pub fn play(&mut self) {
        self.pause();
        let at = if self.position() >= self.secs() - 0.02 { 0.0 } else { f64::from_bits(self.pos.load(Relaxed)) };
        // Its own flag and position, so an older stream that is still closing
        // changes neither.
        self.pos = Arc::new(AtomicU64::new(at.to_bits()));
        self.stopped = Arc::new(AtomicBool::new(false));
        let (pcm, rate, pos, stopped, device) = (self.pcm.clone(), self.rate, self.pos.clone(), self.stopped.clone(), self.device.clone());
        std::thread::spawn(move || {
            let ended = stopped.clone();
            let source = move |out: usize| {
                let step = rate as f64 / out as f64;
                let mut at = at;
                move || {
                    let v = sample_at(&pcm, at);
                    at += step;
                    pos.store(at.to_bits(), Relaxed);
                    if at > pcm.len() as f64 + rate as f64 * 0.15 {
                        ended.store(true, Relaxed);
                    }
                    v
                }
            };
            if let Err(e) = output(&device, source, &stopped) {
                crate::log!("cannot play the recording: {e}");
            }
            stopped.store(true, Relaxed);
        });
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.pause();
    }
}

/// The sample between two others, on a Catmull-Rom curve through four.
fn sample_at(pcm: &[f32], at: f64) -> f32 {
    let i = at as usize;
    if i >= pcm.len() {
        return 0.0;
    }
    let t = (at - i as f64) as f32;
    let y = |k: isize| pcm.get((i as isize + k).max(0) as usize).copied().unwrap_or(0.0);
    let (a, b, c, d) = (y(-1), y(0), y(1), y(2));
    b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
}

/// How long a WAV is, from its header.
pub fn wav_secs(path: &std::path::Path) -> Option<f32> {
    let r = hound::WavReader::open(path).ok()?;
    Some(r.duration() as f32 / r.spec().sample_rate.max(1) as f32)
}

/// Plays the cue that opens a take; returns how long it takes.
pub fn start(f: &Feedback, device: &str) -> Duration {
    wav(f, false).map(|d| play(d, device)).unwrap_or_default()
}

pub fn stop(f: &Feedback, device: &str) {
    if let Some(d) = wav(f, true) {
        play(d, device);
    }
}

/// Plays a cue from the settings panel.
pub fn preview(f: &Feedback, device: &str) {
    start(f, device);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curve_passes_through_the_samples() {
        let pcm = [0.0, 0.5, -0.5, 0.25];
        for (i, v) in pcm.iter().enumerate() {
            assert_eq!(sample_at(&pcm, i as f64), *v);
        }
        assert!(sample_at(&pcm, 0.5) > 0.0 && sample_at(&pcm, 9.0) == 0.0);
    }

    #[test]
    fn the_start_cues_have_a_length() {
        for cue in [MARIMBA[0], POP[0]] {
            let r = hound::WavReader::new(cue).unwrap();
            assert!((0.1..2.0).contains(&(r.duration() as f64 / r.spec().sample_rate as f64)));
        }
    }

    #[test]
    fn a_player_moves_within_its_recording() {
        let mut p = Player { pcm: Arc::new(vec![0.0; 32_000]), rate: 16_000, device: String::new(), pos: Default::default(), stopped: Arc::new(AtomicBool::new(true)) };
        assert_eq!((p.secs(), p.position(), p.playing()), (2.0, 0.0, false));
        p.seek(1.5);
        assert_eq!(p.position(), 1.5);
        p.seek(9.0);
        assert_eq!(p.position(), 2.0);
    }
}
