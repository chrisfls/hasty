//! The speech engine in a process of its own, `hasty engine`, so a crash or a
//! hang in it, such as in a graphics driver, ends neither hasty nor the take:
//! the parent keeps the audio, starts a fresh engine and gives it the take
//! again, on the CPU when the GPU failed.
//!
//! The parent writes one frame per [`Req`] to the child's stdin and reads
//! [`Event`] frames from its stdout. A frame is
//! `[u32 json length][json][u32 audio bytes][f32 samples]`, little-endian.
//! A take is Begin, any number of Feed, then End; every take gets exactly one
//! Done or Failed, after its End or its Cancel.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::config::Config;
use crate::engine::{self, Engine, Info, Output, Take, SAMPLE_RATE};
use crate::ipc::ModelState;
use crate::log;

/// A garbage length must not become a huge allocation. An hour is 230 MB.
const MAX_SECTION: usize = 1 << 30;
/// Samples in one message, at most; longer audio goes in several.
const MAX_FEED: usize = 1 << 24;
/// Loads get long: a slow disk is slow, not hung.
const LOAD_TIMEOUT: Duration = Duration::from_secs(180);
/// How long a cancelled engine has to stop before it is killed.
const CANCEL_GRACE: Duration = Duration::from_secs(2);
/// Lines of the engine's stderr to log after a crash.
const LAST_WORDS: usize = 8;

#[derive(Serialize, Deserialize, Debug)]
enum Req {
    /// Loads the model of the config, when another is loaded, and starts a take.
    Begin { cfg: Box<Config>, live_text: bool },
    /// Comes with the take's next samples.
    Feed,
    End,
    Cancel,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Event {
    Loaded(Info),
    /// The words a streaming model heard so far.
    Text(String),
    /// Samples of the take decoded so far.
    Decoded(usize),
    Done(Output),
    Failed(String),
    /// The take failed because the engine's backend did.
    Lost(String),
}

fn write_frame<T: Serialize>(w: &mut impl Write, msg: &T, pcm: &[f32]) -> io::Result<()> {
    let json = serde_json::to_vec(msg).map_err(io::Error::other)?;
    if json.len() > MAX_SECTION || pcm.len() * 4 > MAX_SECTION {
        return Err(io::Error::other("too much audio for one message"));
    }
    w.write_all(&(json.len() as u32).to_le_bytes())?;
    w.write_all(&json)?;
    w.write_all(&((pcm.len() * 4) as u32).to_le_bytes())?;
    for s in pcm {
        w.write_all(&s.to_le_bytes())?;
    }
    w.flush()
}

fn read_section(r: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_SECTION {
        return Err(io::Error::other("bad frame"));
    }
    let mut v = vec![0u8; len];
    r.read_exact(&mut v)?;
    Ok(v)
}

fn read_frame<T: DeserializeOwned>(r: &mut impl Read) -> io::Result<(T, Vec<f32>)> {
    let msg = serde_json::from_slice(&read_section(r)?).map_err(io::Error::other)?;
    let pcm = read_section(r)?;
    Ok((msg, pcm.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()))
}

// ---- the engine's side -----------------------------------------------------

/// `hasty engine [--cpu]`: serves takes until the parent goes away.
pub fn serve(cpu: bool) -> i32 {
    // Native code prints to stdout in places, which would break the frames.
    let out = match crate::util::take_stdout() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("hasty engine: {e}");
            return 2;
        }
    };
    if cpu {
        engine::use_cpu_only();
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = BufReader::new(io::stdin().lock());
        loop {
            match read_frame::<Req>(&mut input) {
                Ok((req, pcm)) => {
                    if matches!(req, Req::Cancel) {
                        engine::cancel_token().cancel();
                    }
                    if tx.send((req, pcm)).is_err() {
                        break;
                    }
                }
                // The parent unloaded the model, or is gone.
                Err(_) => break,
            }
        }
        // Without destructors: the system frees a model faster than ggml.
        crate::util::exit_now(0);
    });
    let mut out = BufWriter::new(out);
    let mut engine = Engine::new();
    let send = |e: Event, out: &mut BufWriter<std::fs::File>| {
        if write_frame(out, &e, &[]).is_err() {
            crate::util::exit_now(1);
        }
    };
    while let Ok((req, _)) = rx.recv() {
        // A Cancel or End here belongs to a take that is already over.
        let Req::Begin { cfg, live_text } = req else { continue };
        engine::cancel_token().reset();
        crate::util::set_log_level(&cfg.app.log_level);
        let r = serve_take(&mut engine, &cfg, live_text, &rx, &mut |e| send(e, &mut out));
        send(r.map_or_else(|e| if engine::lost() { Event::Lost(e) } else { Event::Failed(e) }, Event::Done), &mut out);
        crate::util::trim_freed_memory();
    }
    0
}

/// What the parent did while the engine waited for audio.
enum Input {
    Audio(Vec<f32>),
    End,
    Cancelled,
}

fn input(rx: &Receiver<(Req, Vec<f32>)>) -> Input {
    match rx.recv() {
        Ok((Req::Feed, pcm)) => Input::Audio(pcm),
        Ok((Req::End, _)) => Input::End,
        _ => Input::Cancelled,
    }
}

const CANCELLED: &str = "cancelled";

fn serve_take(engine: &mut Engine, cfg: &Config, live_text: bool, rx: &Receiver<(Req, Vec<f32>)>, send: &mut dyn FnMut(Event)) -> Result<Output, String> {
    fault("load")?;
    let loaded = engine.load(cfg);
    let info = engine.info().cloned().unwrap_or_default();
    if loaded.is_ok() {
        send(Event::Loaded(info.clone()));
    }
    let mut pcm: Vec<f32> = Vec::new();
    if loaded.is_ok() && info.streaming && !cfg.transcription.translate_to_english {
        // Only speech goes in: models make words up from silence and noise.
        let mut gate = engine.gate(cfg);
        let streamed = engine.with_stream(cfg, |stream, language, info| {
            let (mut ok, mut heard) = (true, false);
            loop {
                let audio = match input(rx) {
                    Input::Audio(a) => a,
                    Input::End => break,
                    Input::Cancelled => return Err(CANCELLED.to_string()),
                };
                let speech = gate.pass(&audio);
                heard |= !speech.is_empty();
                if ok && !speech.is_empty() {
                    match stream.feed(&speech) {
                        Ok(_) if live_text => send(Event::Text(stream.text().display())),
                        Ok(_) => {}
                        Err(e) => {
                            let e = engine::run_error(e);
                            log!("live transcription stopped: {e}");
                            ok = false;
                        }
                    }
                }
                pcm.extend(audio);
                send(Event::Decoded(pcm.len()));
            }
            if !heard {
                return Ok(None);
            }
            if ok {
                let last = gate.last();
                let fed = if last.is_empty() { Ok(()) } else { stream.feed(&last).map(drop) };
                if let Err(e) = fed.and_then(|()| stream.finalize().map(drop)).map_err(engine::run_error) {
                    log!("live transcription failed at the end: {e}");
                    ok = false;
                }
            }
            // Nothing heard live: the whole take gets a second try, as in Handy.
            let text = ok.then(|| engine::finish_text(cfg, &stream.text().display(), language, info));
            Ok(text.filter(|t| !t.is_empty()).map(|text| Output { text, language: language.map(String::from), language_source: "model".into() }))
        });
        engine.put_back(gate);
        match streamed {
            Ok(Ok(Some(out))) => return Ok(out),
            Ok(Err(e)) => return Err(e),
            Ok(Ok(None)) => return engine.run(cfg, &pcm),
            // No audio was read yet, so the take goes on without a stream.
            Err(e) => log!("cannot stream: {e}"),
        }
    }
    // Models that take long audio in chunks get each one as soon as it is
    // certain, so only the last is left when the speaker stops.
    let live = loaded.is_ok() && engine::chunks(cfg, &info);
    let mut take = Take::default();
    let mut done = 0;
    // The rest of the take still comes in after a failure, which is told at
    // its end, when hasty waits for an answer.
    let mut failed = None;
    loop {
        match input(rx) {
            Input::Audio(a) => pcm.extend(a),
            Input::End => break,
            Input::Cancelled => return Err(CANCELLED.into()),
        }
        while let Some(cut) = (live && failed.is_none()).then(|| engine::first_cut(&pcm)).flatten() {
            let rest = pcm.split_off(cut);
            let part = std::mem::replace(&mut pcm, rest);
            if let Err(e) = engine.decode(cfg, &mut take, &part) {
                failed = Some(e);
                break;
            }
            done += part.len();
            send(Event::Decoded(done));
        }
    }
    if let Some(e) = failed {
        return Err(e);
    }
    // A second try, when the first load failed: the take is safe meanwhile.
    loaded.or_else(|_| engine.load(cfg))?;
    fault("run")?;
    engine.decode(cfg, &mut take, &pcm)?;
    Ok(engine.finish(cfg, take))
}

/// Tests set HASTY_ENGINE_FAULT to "<where>:crash", ":hang" or ":lost" to
/// break an engine that may use the GPU.
fn fault(at: &str) -> Result<(), String> {
    if std::env::args().any(|a| a == "--cpu") {
        return Ok(());
    }
    match std::env::var("HASTY_ENGINE_FAULT").ok().as_deref().and_then(|f| f.split_once(':')) {
        Some((w, "crash")) if w == at => std::process::abort(),
        Some((w, "hang")) if w == at => std::thread::sleep(Duration::from_secs(3600)),
        Some((w, "lost")) if w == at => return Err(engine::run_error(transcribe_cpp::Error::Backend("injected".into()))),
        _ => {}
    }
    Ok(())
}

// ---- hasty's side ----------------------------------------------------------

struct Proc {
    child: Child,
    /// A thread writes, so an engine that stops reading never blocks hasty.
    tx: Sender<(Req, Vec<f32>)>,
    rx: Receiver<Event>,
    cpu: bool,
    words: Arc<Mutex<VecDeque<String>>>,
}

impl Proc {
    fn start(cpu: bool) -> Result<Proc, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = crate::util::quiet_command(exe);
        cmd.arg("engine");
        if cpu {
            cmd.arg("--cpu");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start the speech engine: {e}"))?;
        let mut sin = BufWriter::new(child.stdin.take().unwrap());
        let mut sout = BufReader::new(child.stdout.take().unwrap());
        let (tx, reqs) = mpsc::channel::<(Req, Vec<f32>)>();
        std::thread::spawn(move || {
            for (req, pcm) in reqs {
                if write_frame(&mut sin, &req, &pcm).is_err() {
                    return;
                }
            }
        });
        let (events, rx) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok((e, _)) = read_frame::<Event>(&mut sout) {
                if events.send(e).is_err() {
                    return;
                }
            }
        });
        // The engine's last words, for the log when it crashes.
        let words = Arc::new(Mutex::new(VecDeque::new()));
        let (said, serr) = (words.clone(), child.stderr.take().unwrap());
        std::thread::spawn(move || {
            for line in BufReader::new(serr).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).trim().chars().take(300).collect::<String>();
                if crate::util::tracing() && !line.is_empty() {
                    log!("trace: {line}");
                }
                let mut w = said.lock().unwrap();
                if w.len() == LAST_WORDS {
                    w.pop_front();
                }
                w.push_back(line);
            }
        });
        Ok(Proc { child, tx, rx, cpu, words })
    }

    fn send(&self, req: Req, pcm: Vec<f32>) {
        let _ = self.tx.send((req, pcm));
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Why a take has no transcript.
#[derive(Debug, PartialEq)]
pub enum Error {
    Cancelled,
    Load(String),
    Run(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Cancelled => f.write_str(CANCELLED),
            Error::Load(e) | Error::Run(e) => f.write_str(e),
        }
    }
}

/// How an engine was lost.
struct Lost {
    why: String,
    /// It answered with an error, rather than crash or hang.
    error: bool,
}

/// The GPU crashed, hung or kept failing, so every engine stays on the CPU
/// until the model unloads or the engine settings change.
static GPU_FAILED: AtomicBool = AtomicBool::new(false);

pub fn trust_gpu() {
    GPU_FAILED.store(false, Ordering::Relaxed);
}

/// The fresh engines one take may have.
#[derive(Default)]
struct Tries {
    /// The GPU had its second chance.
    gpu: bool,
    /// The CPU had its go, or its second one.
    cpu: bool,
    off_gpu: bool,
}

impl Tries {
    /// Whether to go on after a loss. An error on the GPU is often one driver
    /// reset, which a fresh process does not see, so the GPU gets another
    /// chance; a crash or a hang goes to the CPU at once.
    fn again(&mut self, on_gpu: bool, error: bool) -> bool {
        self.off_gpu = false;
        if on_gpu && error && !self.gpu {
            self.gpu = true;
            return true;
        }
        self.off_gpu = on_gpu;
        !std::mem::replace(&mut self.cpu, true)
    }
}

/// The models with an engine, and whether each is in memory yet, for the
/// settings panel and the tray.
static ENGINES: Mutex<Vec<(PathBuf, bool)>> = Mutex::new(Vec::new());
/// The model dictations use.
static SELECTED: Mutex<PathBuf> = Mutex::new(PathBuf::new());

pub fn select(model: PathBuf) {
    *SELECTED.lock().unwrap() = model;
}

pub fn selected_state() -> ModelState {
    let model = SELECTED.lock().unwrap().clone();
    match ENGINES.lock().unwrap().iter().find(|e| e.0 == model) {
        None => ModelState::Unloaded,
        Some((_, false)) => ModelState::Loading,
        Some((_, true)) => ModelState::Loaded,
    }
}

/// Whether there is a model to unload.
pub fn any_loaded() -> bool {
    ENGINES.lock().unwrap().iter().any(|e| e.1)
}

/// How long the engine may stay silent over `samples` of audio before it
/// counts as hung. A hang on the GPU is recovered from, so it should be
/// caught soon; a slow CPU must not be mistaken for a hung one.
fn deadline(gpu: bool, samples: usize) -> Duration {
    let secs = samples as f64 / SAMPLE_RATE as f64;
    let (floor, factor) = if gpu { (60.0, 10.0) } else { (300.0, 20.0) };
    Duration::from_secs_f64(f64::max(floor, secs * factor))
}

/// One model in its engine process, which starts with a take and lives until
/// `unload`.
pub struct Remote {
    model: PathBuf,
    proc: Option<Proc>,
    info: Option<Info>,
    pub last_used: Instant,
}

impl Remote {
    pub fn new(model: PathBuf) -> Self {
        Remote { model, proc: None, info: None, last_used: Instant::now() }
    }

    pub fn model(&self) -> &std::path::Path {
        &self.model
    }

    pub fn is_loaded(&self) -> bool {
        self.info.is_some()
    }

    /// Tells the settings panel where the model is.
    fn publish(&self) {
        let before = any_loaded();
        {
            let mut all = ENGINES.lock().unwrap();
            all.retain(|e| e.0 != self.model);
            if self.proc.is_some() {
                all.push((self.model.clone(), self.info.is_some()));
            }
        }
        if any_loaded() != before {
            crate::tray::post(crate::tray::Main::Tray);
        }
    }

    /// Ends the engine; the system takes its memory back.
    pub fn unload(&mut self) {
        if self.proc.take().is_some() {
            log!("model unloaded");
        }
        self.info = None;
        self.publish();
    }

    /// Starts a take, and the engine if need be. It loads while you speak.
    pub fn begin(&mut self, cfg: &Config, live_text: bool) -> Result<(), String> {
        self.last_used = Instant::now();
        let cpu = GPU_FAILED.load(Ordering::Relaxed) || cfg.engine.accelerator == "cpu";
        if self.proc.as_ref().is_some_and(|p| p.cpu != cpu) {
            self.unload();
        }
        if self.proc.is_none() {
            self.info = None;
            self.proc = Some(Proc::start(cpu)?);
            self.publish();
        }
        let mut cfg = Box::new(cfg.clone());
        // The engine has no use for the providers' keys.
        cfg.post_process.providers.clear();
        if cpu {
            cfg.engine.accelerator = "cpu".into();
        }
        self.proc.as_ref().unwrap().send(Req::Begin { cfg, live_text }, Vec::new());
        Ok(())
    }

    pub fn feed(&mut self, pcm: Vec<f32>) {
        let Some(p) = &self.proc else { return };
        if pcm.len() <= MAX_FEED {
            return p.send(Req::Feed, pcm);
        }
        pcm.chunks(MAX_FEED).for_each(|part| p.send(Req::Feed, part.to_vec()));
    }

    /// What the engine reported since the last call, without waiting.
    pub fn poll(&mut self) -> Vec<Event> {
        let v: Vec<Event> = self.proc.as_ref().map(|p| p.rx.try_iter().collect()).unwrap_or_default();
        v.iter().for_each(|e| self.note(e));
        v
    }

    fn note(&mut self, e: &Event) {
        if let Event::Loaded(i) = e {
            self.info = Some(i.clone());
            self.publish();
        }
    }

    /// Ends the take, whose whole audio is `pcm`, and waits for its
    /// transcript. An engine that is lost is replaced, on the CPU when the GPU
    /// is to blame.
    pub fn finish(&mut self, cfg: &Config, pcm: &[f32], cancelled: &dyn Fn() -> bool, on: &mut dyn FnMut(&Event)) -> Result<Output, Error> {
        if let Some(p) = &self.proc {
            p.send(Req::End, Vec::new());
        }
        let mut tries = Tries::default();
        loop {
            let lost = match self.wait(pcm.len(), cancelled, on) {
                Ok(r) => return r,
                Err(lost) => lost,
            };
            let on_gpu = self.proc.as_ref().is_some_and(|p| !p.cpu) && self.info.as_ref().is_none_or(|i| i.on_gpu());
            let loading = self.info.is_none();
            log!("speech engine error: {}", lost.why);
            if let Some(p) = &self.proc {
                p.words.lock().unwrap().iter().filter(|l| !l.is_empty()).for_each(|l| log!("  {l}"));
            }
            self.proc = None;
            self.info = None;
            self.publish();
            if !tries.again(on_gpu, lost.error) {
                return Err(if loading { Error::Load(lost.why) } else { Error::Run(lost.why) });
            }
            if tries.off_gpu {
                log!("the GPU is out of use until the model unloads or the engine settings change");
                GPU_FAILED.store(true, Ordering::Relaxed);
            }
            self.begin(cfg, false).map_err(Error::Load)?;
            self.feed(pcm.to_vec());
            self.proc.as_ref().unwrap().send(Req::End, Vec::new());
        }
    }

    /// Err when the engine died or hung.
    fn wait(&mut self, samples: usize, cancelled: &dyn Fn() -> bool, on: &mut dyn FnMut(&Event)) -> Result<Result<Output, Error>, Lost> {
        let gone = |why: String| Lost { why, error: false };
        let mut since = Instant::now();
        let mut stopping: Option<Instant> = None;
        loop {
            let Some(p) = &self.proc else { return Err(gone("the speech engine did not start".into())) };
            match p.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(e) => {
                    self.note(&e);
                    self.last_used = Instant::now();
                    since = Instant::now();
                    match e {
                        Event::Done(_) | Event::Failed(_) | Event::Lost(_) if stopping.is_some() => return Ok(Err(Error::Cancelled)),
                        Event::Done(o) => return Ok(Ok(o)),
                        Event::Lost(why) => return Err(Lost { why, error: true }),
                        Event::Failed(e) if self.info.is_none() => return Ok(Err(Error::Load(e))),
                        Event::Failed(e) => return Ok(Err(Error::Run(e))),
                        e => on(&e),
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    if stopping.is_some() {
                        self.unload();
                        return Ok(Err(Error::Cancelled));
                    }
                    let status = self.proc.as_mut().and_then(|p| p.child.wait().ok());
                    return Err(gone(format!("it crashed ({})", status.map(|s| s.to_string()).unwrap_or_default())));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let Some(t) = stopping {
                if t.elapsed() > CANCEL_GRACE {
                    self.unload();
                    return Ok(Err(Error::Cancelled));
                }
            } else if cancelled() {
                self.proc.as_ref().unwrap().send(Req::Cancel, Vec::new());
                stopping = Some(Instant::now());
            }
            let limit = match &self.info {
                Some(i) => deadline(i.on_gpu(), samples),
                None => LOAD_TIMEOUT,
            };
            if since.elapsed() > limit {
                return Err(gone(format!("it did not answer for {} s", limit.as_secs())));
            }
        }
    }

    /// Drops the take under way.
    pub fn cancel(&mut self) {
        if self.proc.is_some() {
            let _ = self.wait(0, &|| true, &mut |_| {});
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.proc = None;
        self.publish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_hears_of_the_selected_model() {
        select("a".into());
        assert_eq!(selected_state(), ModelState::Unloaded);
        ENGINES.lock().unwrap().extend([("b".into(), true), ("a".into(), false)]);
        assert_eq!(selected_state(), ModelState::Loading);
        select("b".into());
        assert_eq!(selected_state(), ModelState::Loaded);
        drop(Remote::new("b".into()));
        assert_eq!(selected_state(), ModelState::Unloaded);
        ENGINES.lock().unwrap().clear();
    }

    #[test]
    fn frames_round_trip() {
        let mut buf = Vec::new();
        write_frame(&mut buf, &Req::Feed, &[0.0, -1.0, 0.5]).unwrap();
        write_frame(&mut buf, &Event::Text("olá".into()), &[]).unwrap();
        let mut r = &buf[..];
        let (req, pcm) = read_frame::<Req>(&mut r).unwrap();
        assert!(matches!(req, Req::Feed));
        assert_eq!(pcm, [0.0, -1.0, 0.5]);
        assert!(matches!(read_frame::<Event>(&mut r).unwrap().0, Event::Text(t) if t == "olá"));
        assert!(read_frame::<Event>(&mut r).is_err(), "nothing left");
        assert!(read_frame::<Req>(&mut &buf[..buf.len() / 3]).is_err(), "cut short");
    }

    #[test]
    fn the_gpu_gets_a_second_chance_after_an_error() {
        let mut t = Tries::default();
        assert!(t.again(true, true) && !t.off_gpu);
        assert!(t.again(true, true) && t.off_gpu, "then the CPU");
        assert!(!t.again(false, true), "which gets one try");
        let mut t = Tries::default();
        assert!(t.again(true, false) && t.off_gpu, "a crash goes to the CPU at once");
        assert!(!t.again(false, false));
        let mut t = Tries::default();
        assert!(t.again(false, true) && !t.off_gpu, "a computer without a GPU tries twice");
        assert!(!t.again(false, true));
    }

    #[test]
    fn deadlines_grow_with_the_audio() {
        assert_eq!(deadline(true, SAMPLE_RATE), Duration::from_secs(60));
        assert_eq!(deadline(true, 60 * SAMPLE_RATE), Duration::from_secs(600));
        assert_eq!(deadline(false, 60 * SAMPLE_RATE), Duration::from_secs(1200));
    }
}
