//! Model loading, VAD trimming, language detection, chunking, live
//! streaming and transcription.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;
use std::time::Instant;

use transcribe_cpp::{
    Backend, BackendMask, CancelToken, Feature, LangIdOptions, LangIdSession, Model, ModelOptions, RunOptions, Session, Stream, StreamOptions, Task,
    VadSession,
};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::langdetect::{self, Decision, Fallback, IdentifyError, ModelLanguages, Plan};
use crate::{catalog, chinese, log, text};

pub const SAMPLE_RATE: usize = 16_000;
/// Longest piece handed to a model that lacks long-form support.
const MAX_CHUNK_SECS: usize = 28;
/// earshot scores 16 ms frames.
const EARSHOT_FRAME: usize = 256;

/// Ends whatever the engine is running, from any thread; see worker::abort.
pub fn cancel_token() -> &'static CancelToken {
    static TOKEN: std::sync::OnceLock<CancelToken> = std::sync::OnceLock::new();
    TOKEN.get_or_init(CancelToken::new)
}

/// Set when the backend failed, as when a graphics driver resets: it may fail
/// every later run in this process too.
static LOST: AtomicBool = AtomicBool::new(false);

pub fn lost() -> bool {
    LOST.load(Ordering::Relaxed)
}

pub fn run_error(e: transcribe_cpp::Error) -> String {
    if e.kind() == transcribe_cpp::ErrorKind::Backend {
        LOST.store(true, Ordering::Relaxed);
    }
    e.to_string()
}

static INIT: Once = Once::new();
static CPU_ONLY: AtomicBool = AtomicBool::new(false);

/// Keeps this process off the GPU, whose driver code runs as soon as its
/// backend registers. Only counts before the first model loads.
pub fn use_cpu_only() {
    CPU_ONLY.store(true, Ordering::Relaxed);
}

fn init_backends() {
    INIT.call_once(|| {
        let r = if CPU_ONLY.load(Ordering::Relaxed) {
            transcribe_cpp::init_backends_with(None::<&Path>, BackendMask::CPU)
        } else {
            transcribe_cpp::init_backends_default()
        };
        if let Err(e) = r {
            log!("backend init failed: {e}");
        }
    });
}

/// What the loaded model can do.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Info {
    pub arch: String,
    pub backend: String,
    pub languages: Vec<String>,
    pub detects: bool,
    pub streaming: bool,
    pub translate: bool,
    pub long_form: bool,
    /// Takes the custom words as a prompt.
    pub vocabulary: bool,
}

impl Info {
    pub fn on_gpu(&self) -> bool {
        let b = self.backend.to_lowercase();
        !["cpu", "blas", "accelerate"].iter().any(|c| b.contains(c))
    }
}

/// A cleaned transcript and the language that was spoken, when known.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Output {
    pub text: String,
    pub language: Option<String>,
    /// selected | model | detected | fallback
    pub language_source: String,
}

/// A transcript in the making, fed one part of the audio at a time.
#[derive(Default)]
pub struct Take {
    text: String,
    decision: Option<Decision>,
    detected: Option<String>,
    target: Option<String>,
    /// Samples fed so far.
    samples: usize,
    millis: u128,
}

pub struct Engine {
    session: Option<Session>,
    /// The file the session came from.
    path: PathBuf,
    info: Option<Info>,
    silero: Option<Vad>,
    earshot: Option<Vad>,
    langid: Option<LangIdSession>,
}

/// A voice detector: the chance of speech in each frame of audio.
enum Vad {
    /// With the samples of its frames.
    Silero(VadSession, usize),
    Earshot(Box<earshot::Detector>),
}

impl Vad {
    fn silero() -> Option<Vad> {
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
        let frame = model.vad_info().map(|i| i.frame_samples as usize).unwrap_or(512);
        Some(Vad::Silero(model.vad_session().ok()?, frame))
    }

    fn frame(&self) -> usize {
        match self {
            Vad::Silero(_, frame) => *frame,
            Vad::Earshot(_) => EARSHOT_FRAME,
        }
    }

    fn reset(&mut self) {
        match self {
            Vad::Silero(v, _) => {
                v.stream_reset();
            }
            Vad::Earshot(d) => d.reset(),
        }
    }

    /// The next frames, after those since the last reset. Audio past the last
    /// whole frame is left out.
    fn probs(&mut self, pcm: &[f32]) -> Option<Vec<f32>> {
        let whole = pcm.len() / self.frame() * self.frame();
        match self {
            Vad::Silero(v, _) => Some(v.stream_feed(&pcm[..whole]).ok()?.probs),
            Vad::Earshot(d) => {
                let mut frame = [0f32; EARSHOT_FRAME];
                let probs = pcm.chunks_exact(EARSHOT_FRAME).map(|c| {
                    for (d, s) in frame.iter_mut().zip(c) {
                        *d = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
                    }
                    d.predict_f32(&frame)
                });
                Some(probs.collect())
            }
        }
    }
}

/// Passes only speech on to a live stream, with Handy's timings: 60 ms of
/// voice open it, and it takes the 450 ms before them along; it stays open
/// 1650 ms after the last voice, as a stream needs the pause to end a word.
pub struct Gate {
    /// None passes everything.
    vad: Option<Vad>,
    threshold: f32,
    /// Audio short of a whole frame.
    rest: Vec<f32>,
    smooth: Smooth,
}

impl Gate {
    pub fn pass(&mut self, pcm: &[f32]) -> Vec<f32> {
        let Some(vad) = &mut self.vad else { return pcm.to_vec() };
        self.rest.extend_from_slice(pcm);
        let frame = vad.frame();
        let whole = self.rest.len() / frame * frame;
        let ready: Vec<f32> = self.rest.drain(..whole).collect();
        let Some(probs) = vad.probs(&ready) else { return ready };
        let mut out = Vec::new();
        for (f, p) in ready.chunks_exact(frame).zip(probs) {
            self.smooth.step(f, p >= self.threshold, &mut out);
        }
        out
    }

    /// The end of the last word, which filled no whole frame.
    pub fn last(&mut self) -> Vec<f32> {
        let rest = std::mem::take(&mut self.rest);
        if self.smooth.left > 0 { rest } else { Vec::new() }
    }
}

#[derive(Default)]
struct Smooth {
    /// The samples just heard while closed.
    before: Vec<f32>,
    /// Samples of voice in a row while closed.
    voice: usize,
    /// Samples still to pass while no voice comes; open while above 0.
    left: usize,
}

impl Smooth {
    const OPEN: usize = SAMPLE_RATE * 60 / 1000;
    const BEFORE: usize = SAMPLE_RATE * 450 / 1000;
    const AFTER: usize = SAMPLE_RATE * 1650 / 1000;

    fn step(&mut self, frame: &[f32], voice: bool, out: &mut Vec<f32>) {
        if self.left > 0 {
            self.left = if voice { Self::AFTER } else { self.left.saturating_sub(frame.len()) };
            return out.extend_from_slice(frame);
        }
        self.before.extend_from_slice(frame);
        self.voice = if voice { self.voice + frame.len() } else { 0 };
        if self.voice >= Self::OPEN {
            (self.voice, self.left) = (0, Self::AFTER);
            out.append(&mut self.before);
        } else {
            let old = self.before.len().saturating_sub(Self::BEFORE + Self::OPEN) / frame.len() * frame.len();
            self.before.drain(..old);
        }
    }
}

impl Engine {
    pub fn new() -> Self {
        Engine {
            session: None,
            path: PathBuf::new(),
            info: None,
            silero: None,
            earshot: None,
            langid: None,
        }
    }

    pub fn info(&self) -> Option<&Info> {
        self.info.as_ref()
    }

    /// Loads the model of `cfg`, in place of another one.
    pub fn load(&mut self, cfg: &Config) -> Result<(), String> {
        let path = cfg.model_path();
        if self.session.is_some() {
            if self.path == path {
                return Ok(());
            }
            self.session = None;
            self.info = None;
        }
        init_backends();
        let t = Instant::now();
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
            vocabulary: model.supports(Feature::Vocabulary),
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
        let mut session = model.session().map_err(|e| e.to_string())?;
        session.set_cancel_token(cancel_token());
        self.session = Some(session);
        self.path = path;
        self.info = Some(info);
        Ok(())
    }

    /// The detector the settings name, ready for new audio.
    fn vad(&mut self, cfg: &Config) -> Option<&mut Vad> {
        let earshot = cfg.transcription.vad_backend == "earshot";
        let slot = if earshot { &mut self.earshot } else { &mut self.silero };
        if slot.is_none() {
            *slot = if earshot { Some(Vad::Earshot(earshot::Detector::default_boxed())) } else { Vad::silero() };
        }
        let vad = slot.as_mut()?;
        vad.reset();
        Some(vad)
    }

    /// What decides which audio a live stream hears. Give it back with
    /// `put_back`, for the next take.
    pub fn gate(&mut self, cfg: &Config) -> Gate {
        let on = cfg.transcription.vad && self.vad(cfg).is_some();
        let slot = if cfg.transcription.vad_backend == "earshot" { &mut self.earshot } else { &mut self.silero };
        Gate { vad: if on { slot.take() } else { None }, threshold: cfg.transcription.vad_threshold, rest: Vec::new(), smooth: Smooth::default() }
    }

    pub fn put_back(&mut self, gate: Gate) {
        match gate.vad {
            Some(v @ Vad::Silero(..)) => self.silero = Some(v),
            Some(v @ Vad::Earshot(_)) => self.earshot = Some(v),
            None => {}
        }
    }

    /// The speech regions of `pcm` (sample ranges), padded, merged. One loud
    /// frame alone, such as a click, is no speech.
    fn speech_regions(&mut self, cfg: &Config, pcm: &[f32]) -> Option<Vec<(usize, usize)>> {
        let vad = self.vad(cfg)?;
        let (probs, frame) = (vad.probs(pcm)?, vad.frame());
        Some(regions(&probs, frame, cfg.transcription.vad_threshold, pcm.len()))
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
            let mut session = model.langid_session().map_err(|e| IdentifyError::Failed(e.to_string()))?;
            session.set_cancel_token(cancel_token());
            self.langid = Some(session);
        }
        let mut opts = LangIdOptions::default();
        opts.allowed = Some(allowed.to_vec());
        let r = self.langid.as_mut().unwrap().run(speech, &opts).map_err(|e| IdentifyError::Failed(e.to_string()))?;
        Ok((r.candidates.into_iter().map(|c| (c.code, c.p)).collect(), r.allowed_mass))
    }

    /// Transcribes 16 kHz mono PCM. Empty text when nobody spoke.
    pub fn run(&mut self, cfg: &Config, pcm: &[f32]) -> Result<Output, String> {
        let mut take = Take::default();
        self.decode(cfg, &mut take, pcm)?;
        Ok(self.finish(cfg, take))
    }

    /// Adds `pcm`, the next part of a take, to its transcript. The first part
    /// with speech picks the language of the whole take.
    pub fn decode(&mut self, cfg: &Config, take: &mut Take, pcm: &[f32]) -> Result<(), String> {
        let t = Instant::now();
        take.samples += pcm.len();
        // Trim silence; skip the model entirely on no speech.
        let regions = if cfg.transcription.vad { self.speech_regions(cfg, pcm) } else { None };
        if regions.as_ref().is_some_and(Vec::is_empty) {
            return Ok(());
        }
        self.load(cfg)?;
        let info = self.info.clone().unwrap_or_default();
        let max = if chunks(cfg, &info) { MAX_CHUNK_SECS * SAMPLE_RATE } else { usize::MAX };
        // Only a long-form model takes speech of any length in one run.
        let most = if info.long_form { max } else { MAX_CHUNK_SECS * SAMPLE_RATE };
        let pieces: Vec<Vec<f32>> = match &regions {
            Some(r) => group(pcm, r, most),
            None => vec![pcm.to_vec()],
        };
        if take.decision.is_none() {
            take.decision = Some(self.decide(cfg, pcm, &pieces, regions.is_none()));
        }
        let language = take.decision.as_ref().and_then(|d| d.language.clone());
        let plan = self.plan(cfg);
        let session = self.session.as_mut().unwrap();
        let (task, target_language) = translation(cfg.transcription.translate_to_english, info.translate, language.as_deref());
        take.target = target_language.clone();
        let mut opts = RunOptions { task, language, target_language, vocabulary: vocabulary(cfg, &info), ..Default::default() };
        for piece in pieces {
            for p in split_at_pauses(&piece, max) {
                let guessed = take.decision.as_mut().filter(|d| d.guess && info.detects && opts.task == Task::Transcribe);
                let r = match (guessed, &plan) {
                    (Some(d), Plan::Detect { languages, .. }) => {
                        // A guess: hear the language from the model too.
                        let guess = opts.language.take().unwrap_or_default();
                        let r = session.run(p, &opts).map_err(run_error)?;
                        let language = langdetect::settle(&guess, r.language.as_deref(), languages);
                        log!("language detection: {guess} was a guess, and the model hears {}; transcribing as {language}", r.language.as_deref().unwrap_or("none"));
                        let heard = r.language.as_deref() == Some(&language);
                        opts.language = Some(language);
                        (d.language, d.guess) = (opts.language.clone(), false);
                        if heard { r } else { session.run(p, &opts).map_err(run_error)? }
                    }
                    _ => session.run(p, &opts).map_err(run_error)?,
                };
                if take.detected.is_none() {
                    take.detected = r.language.clone();
                }
                if text::echoes_vocabulary(&r.text, &opts.vocabulary) {
                    log!("dropped a transcript that only repeated the custom words");
                } else {
                    text::join(&mut take.text, &r.text);
                }
            }
        }
        take.millis += t.elapsed().as_millis();
        Ok(())
    }

    /// The language to transcribe a take in, from its first speech.
    fn decide(&mut self, cfg: &Config, pcm: &[f32], pieces: &[Vec<f32>], untrimmed: bool) -> Decision {
        let plan = self.plan(cfg);
        if !plan.detects() {
            return plan.decide(None, |_, _| Err(IdentifyError::Missing));
        }
        let window = cfg.transcription.language_detection_window_secs.clamp(2, 30) as usize * SAMPLE_RATE;
        // The detector hears speech only, even when the model gets it all.
        let speech = if untrimmed { self.speech_regions(cfg, pcm).map(|r| group(pcm, &r, window)) } else { None };
        let head: Vec<f32> = speech.as_deref().unwrap_or(pieces).iter().flatten().take(window).copied().collect();
        let speech = detector_path().is_some().then_some(&head[..]);
        plan.decide(speech, |s, a| self.identify(s, a))
    }

    /// The cleaned transcript of a take whose parts were all decoded.
    pub fn finish(&mut self, cfg: &Config, take: Take) -> Output {
        let audio_secs = take.samples as f32 / SAMPLE_RATE as f32;
        let Some(decision) = take.decision else {
            log!("no speech in {audio_secs:.1}s of audio");
            return Output { language_source: "model".into(), ..Default::default() };
        };
        let info = self.info.clone().unwrap_or_default();
        let language = decision.language.clone().or(take.detected);
        let written = take.target.as_deref().or(language.as_deref());
        let text = finish_text(cfg, &take.text, written, &info);
        let translated = take.target.as_ref().map(|t| format!(", translated to {t}")).unwrap_or_default();
        log!("transcribed {audio_secs:.1}s audio in {} ms (language {}{translated})", take.millis, language.as_deref().unwrap_or("?"));
        Output { text, language, language_source: decision.source.as_str().into() }
    }

    /// Runs `f` with a live stream on the loaded model. A stream's language
    /// is fixed before any audio, so a plan that would detect falls back,
    /// as in Handy.
    pub fn with_stream<R>(&mut self, cfg: &Config, f: impl FnOnce(&mut Stream<'_>, Option<&str>, &Info) -> R) -> Result<R, String> {
        self.load(cfg)?;
        let info = self.info.clone().unwrap_or_default();
        let language = match self.plan(cfg) {
            Plan::Fixed { language, .. } => Some(language),
            Plan::Native => None,
            Plan::Detect { languages, fallback: Fallback::FirstLanguage, .. } => languages.first().cloned(),
            Plan::Detect { fallback: Fallback::Native, .. } => None,
        };
        let opts = RunOptions {
            language: language.clone(),
            vocabulary: vocabulary(cfg, &info),
            ..Default::default()
        };
        let session = self.session.as_mut().ok_or("model not loaded")?;
        let mut stream = session.stream(&opts, &StreamOptions::default()).map_err(|e| e.to_string())?;
        let r = f(&mut stream, language.as_deref(), &info);
        drop(stream);
        Ok(r)
    }
}

/// Whether long audio goes to this model in chunks, as models without
/// long-form support lose accuracy on it.
pub fn chunks(cfg: &Config, info: &Info) -> bool {
    !info.long_form && !info.streaming && cfg.transcription.chunk_long_audio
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

/// The custom words to prompt the model with: none when it ignores them.
fn vocabulary(cfg: &Config, info: &Info) -> Vec<String> {
    if info.vocabulary {
        cfg.transcription.custom_words.clone()
    } else {
        Vec::new()
    }
}

/// The text to keep of a model's output, written in `language`.
pub fn finish_text(cfg: &Config, text: &str, language: Option<&str>, info: &Info) -> String {
    let only = match &info.languages[..] {
        [one] => Some(one.as_str()),
        _ => None,
    };
    // Neither the settings nor the model may say. Then the text does, when it
    // is clear.
    let guess = if language.or(only).is_none() { crate::langdetect::written_in(text, &info.languages) } else { None };
    let language = language.or(only).or(guess);
    let script = cfg.transcription.chinese_script.as_str();
    let text = match script {
        "" | "as_transcribed" => text.to_string(),
        script => chinese::convert(text, script, language),
    };
    text::clean(&text, cfg, language, info.vocabulary)
}

/// Speech regions from per-frame speech probabilities: two frames in a row
/// open one, and each reaches 450 ms past its speech on both sides.
fn regions(probs: &[f32], frame: usize, threshold: f32, len: usize) -> Vec<(usize, usize)> {
    let pad = SAMPLE_RATE * 45 / 100;
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < probs.len() {
        let run = probs[i..].iter().take_while(|p| **p >= threshold).count();
        if run >= 2 {
            let (s, e) = ((i * frame).saturating_sub(pad), ((i + run) * frame + pad).min(len));
            match out.last_mut() {
                Some(last) if s <= last.1 => last.1 = e,
                _ => out.push((s, e)),
            }
        }
        i += run.max(1);
    }
    out
}

/// Where to end the first chunk of `pcm`, once it holds enough audio to be
/// sure: the same place a whole recording is cut at. None until then.
pub fn first_cut(pcm: &[f32]) -> Option<usize> {
    let max = MAX_CHUNK_SECS * SAMPLE_RATE;
    (pcm.len() > max).then(|| quietest(pcm, max))
}

/// The middle of the quietest moment in the last 8 of the first `max`
/// samples' worth of seconds.
fn quietest(pcm: &[f32], max: usize) -> usize {
    const WINDOW: usize = SAMPLE_RATE / 10;
    let from = max.saturating_sub(8 * SAMPLE_RATE);
    let energy = |at: &usize| pcm[*at..*at + WINDOW].iter().map(|s| (s * s) as f64).sum::<f64>();
    let best = (from..=max - WINDOW).step_by(WINDOW / 2).min_by(|a, b| energy(a).total_cmp(&energy(b)));
    best.map_or(max, |at| at + WINDOW / 2)
}

/// Cuts `pcm` into parts of at most `max` samples, each at the quietest
/// moment of the part's last 8 seconds, so that no word is split.
fn split_at_pauses(pcm: &[f32], max: usize) -> Vec<&[f32]> {
    let mut out = Vec::new();
    let mut rest = pcm;
    while rest.len() > max {
        let (part, next) = rest.split_at(quietest(rest, max));
        out.push(part);
        rest = next;
    }
    out.push(rest);
    out
}

/// Joins speech regions into pieces of at most `max` samples, cutting only
/// at silences, so chunked models never split a word.
fn group(pcm: &[f32], regions: &[(usize, usize)], max: usize) -> Vec<Vec<f32>> {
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

    #[test]
    fn a_single_loud_frame_is_not_speech() {
        let frame = SAMPLE_RATE / 20;
        let mut probs = vec![0.0; 100];
        probs[10] = 0.9;
        assert_eq!(regions(&probs, frame, 0.3, 100 * frame), []);
        probs[50] = 0.9;
        probs[51] = 0.9;
        assert_eq!(regions(&probs, frame, 0.3, 100 * frame), [(41 * frame, 61 * frame)]);
    }

    #[test]
    fn a_live_stream_hears_speech_and_the_moments_around_it() {
        // Frames of 20 ms, each filled with its own number.
        let frame = SAMPLE_RATE / 50;
        let hear = |voice: &dyn Fn(usize) -> bool| {
            let (mut s, mut out) = (Smooth::default(), Vec::new());
            (0..500).for_each(|i| s.step(&vec![i as f32; frame], voice(i), &mut out));
            out.chunks(frame).map(|c| c[0] as usize).collect::<Vec<_>>()
        };
        assert!(hear(&|_| false).is_empty());
        assert!(hear(&|i| i % 50 < 2).is_empty(), "clicks");
        // Voice from 2 s to 3 s: at least 450 ms before it, and 1650 ms after.
        let heard = hear(&|i| (100..150).contains(&i));
        let (first, last) = (heard[0], *heard.last().unwrap());
        assert!((75..=77).contains(&first) && (232..=233).contains(&last), "{first} {last}");
        assert_eq!(heard, (first..=last).collect::<Vec<_>>(), "with no gap");
    }

    #[test]
    fn long_audio_is_cut_in_the_pause() {
        let secs = |s: f32| (s * SAMPLE_RATE as f32) as usize;
        let mut pcm = vec![0.5; secs(40.0)];
        pcm[secs(24.0)..secs(24.5)].fill(0.0);
        let parts = split_at_pauses(&pcm, secs(28.0));
        assert_eq!(parts.len(), 2);
        assert_eq!(parts.iter().map(|p| p.len()).sum::<usize>(), pcm.len());
        assert!((secs(24.0)..=secs(24.5)).contains(&parts[0].len()));
        assert_eq!(split_at_pauses(&pcm[..secs(20.0)], secs(28.0)).len(), 1);
    }
}
