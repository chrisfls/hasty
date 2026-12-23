//! Model loading, VAD trimming, language detection, chunking, live
//! streaming and transcription.

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Instant;

use transcribe_cpp::{
    Backend, Feature, LangIdOptions, LangIdSession, Model, ModelOptions, RunOptions, Session, Stream, StreamOptions, Task,
    VadSession,
};

use crate::config::Config;
use crate::langdetect::{self, Fallback, IdentifyError, ModelLanguages, Plan};
use crate::{catalog, chinese, log};

pub const SAMPLE_RATE: usize = 16_000;
/// Longest piece handed to a model that lacks long-form support.
const MAX_CHUNK_SECS: usize = 28;
/// earshot scores 16 ms frames.
const EARSHOT_FRAME: usize = 256;

static INIT: Once = Once::new();

fn init_backends() {
    INIT.call_once(|| {
        if let Err(e) = transcribe_cpp::init_backends_default() {
            log!("backend init failed: {e}");
        }
    });
}

/// What the loaded model can do.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub arch: String,
    pub backend: String,
    pub languages: Vec<String>,
    pub detects: bool,
    pub streaming: bool,
    pub translate: bool,
    pub long_form: bool,
}

/// A transcript and the language it was decoded in, when known.
#[derive(Clone, Debug, Default)]
pub struct Output {
    pub text: String,
    pub language: Option<String>,
    /// selected | model | detected | fallback
    pub language_source: &'static str,
}

pub struct Engine {
    session: Option<Session>,
    info: Option<Info>,
    silero: Option<VadSession>,
    silero_frame: usize,
    earshot: Option<Box<earshot::Detector>>,
    langid: Option<LangIdSession>,
    pub last_used: Instant,
}

impl Engine {
    pub fn new() -> Self {
        Engine {
            session: None,
            info: None,
            silero: None,
            silero_frame: 512,
            earshot: None,
            langid: None,
            last_used: Instant::now(),
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.session.is_some()
    }

    pub fn info(&self) -> Option<&Info> {
        self.info.as_ref()
    }

    /// Frees the model, VAD and detector; ggml returns the memory to the OS.
    pub fn unload(&mut self) {
        if self.session.take().is_some() {
            log!("model unloaded");
        }
        self.info = None;
        self.silero = None;
        self.earshot = None;
        self.langid = None;
    }

    pub fn load(&mut self, cfg: &Config) -> Result<(), String> {
        if self.session.is_some() {
            return Ok(());
        }
        init_backends();
        let t = Instant::now();
        let path = cfg.model_path();
        if !path.exists() {
            return Err(format!("model not found: {} (download one with `hasty models download <id>`)", path.display()));
        }
        let (backend, device) = pick_device(cfg);
        let model = Model::load_with(&path, &ModelOptions { backend, device, ..Default::default() })
            .or_else(|e| {
                log!("load on {backend:?} failed ({e}); retrying on CPU");
                Model::load_with(&path, &ModelOptions { backend: Backend::Cpu, ..Default::default() })
            })
            .map_err(|e| format!("cannot load {}: {e}", path.display()))?;
        let caps = model.capabilities().map_err(|e| format!("{} is not a speech model: {e}", path.display()))?;
        let info = Info {
            arch: model.arch().to_string(),
            backend: model.backend().to_string(),
            languages: caps.languages.clone(),
            detects: caps.supports_language_detect,
            streaming: caps.supports_streaming,
            translate: caps.supports_translate,
            long_form: model.supports(Feature::LongForm),
        };
        log!(
            "loaded {} ({}) on {} in {} ms, long-form={}, streaming={}, languages={}",
            info.arch,
            path.display(),
            info.backend,
            t.elapsed().as_millis(),
            info.long_form,
            info.streaming,
            info.languages.len()
        );
        let session = model.session().map_err(|e| e.to_string())?;
        self.session = Some(session);
        self.info = Some(info);
        Ok(())
    }

    fn load_silero(&mut self) -> Option<&mut VadSession> {
        if self.silero.is_none() {
            init_backends();
            let name = "silero-vad-v6.2-F32.gguf";
            // Beside the exe (Windows zip), in ../share/hasty (install.sh), or
            // in the checkout it was built from.
            let path = [
                exe_dir().join(name),
                exe_dir().join("../share/hasty").join(name),
                Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(name),
            ]
                .into_iter()
                .find(|p| p.is_file())
                .unwrap_or_else(|| exe_dir().join(name));
            let model = Model::load_with(&path, &ModelOptions { backend: Backend::Cpu, ..Default::default() })
                .map_err(|e| log!("Silero VAD unavailable: {e}"))
                .ok()?;
            self.silero_frame = model.vad_info().map(|i| i.frame_samples as usize).unwrap_or(512);
            self.silero = model.vad_session().ok();
        }
        self.silero.as_mut()
    }

    /// Speech probability per frame, and the frame length in samples.
    fn vad_probs(&mut self, cfg: &Config, pcm: &[f32]) -> Option<(Vec<f32>, usize)> {
        if cfg.transcription.vad_backend == "earshot" {
            let det = self.earshot.get_or_insert_with(earshot::Detector::default_boxed);
            det.reset();
            let mut frame = [0f32; EARSHOT_FRAME];
            let probs = pcm
                .chunks_exact(EARSHOT_FRAME)
                .map(|c| {
                    for (d, s) in frame.iter_mut().zip(c) {
                        *d = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
                    }
                    det.predict_f32(&frame)
                })
                .collect();
            return Some((probs, EARSHOT_FRAME));
        }
        self.load_silero()?;
        let frame = self.silero_frame;
        let vad = self.silero.as_mut()?;
        vad.stream_reset();
        let whole = pcm.len() / frame * frame;
        Some((vad.stream_feed(&pcm[..whole]).ok()?.probs, frame))
    }

    /// The speech regions of `pcm` (sample ranges), padded, merged.
    fn speech_regions(&mut self, cfg: &Config, pcm: &[f32]) -> Option<Vec<(usize, usize)>> {
        let (probs, frame) = self.vad_probs(cfg, pcm)?;
        let threshold = cfg.transcription.vad_threshold;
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

    /// The language plan for the loaded model and the current settings.
    pub fn plan(&self, cfg: &Config) -> Plan {
        let info = self.info.clone().unwrap_or_default();
        plan_for(cfg, &info.languages, info.detects, info.streaming)
    }

    fn identify(&mut self, speech: &[f32], allowed: &[String]) -> Result<(Vec<(String, f32)>, f32), IdentifyError> {
        if self.langid.is_none() {
            let path = detector_path().ok_or(IdentifyError::Missing)?;
            init_backends();
            let model = Model::load_with(&path, &ModelOptions { backend: Backend::Cpu, ..Default::default() })
                .map_err(|e| IdentifyError::Failed(format!("cannot load the detector: {e}")))?;
            self.langid = Some(model.langid_session().map_err(|e| IdentifyError::Failed(e.to_string()))?);
        }
        let mut opts = LangIdOptions::default();
        opts.allowed = Some(allowed.to_vec());
        let r = self.langid.as_mut().unwrap().run(speech, &opts).map_err(|e| IdentifyError::Failed(e.to_string()))?;
        Ok((r.candidates.into_iter().map(|c| (c.code, c.p)).collect(), r.allowed_mass))
    }

    /// Transcribes 16 kHz mono PCM. Empty text when nobody spoke.
    pub fn transcribe(&mut self, cfg: &Config, pcm: &[f32]) -> Result<String, String> {
        self.run(cfg, pcm).map(|o| o.text)
    }

    pub fn run(&mut self, cfg: &Config, pcm: &[f32]) -> Result<Output, String> {
        self.last_used = Instant::now();
        let t = Instant::now();
        let audio_secs = pcm.len() as f32 / SAMPLE_RATE as f32;
        // Trim silence; skip the model entirely on no speech.
        let regions = if cfg.transcription.vad { self.speech_regions(cfg, pcm) } else { None };
        let pieces: Vec<Vec<f32>> = match &regions {
            Some(r) if r.is_empty() => {
                log!("no speech in {audio_secs:.1}s of audio");
                return Ok(Output { language_source: "model", ..Default::default() });
            }
            Some(r) => group(pcm, r),
            None => vec![pcm.to_vec()],
        };
        self.load(cfg)?;
        let info = self.info.clone().unwrap_or_default();
        let plan = self.plan(cfg);
        let decision = if plan.detects() {
            let window = cfg.transcription.language_detection_window_secs.max(1) as usize * SAMPLE_RATE;
            let head: Vec<f32> = pieces.iter().flatten().take(window).copied().collect();
            let speech = detector_path().is_some().then_some(&head[..]);
            plan.decide(speech, |s, a| self.identify(s, a))
        } else {
            plan.decide(None, |_, _| Err(IdentifyError::Missing))
        };
        let session = self.session.as_mut().unwrap();
        let (task, target_language) = translation(cfg.transcription.translate_to_english, info.translate, decision.language.as_deref());
        let opts = RunOptions {
            task,
            language: decision.language.clone(),
            target_language: target_language.clone(),
            vocabulary: cfg.transcription.custom_words.clone(),
            ..Default::default()
        };
        let whole = info.long_form || info.streaming || !cfg.transcription.chunk_long_audio;
        let mut text = String::new();
        let mut detected: Option<String> = None;
        for piece in pieces {
            let parts: Vec<&[f32]> = if whole { vec![&piece[..]] } else { piece.chunks(MAX_CHUNK_SECS * SAMPLE_RATE).collect() };
            for p in parts {
                let r = session.run(p, &opts).map_err(|e| e.to_string())?;
                if detected.is_none() {
                    detected = r.language.clone();
                }
                let s = r.text.trim();
                if !s.is_empty() {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(s);
                }
            }
        }
        let language = decision.language.clone().or(detected);
        let text = finish_text(cfg, &text, target_language.as_deref().or(language.as_deref()));
        let millis = t.elapsed().as_millis();
        let translated = target_language.map(|t| format!(", translated to {t}")).unwrap_or_default();
        log!("transcribed {audio_secs:.1}s audio in {millis} ms (language {}{translated})", language.as_deref().unwrap_or("?"));
        self.last_used = Instant::now();
        Ok(Output { text, language, language_source: decision.source.as_str() })
    }

    /// Whether the loaded model decodes live (it must be loaded).
    pub fn streams(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.streaming)
    }

    /// Runs `f` with a live stream on the loaded model. A stream's language
    /// is fixed before any audio, so a plan that would detect falls back,
    /// as in Handy.
    pub fn with_stream<R>(&mut self, cfg: &Config, f: impl FnOnce(&mut Stream<'_>, Option<&str>) -> R) -> Result<R, String> {
        self.load(cfg)?;
        let language = match self.plan(cfg) {
            Plan::Fixed { language, .. } => Some(language),
            Plan::Native => None,
            Plan::Detect { languages, fallback: Fallback::FirstLanguage, .. } => languages.first().cloned(),
            Plan::Detect { fallback: Fallback::Native, .. } => None,
        };
        let opts = RunOptions {
            language: language.clone(),
            vocabulary: cfg.transcription.custom_words.clone(),
            ..Default::default()
        };
        let session = self.session.as_mut().ok_or("model not loaded")?;
        let mut stream = session.stream(&opts, &StreamOptions::default()).map_err(|e| e.to_string())?;
        let r = f(&mut stream, language.as_deref());
        drop(stream);
        self.last_used = Instant::now();
        Ok(r)
    }
}

/// The task and target language of a run. The engine translates only under
/// Task::Translate, and models reject English to English, so speech known to
/// be English is transcribed.
fn translation(to_english: bool, supported: bool, source: Option<&str>) -> (Task, Option<String>) {
    if to_english && supported && source != Some("en") {
        (Task::Translate, Some("en".to_string()))
    } else {
        (Task::Transcribe, None)
    }
}

/// The language plan for a model with these traits.
pub fn plan_for(cfg: &Config, languages: &[String], detects: bool, streaming: bool) -> Plan {
    let t = &cfg.transcription;
    let intent = if t.language.is_empty() { "auto" } else { t.language.as_str() };
    let m = ModelLanguages { languages, detects, streaming };
    langdetect::plan(intent, &t.spoken_languages, &m, t.language_detection == "always", &catalog::detector_labels())
}

/// The shared language detector, when downloaded (ours or Handy's copy).
pub fn detector_path() -> Option<PathBuf> {
    catalog::detector().and_then(|e| e.path())
}

/// Script conversion for Chinese output.
pub fn finish_text(cfg: &Config, text: &str, language: Option<&str>) -> String {
    match cfg.transcription.chinese_script.as_str() {
        "" | "as_transcribed" => text.to_string(),
        script => chinese::convert(text, script, language),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_only_other_languages_on_models_that_can() {
        let to_english = (Task::Translate, Some("en".to_string()));
        let as_spoken = (Task::Transcribe, None);
        assert_eq!(translation(true, true, Some("pt")), to_english);
        assert_eq!(translation(true, true, None), to_english);
        assert_eq!(translation(true, true, Some("en")), as_spoken);
        assert_eq!(translation(true, false, Some("pt")), as_spoken);
        assert_eq!(translation(false, true, Some("pt")), as_spoken);
    }
}
