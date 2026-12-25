//! Microphone capture. Unless `audio.always_on` is set, the stream exists only
//! while recording, so the mic indicator stays off and no audio thread runs
//! while idle.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::engine::SAMPLE_RATE;

#[cfg(target_os = "macos")]
mod headset_macos;
#[cfg(target_os = "macos")]
pub use headset_macos::{default_output, muted, set_muted};

/// Last input level (RMS, f32 bits) for the overlay meter.
pub static LEVEL: AtomicU32 = AtomicU32::new(0);

pub fn level() -> f32 {
    f32::from_bits(LEVEL.load(Ordering::Relaxed))
}

/// An open microphone. While `armed`, samples accumulate in `buf`.
pub struct Mic {
    _stream: cpal::Stream,
    buf: Arc<Mutex<Captured>>,
    armed: Arc<AtomicBool>,
    pulse: Arc<Pulse>,
    rate: u32,
    pub device: String,
    pub channel: u16,
    /// Name of the opened input device.
    name: String,
    /// Silent output holding a Bluetooth headset while recording.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    headset: Mutex<Option<cpal::Stream>>,
}

/// The name the settings show and store.
pub fn name_of(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|n| n.name().to_string())
}

/// Input device names, for the settings panel.
pub fn input_devices() -> Vec<String> {
    #[cfg(target_os = "macos")]
    return headset_macos::device_names(true);
    #[cfg(not(target_os = "macos"))]
    cpal::default_host()
        .input_devices()
        .map(|it| it.filter_map(|d| name_of(&d)).collect())
        .unwrap_or_default()
}

/// Output device names, for the cue device picker.
pub fn output_devices() -> Vec<String> {
    #[cfg(target_os = "macos")]
    return headset_macos::device_names(false);
    #[cfg(not(target_os = "macos"))]
    cpal::default_host()
        .output_devices()
        .map(|it| it.filter_map(|d| name_of(&d)).collect())
        .unwrap_or_default()
}

/// How many channels `device_name` records ("" = default device).
pub fn input_channels(device_name: &str) -> u16 {
    find_input(device_name).and_then(|d| d.default_input_config().ok()).map(|c| c.channels()).unwrap_or(1)
}

fn find_input(device_name: &str) -> Option<cpal::Device> {
    let host = cpal::default_host();
    if device_name.is_empty() {
        return host.default_input_device();
    }
    // The name first: supports_input opens the device.
    host.devices()
        .ok()
        .and_then(|it| {
            // The exact name wins over one that only contains it.
            let mut near: Vec<_> = it.filter_map(|d| name_of(&d).filter(|n| n.contains(device_name)).map(|n| (n != device_name, d))).collect();
            near.sort_by_key(|(partial, _)| *partial);
            near.into_iter().map(|(_, d)| d).find(|d| d.supports_input())
        })
        .or_else(|| host.default_input_device())
}

/// True while a MacBook's lid is closed (Handy's clamshell check).
pub fn is_clamshell() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("ioreg")
            .args(["-r", "-k", "AppleClamshellState", "-d", "4"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("\"AppleClamshellState\" = Yes"))
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Whether this is a Mac with a battery, and so a lid (Handy's check).
pub fn is_laptop() -> bool {
    static LAPTOP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LAPTOP.get_or_init(|| {
        cfg!(target_os = "macos")
            && std::process::Command::new("pmset").args(["-g", "batt"]).output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("InternalBattery"))
    })
}

/// The microphone to use now: the clamshell one while the lid is closed.
pub fn wanted_device(a: &crate::config::Audio) -> String {
    if !a.clamshell_microphone.is_empty() && is_clamshell() {
        a.clamshell_microphone.clone()
    } else {
        a.microphone.clone()
    }
}

/// Why the microphone did not open.
#[derive(Debug)]
pub enum OpenError {
    NoDevice,
    /// The system keeps hasty from it.
    Denied,
    Other(String),
}

impl From<cpal::Error> for OpenError {
    fn from(e: cpal::Error) -> Self {
        match e.kind() {
            cpal::ErrorKind::PermissionDenied => OpenError::Denied,
            cpal::ErrorKind::DeviceNotAvailable => OpenError::NoDevice,
            _ => OpenError::Other(e.to_string()),
        }
    }
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::NoDevice => f.write_str("no microphone"),
            OpenError::Denied => f.write_str("access denied"),
            OpenError::Other(e) => f.write_str(e),
        }
    }
}

/// Whether a stream still delivers.
struct Pulse {
    began: Instant,
    /// Milliseconds from `began` to the last sound.
    last: AtomicU64,
    /// Sound came in since the microphone was armed.
    heard: AtomicBool,
    error: AtomicBool,
}

impl Default for Pulse {
    fn default() -> Self {
        Pulse { began: Instant::now(), last: AtomicU64::new(0), heard: AtomicBool::new(false), error: AtomicBool::new(false) }
    }
}

impl Pulse {
    fn now(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    fn failed(&self, now: u64) -> bool {
        let limit = if self.error.load(Ordering::Relaxed) { 700 } else { 5000 };
        now.saturating_sub(self.last.load(Ordering::Relaxed)) > limit
    }
}

fn default_input() -> Option<String> {
    cpal::default_host().default_input_device().and_then(|d| name_of(&d))
}

/// Opens `device_name`; `channel` 0 averages every channel, n records
/// channel n only.
pub fn open(device_name: &str, channel: u16) -> Result<Mic, OpenError> {
    let device = find_input(device_name).ok_or(OpenError::NoDevice)?;
    let config = device.default_input_config().map_err(OpenError::from)?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    let only = match channel as usize {
        0 => None,
        n if n <= channels => Some(n - 1),
        n => {
            crate::log!("microphone has {channels} channels, not {n}; averaging them");
            None
        }
    };
    let buf = Arc::new(Mutex::new(Captured { samples: Vec::with_capacity(rate as usize * 2), start: 0 }));
    let armed = Arc::new(AtomicBool::new(false));

    let sink = buf.clone();
    let on = armed.clone();
    let pulse = Arc::new(Pulse::default());
    let beat = pulse.clone();
    let push = move |mono: &mut dyn Iterator<Item = f32>| {
        beat.last.store(beat.now(), Ordering::Relaxed);
        if !on.load(Ordering::Relaxed) {
            return;
        }
        beat.heard.store(true, Ordering::Relaxed);
        let mut b = sink.lock().unwrap();
        let start = b.samples.len();
        b.samples.extend(mono);
        let new = &b.samples[start..];
        if !new.is_empty() {
            let rms = (new.iter().map(|s| s * s).sum::<f32>() / new.len() as f32).sqrt();
            LEVEL.store(rms.to_bits(), Ordering::Relaxed);
        }
    };
    let doubt = pulse.clone();
    let err = move |e: cpal::Error| {
        // An overrun loses a few samples and the stream goes on, as it does
        // without real-time priority. Anything else is logged once.
        let ends = !matches!(e.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied);
        if ends && !doubt.error.swap(true, Ordering::Relaxed) {
            crate::log!("audio stream error: {e}");
        }
    };
    // Average all channels into mono.
    macro_rules! build {
        ($t:ty, $cfg:expr) => {{
            let push = push.clone();
            let data = move |d: &[$t], _: &_| push(&mut d.chunks(channels).map(|f| mix(f, only, cpal::Sample::to_float_sample)));
            device.build_input_stream($cfg, data, err.clone(), None).map_err(OpenError::from)
        }};
    }
    let build = |cfg: cpal::StreamConfig| match config.sample_format() {
        cpal::SampleFormat::F32 => build!(f32, cfg),
        cpal::SampleFormat::I32 => build!(i32, cfg),
        cpal::SampleFormat::I24 => build!(cpal::I24, cfg),
        cpal::SampleFormat::I16 => build!(i16, cfg),
        f => Err(OpenError::Other(format!("unsupported sample format {f:?}"))),
    };
    // cpal's default on ALSA is two short periods, which can overrun and lose
    // words while the model loads. Dictation can wait 100 ms, on the devices
    // that take it.
    //
    // Windows gets room for 500 ms, as in Handy: the microphone of a Remote
    // Desktop comes in bursts that overrun the default, and half the speech is
    // lost. Its callbacks still come at the pace of the device.
    #[cfg(not(target_os = "macos"))]
    let room = if cfg!(windows) { rate / 2 } else { rate / 10 };
    #[cfg(not(target_os = "macos"))]
    let stream = build(cpal::StreamConfig { buffer_size: cpal::BufferSize::Fixed(room), ..config.config() })
        .or_else(|_| build(config.config()))?;
    #[cfg(target_os = "macos")]
    let stream = build(config.config())?;
    stream.play().map_err(OpenError::from)?;
    let name = name_of(&device).unwrap_or_default();
    Ok(Mic { _stream: stream, buf, armed, pulse, rate, device: device_name.to_string(), channel, name, headset: Mutex::new(None) })
}

fn mix<T: Copy>(frame: &[T], only: Option<usize>, f: impl Fn(T) -> f32) -> f32 {
    match only {
        Some(i) => frame.get(i).map(|s| f(*s)).unwrap_or(0.0),
        None => frame.iter().map(|s| f(*s)).sum::<f32>() / frame.len() as f32,
    }
}

impl Mic {
    /// No more sound comes from it. An error alone does not say so: Windows
    /// reports one when another microphone becomes the default, and this one
    /// goes on.
    pub fn failed(&self) -> bool {
        self.pulse.failed(self.pulse.now())
    }

    /// Whether the next take should open the microphone anew.
    pub fn stale(&self) -> bool {
        self.pulse.error.load(Ordering::Relaxed) || self.failed() || (self.device.is_empty() && default_input().is_some_and(|n| n != self.name))
    }

    /// Whether sound has come in since `arm`. A Bluetooth microphone can take
    /// a second or two.
    pub fn hears(&self) -> bool {
        self.pulse.heard.load(Ordering::Relaxed)
    }

    pub fn arm(&self) {
        self.buf.lock().unwrap().clear();
        self.pulse.heard.store(false, Ordering::Relaxed);
        self.armed.store(true, Ordering::Relaxed);
    }

    /// 16 kHz samples `from..` of the take so far, and the new position.
    /// Leaves out the newest few input samples, whose filter window is not
    /// complete yet, unless `last`. Forgets the input that no later call
    /// needs.
    pub fn since(&self, from: usize, last: bool) -> (Vec<f32>, usize) {
        let rate = self.rate as usize;
        let ratio = SAMPLE_RATE as f64 / rate as f64;
        // The audio callback waits for this lock, and loses sound when it
        // waits long: only copy under it, and resample after.
        let (window, start, to) = {
            let mut b = self.buf.lock().unwrap();
            let end = b.start + b.samples.len();
            let usable = if last { end } else { end.saturating_sub(MARGIN) };
            let to = ((usable as f64 * ratio) as usize).max(from);
            let window = b.samples.clone();
            let start = b.start;
            let done = ((to as f64 / ratio) as usize).saturating_sub(MARGIN).clamp(start, end);
            b.samples.drain(..done - start);
            b.start = done;
            (window, start, to)
        };
        (resample_span(&window, start, rate, SAMPLE_RATE, from, to), to)
    }

    /// AirPods mode: while recording from a Bluetooth headset, plays silence
    /// on its output, which moves the headset to this Mac. macOS only;
    /// `take` releases it.
    pub fn hold_headset(&self) {
        #[cfg(target_os = "macos")]
        {
            let mut held = self.headset.lock().unwrap();
            if held.is_some() {
                return;
            }
            let Some(out) = headset_macos::bluetooth_output_name(&self.name) else {
                return;
            };
            match silent_output(&out) {
                Ok(s) => {
                    crate::log!("holding the headset: silent output on {out}");
                    *held = Some(s);
                }
                Err(e) => crate::log!("cannot hold the headset ({out}): {e}"),
            }
        }
    }

    /// Stops collecting and drops the audio; `since` returns it before.
    pub fn stop(&self) {
        self.armed.store(false, Ordering::Relaxed);
        if self.headset.lock().unwrap().take().is_some() {
            crate::log!("released the headset");
        }
        LEVEL.store(0, Ordering::Relaxed);
        self.buf.lock().unwrap().clear();
    }
}

/// A stream playing silence on the output device named `name`.
#[cfg(target_os = "macos")]
fn silent_output(name: &str) -> Result<cpal::Stream, String> {
    let device = cpal::default_host()
        .devices()
        .map_err(|e| e.to_string())?
        .find(|d| name_of(d).is_some_and(|n| n == name) && d.supports_output())
        .ok_or("the output device is gone")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let format = config.sample_format();
    // All-zero bytes are silence only for signed and float samples.
    if !matches!(
        format,
        cpal::SampleFormat::F32 | cpal::SampleFormat::F64 | cpal::SampleFormat::I8 | cpal::SampleFormat::I16 | cpal::SampleFormat::I32
    ) {
        return Err(format!("unsupported output sample format {format:?}"));
    }
    let stream = device
        .build_output_stream_raw(config.config(), format, |d: &mut cpal::Data, _: &_| d.bytes_mut().fill(0), |_| {}, None)
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// What the microphone heard in this take, from input sample `start` on.
struct Captured {
    samples: Vec<f32>,
    start: usize,
}

impl Captured {
    fn clear(&mut self) {
        self.samples.clear();
        self.start = 0;
    }
}

/// Input samples a filter window reaches on each side, at most: 192 kHz needs
/// 203.
const MARGIN: usize = 256;

/// Windowed-sinc resampler. Enough quality for speech, no dependency.
pub fn resample(x: &[f32], from: usize, to: usize) -> Vec<f32> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    let n_out = (x.len() as f64 * to as f64 / from as f64) as usize;
    resample_span(x, 0, from, to, 0, n_out)
}

/// Output samples `g0..g1` of `resample(x, from, to)`, given `x[start..]`, so
/// a growing buffer can be resampled piece by piece with no seams.
fn resample_span(x: &[f32], start: usize, from: usize, to: usize, g0: usize, g1: usize) -> Vec<f32> {
    if from == to {
        let at = |g: usize| g.saturating_sub(start).min(x.len());
        return x[at(g0)..at(g1)].to_vec();
    }
    let ratio = to as f64 / from as f64;
    let cutoff = ratio.min(1.0) * 0.95;
    let half = 16i64; // taps on each side, in input samples scaled by cutoff
    let width = (half as f64 / cutoff).ceil() as i64;
    let mut out = Vec::with_capacity(g1.saturating_sub(g0));
    for i in g0..g1 {
        let center = i as f64 / ratio;
        let c = center.floor() as i64;
        let (mut acc, mut norm) = (0.0f64, 0.0f64);
        for j in (c - width + 1)..=(c + width) {
            let Some(sample) = usize::try_from(j - start as i64).ok().and_then(|j| x.get(j)) else { continue };
            let t = (j as f64 - center) * cutoff;
            let sinc = if t.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t) };
            let w = 0.5 + 0.5 * (std::f64::consts::PI * t / half as f64).cos(); // Hann
            let k = if t.abs() >= half as f64 { 0.0 } else { sinc * w };
            acc += *sample as f64 * k;
            norm += k;
        }
        out.push(if norm.abs() > 1e-9 { (acc / norm) as f32 } else { 0.0 });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_ends_a_stream_only_when_the_sound_stops() {
        let p = Pulse::default();
        p.last.store(1000, Ordering::Relaxed);
        assert!(!p.failed(1100) && !p.failed(5900));
        assert!(p.failed(6100), "stalled without a word");
        p.error.store(true, Ordering::Relaxed);
        assert!(!p.failed(1500), "the sound goes on");
        assert!(p.failed(1800));
    }

    #[test]
    fn pieces_match_whole() {
        let x: Vec<f32> = (0..9600).map(|i| (i as f32 * 0.05).sin()).collect();
        for rate in [16_000, 44_100, 48_000, 192_000] {
            let whole = resample(&x, rate, 16_000);
            let cut = whole.len() / 2;
            let seen = (cut * rate / 16_000).saturating_sub(MARGIN);
            let mut joined = resample_span(&x, 0, rate, 16_000, 0, cut);
            joined.extend(resample_span(&x[seen..], seen, rate, 16_000, cut, whole.len()));
            assert_eq!(whole, joined, "{rate} Hz");
        }
    }
}
