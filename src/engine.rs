//! Model loading, VAD trimming, chunking and transcription.

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Instant;

use transcribe_cpp::{Backend, Feature, Model, ModelOptions, RunOptions, Session, VadSession};

use crate::config::Config;
use crate::log;

pub const SAMPLE_RATE: usize = 16_000;
/// Longest piece handed to a model that lacks long-form support.
const MAX_CHUNK_SECS: usize = 28;

static INIT: Once = Once::new();

fn init_backends() {
    INIT.call_once(|| {
        if let Err(e) = transcribe_cpp::init_backends_default() {
            log!("backend init failed: {e}");
        }
    });
}

pub struct Engine {
    session: Option<(Session, bool)>, // (session, supports long form)
    vad: Option<VadSession>,
    vad_frame: usize,
    pub last_used: Instant,
}

impl Engine {
    pub fn new() -> Self {
        Engine { session: None, vad: None, vad_frame: 512, last_used: Instant::now() }
    }

    pub fn is_loaded(&self) -> bool {
        self.session.is_some()
    }

    /// Frees the model and VAD; ggml returns the memory to the OS.
    pub fn unload(&mut self) {
        if self.session.take().is_some() {
            log!("model unloaded");
        }
        self.vad = None;
    }

    pub fn load(&mut self, cfg: &Config) -> Result<(), String> {
        if self.session.is_some() {
            return Ok(());
        }
        init_backends();
        let t = Instant::now();
        let path = cfg.model_path();
        let (backend, device) = pick_device(cfg);
        let model = Model::load_with(&path, &ModelOptions { backend, device, ..Default::default() })
            .or_else(|e| {
                log!("load on {backend:?} failed ({e}); retrying on CPU");
                Model::load_with(&path, &ModelOptions { backend: Backend::Cpu, ..Default::default() })
            })
            .map_err(|e| format!("cannot load {}: {e}", path.display()))?;
        let long = model.supports(Feature::LongForm);
        log!(
            "loaded {} ({}) on {} in {} ms, long-form={long}",
            model.arch(),
            path.display(),
            model.backend(),
            t.elapsed().as_millis()
        );
        let session = model.session().map_err(|e| e.to_string())?;
        self.session = Some((session, long));
        Ok(())
    }

    fn load_vad(&mut self) -> Option<&mut VadSession> {
        if self.vad.is_none() {
            init_backends();
            let name = "silero-vad-v6.2-F32.gguf";
            let path = [exe_dir().join(name), Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(name)]
                .into_iter()
                .find(|p| p.is_file())
                .unwrap_or_else(|| exe_dir().join(name));
            let model = Model::load_with(&path, &ModelOptions { backend: Backend::Cpu, ..Default::default() })
                .map_err(|e| log!("VAD unavailable: {e}"))
                .ok()?;
            self.vad_frame = model.vad_info().map(|i| i.frame_samples as usize).unwrap_or(512);
            self.vad = model.vad_session().ok();
        }
        self.vad.as_mut()
    }

    /// Returns the speech regions of `pcm` (sample ranges), padded, merged.
    fn speech_regions(&mut self, pcm: &[f32], threshold: f32) -> Option<Vec<(usize, usize)>> {
        self.load_vad()?;
        let frame = self.vad_frame;
        let vad = self.vad.as_mut()?;
        vad.stream_reset();
        let whole = pcm.len() / frame * frame;
        let probs = vad.stream_feed(&pcm[..whole]).ok()?.probs;
        let pad = SAMPLE_RATE / 4; // 250 ms each side
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (i, p) in probs.iter().enumerate() {
            if *p < threshold {
                continue;
            }
            let (s, e) = ((i * frame).saturating_sub(pad), ((i + 1) * frame + pad).min(pcm.len()));
            match out.last_mut() {
                Some(last) if s <= last.1 => last.1 = e,
                _ => out.push((s, e)),
            }
        }
        Some(out)
    }

    /// Transcribes 16 kHz mono PCM. Empty string when nobody spoke.
    pub fn transcribe(&mut self, cfg: &Config, pcm: &[f32]) -> Result<String, String> {
        self.last_used = Instant::now();
        let t = Instant::now();
        // Trim silence with Silero; skip the model entirely on no speech.
        let pieces: Vec<Vec<f32>> = if cfg.transcription.vad {
            match self.speech_regions(pcm, cfg.transcription.vad_threshold) {
                Some(r) if r.is_empty() => return Ok(String::new()),
                Some(r) => group(pcm, &r),
                None => vec![pcm.to_vec()],
            }
        } else {
            vec![pcm.to_vec()]
        };
        self.load(cfg)?;
        let (session, long) = self.session.as_mut().unwrap();
        let opts = RunOptions {
            language: cfg.language(),
            vocabulary: cfg.transcription.custom_words.clone(),
            target_language: cfg.transcription.translate_to_english.then(|| "en".to_string()),
            ..Default::default()
        };
        let mut text = String::new();
        for piece in pieces {
            let parts: Vec<&[f32]> = if *long || !cfg.transcription.chunk_long_audio {
                vec![&piece[..]]
            } else {
                piece.chunks(MAX_CHUNK_SECS * SAMPLE_RATE).collect()
            };
            for p in parts {
                let r = session.run(p, &opts).map_err(|e| e.to_string())?;
                let s = r.text.trim();
                if !s.is_empty() {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(s);
                }
            }
        }
        log!(
            "transcribed {:.1}s audio in {} ms",
            pcm.len() as f32 / SAMPLE_RATE as f32,
            t.elapsed().as_millis()
        );
        self.last_used = Instant::now();
        Ok(text)
    }
}

/// Joins speech regions into pieces of at most MAX_CHUNK_SECS, cutting only
/// at silences, so chunked models never split a word.
fn group(pcm: &[f32], regions: &[(usize, usize)]) -> Vec<Vec<f32>> {
    let max = MAX_CHUNK_SECS * SAMPLE_RATE;
    let mut out: Vec<Vec<f32>> = vec![Vec::new()];
    for &(s, e) in regions {
        let cur = out.last_mut().unwrap();
        if !cur.is_empty() && cur.len() + (e - s) > max {
            out.push(Vec::new());
        }
        out.last_mut().unwrap().extend_from_slice(&pcm[s..e]);
    }
    out
}

fn pick_device(cfg: &Config) -> (Backend, Option<transcribe_cpp::Device>) {
    match cfg.engine.accelerator.as_str() {
        "cpu" => (Backend::Cpu, None),
        "auto" if cfg.engine.gpu_device.is_empty() => (Backend::Auto, None),
        _ => {
            let want = cfg.engine.gpu_device.to_lowercase();
            let dev = if want.is_empty() {
                None
            } else {
                transcribe_cpp::devices().into_iter().find(|d| {
                    d.name.to_lowercase().contains(&want) || d.description.to_lowercase().contains(&want)
                })
            };
            (Backend::Auto, dev)
        }
    }
}

pub fn list_devices() {
    for (name, desc) in devices() {
        println!("{name:<10} {desc}");
    }
}

/// (name, description) of every compute device.
pub fn devices() -> Vec<(String, String)> {
    init_backends();
    transcribe_cpp::devices().into_iter().map(|d| (d.name, d.description)).collect()
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}
