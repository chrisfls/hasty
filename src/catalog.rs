//! Handy's model catalog and model downloads.
//!
//! Handy compiles in `catalog.json` from the `@handy-computer/models` npm
//! package (MIT) and never fetches it at runtime. hasty embeds the same file
//! and, on `hasty models update` (or the panel's button), fetches the
//! package's newest catalog into `<config dir>/catalog.json`. A fetched
//! catalog is used only when its schema and transcribe.cpp version match
//! this build; otherwise, or when there is none, the embedded one is used.
//!
//! The recommendation method (grades, speed meter, Recommended / Faster /
//! More accurate picks) is a port of the package's recommendations.js.
//!
//! Downloads run `curl` in a thread, verify the sha256, then rename the file
//! into the models folder.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, RwLock};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::{hf_hub, models_dir, Config};
use crate::langdetect::canonical;

const EMBEDDED: &str = include_str!("../assets/catalog.json");
const SCHEMA: u32 = 2;
/// The transcribe.cpp release hasty links; a catalog for another one may
/// list models this build cannot load.
pub const ENGINE: &str = "0.6.0";
/// Where the package's newest catalog is published, tried in order.
const UPDATE_URLS: [&str; 3] = [
    "https://unpkg.com/@handy-computer/models@latest/catalog.json",
    "https://cdn.jsdelivr.net/npm/@handy-computer/models@latest/catalog.json",
    "https://raw.githubusercontent.com/cjpais/Handy/main/src-tauri/src/catalog/catalog.json",
];

/// Handy's own ordering; the first five are its onboarding picks.
const RANKING: [&str; 10] = [
    "parakeet-unified-en-0.6b",
    "nemotron-3.5-asr-streaming-0.6b",
    "canary-180m-flash",
    "cohere-transcribe-03-2026",
    "whisper-medium",
    "Voxtral-Mini-4B-Realtime-2602",
    "parakeet-tdt-0.6b-v3",
    "parakeet-tdt-0.6b-v2",
    "Qwen3-ASR-0.6B",
    "Fun-ASR-MLT-Nano-2512",
];
const RECOMMENDED: usize = 5;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Root {
    schema: u32,
    transcribe_cpp: String,
    methodology: Method,
    language_detector: String,
    models: Vec<Raw>,
    #[serde(default)]
    results: HashMap<String, Res>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct Method {
    pub dictation_seconds: f64,
    pub speed_trade_error_share: f64,
    pub error_offset_percent: f64,
    pub instant_wait_seconds: f64,
    pub worst_language_weight: f64,
    pub streaming_error_discount: f64,
    pub overall_max_wait_seconds: f64,
    pub max_language_error_percent: f64,
    pub experimental_max_error_percent: f64,
    pub fast_cpu_max_wait_seconds: f64,
    pub accurate_max_wait_seconds: f64,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct Res {
    accuracy: HashMap<String, Cell>,
    performance: Perf,
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(default, rename_all = "camelCase")]
struct Cell {
    error: f64,
    ci_lower: Option<f64>,
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(default)]
struct Perf {
    accelerated: Option<f64>,
    cpu: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Raw {
    id: String,
    name: String,
    description: String,
    repository: String,
    revision: String,
    family: String,
    parameters: Option<String>,
    languages: Vec<String>,
    capabilities: Caps,
    quant: String,
    role: String,
    curated: bool,
    min_engine: Option<String>,
    files: HashMap<String, FileInfo>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Caps {
    pub streaming: bool,
    pub translate: bool,
    pub language_detection: bool,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct FileInfo {
    filename: String,
    size: u64,
    sha256: String,
}

#[derive(Clone)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub repo: String,
    pub revision: String,
    pub family: String,
    pub parameters: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
    pub languages: Vec<String>,
    pub caps: Caps,
    /// One of Handy's five onboarding picks.
    pub recommended: bool,
    /// Shown by default; the only models the picks come from.
    pub curated: bool,
}

static ROOT: RwLock<Option<Arc<Root>>> = RwLock::new(None);

fn cache_path() -> PathBuf {
    Config::dir().join("catalog.json")
}

fn parse(json: &str) -> Result<Root, String> {
    let r: Root = serde_json::from_str(json).map_err(|e| format!("catalog parse error: {e}"))?;
    if r.schema != SCHEMA {
        return Err(format!("catalog schema {} (hasty reads {SCHEMA})", r.schema));
    }
    if r.transcribe_cpp != ENGINE {
        return Err(format!("catalog is for transcribe.cpp {} (hasty has {ENGINE})", r.transcribe_cpp));
    }
    if !r.models.iter().any(|m| m.id == r.language_detector) {
        return Err("catalog has no language detector".into());
    }
    Ok(r)
}

/// The catalog fetched last. One from before this build is older than the
/// embedded one, so it no longer counts.
fn fetched() -> Option<Root> {
    let at = std::fs::metadata(cache_path()).and_then(|m| m.modified()).ok()?;
    let built = std::env::current_exe().and_then(std::fs::metadata).and_then(|m| m.modified()).ok();
    if built.is_some_and(|b| at < b) {
        return None;
    }
    std::fs::read_to_string(cache_path()).ok().and_then(|s| parse(&s).ok())
}

fn root() -> Arc<Root> {
    if let Some(r) = ROOT.read().unwrap().as_ref() {
        return r.clone();
    }
    let r = Arc::new(fetched().unwrap_or_else(|| parse(EMBEDDED).expect("embedded catalog")));
    *ROOT.write().unwrap() = Some(r.clone());
    r
}

/// "embedded" or "updated", and the number of models.
pub fn source() -> (&'static str, usize) {
    (if fetched().is_some() { "updated" } else { "embedded" }, root().models.len())
}

/// Fetches the package's newest catalog. Ok(true) when it differs from the
/// one in use.
pub fn update() -> Result<bool, String> {
    let mut last = String::new();
    for url in UPDATE_URLS {
        let out = crate::proxy::curl()
            .args(["-L", "-f", "-sS", "--max-time", "30", url])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run curl: {e}"))?;
        if !out.status.success() {
            last = format!("{url}: {}", String::from_utf8_lossy(&out.stderr).trim());
            continue;
        }
        let body = String::from_utf8_lossy(&out.stdout).to_string();
        match parse(&body) {
            Ok(r) => {
                let old = fetched().and_then(|_| std::fs::read_to_string(cache_path()).ok()).unwrap_or_else(|| EMBEDDED.to_string());
                let changed = serde_json::from_str::<serde_json::Value>(&old).ok() != serde_json::from_str::<serde_json::Value>(&body).ok();
                let _ = std::fs::create_dir_all(Config::dir());
                std::fs::write(cache_path(), &body).map_err(|e| e.to_string())?;
                *ROOT.write().unwrap() = Some(Arc::new(r));
                return Ok(changed);
            }
            Err(e) => last = format!("{url}: {e}"),
        }
    }
    Err(last)
}

/// Drops a fetched catalog, going back to the embedded one.
pub fn reset() {
    let _ = std::fs::remove_file(cache_path());
    *ROOT.write().unwrap() = None;
}

fn engine_ok(min: &Option<String>) -> bool {
    let v = |s: &str| -> Vec<u32> { s.trim_start_matches('v').split(['.', '+', '-']).take(3).map(|p| p.parse().unwrap_or(0)).collect() };
    min.as_deref().is_none_or(|m| v(m) <= v(ENGINE))
}

fn entry(m: &Raw) -> Option<Entry> {
    let f = m.files.get(&m.quant)?.clone();
    if f.filename.is_empty() || f.filename.contains('/') || !engine_ok(&m.min_engine) {
        return None;
    }
    let rank = RANKING.iter().position(|r| *r == m.id);
    Some(Entry {
        recommended: rank.is_some_and(|r| r < RECOMMENDED),
        curated: m.curated,
        id: m.id.clone(),
        name: m.name.clone(),
        description: m.description.clone(),
        repo: m.repository.clone(),
        revision: m.revision.clone(),
        family: m.family.clone(),
        parameters: m.parameters.clone().unwrap_or_default(),
        file: f.filename,
        size: f.size,
        sha256: f.sha256.to_lowercase(),
        languages: m.languages.clone(),
        caps: m.capabilities.clone(),
    })
}

/// Speech models offered for download, Handy's ranking first, then by name.
pub fn entries() -> Vec<Entry> {
    let r = root();
    let mut out: Vec<Entry> = r.models.iter().filter(|m| m.role == "asr").filter_map(entry).collect();
    let rank = |e: &Entry| RANKING.iter().position(|r| *r == e.id).unwrap_or(RANKING.len());
    out.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// Speech models on disk that are not among `known`.
pub fn own_models(known: &[Entry]) -> Vec<String> {
    let mut all = crate::config::available_models();
    all.retain(|m| !known.iter().any(|e| e.is_selected(m) || Path::new(m).file_name().is_some_and(|f| f.to_string_lossy() == e.file)));
    all
}

/// The catalog entry of the configured model, if it is a catalog model.
pub fn selected(model: &str) -> Option<Entry> {
    entries().into_iter().find(|e| e.is_selected(model))
}

/// Another installed model, when the selected one's file is gone, as Handy
/// picks one. One on a drive that is away stays selected.
pub fn instead_of_missing(cfg: &Config) -> Option<String> {
    let gone = cfg.model_path();
    if gone.exists() || (Path::new(&cfg.engine.model).is_absolute() && !gone.parent().is_some_and(Path::exists)) {
        return None;
    }
    let known = entries().iter().find(|e| e.installed()).map(Entry::config_value);
    known.or_else(|| crate::config::available_models().into_iter().next())
}

/// The shared spoken-language detector (VoxLingua107).
pub fn detector() -> Option<Entry> {
    let r = root();
    r.models.iter().find(|m| m.id == r.language_detector && m.role == "langid").and_then(entry)
}

/// The detector's own labels (`iw`, `jw`, `tl`, `no` included).
pub fn detector_labels() -> Vec<String> {
    let r = root();
    r.models.iter().find(|m| m.id == r.language_detector).map(|m| m.languages.clone()).unwrap_or_default()
}

pub fn method() -> Method {
    root().methodology
}

impl Entry {
    /// Our own copy in the models folder.
    pub fn own_path(&self) -> PathBuf {
        models_dir().join(&self.file)
    }

    /// A copy Handy downloaded into the Hugging Face cache.
    fn hf_path(&self) -> Option<PathBuf> {
        let (owner, repo) = self.repo.split_once('/')?;
        let snaps = hf_hub().join(format!("models--{owner}--{repo}")).join("snapshots");
        std::fs::read_dir(snaps).ok()?.flatten().map(|s| s.path().join(&self.file)).find(|p| p.exists())
    }

    /// Where the file is, ours first.
    pub fn path(&self) -> Option<PathBuf> {
        let own = self.own_path();
        if own.exists() {
            Some(own)
        } else {
            self.hf_path()
        }
    }

    pub fn installed(&self) -> bool {
        self.path().is_some()
    }

    /// True when only Handy's cache holds it, so hasty must not delete it.
    pub fn in_hf_cache_only(&self) -> bool {
        !self.own_path().exists() && self.hf_path().is_some()
    }

    /// The `engine.model` value that selects this model.
    pub fn config_value(&self) -> String {
        if self.own_path().exists() {
            self.file.clone()
        } else {
            format!("{}/{}", self.repo, self.file)
        }
    }

    /// Whether `engine.model` points at this model.
    pub fn is_selected(&self, model: &str) -> bool {
        let m = model.replace('\\', "/");
        m == self.file || m.ends_with(&format!("/{}", self.file))
    }

    /// The model's own code for `language` (exact first, then identity).
    pub fn speaks(&self, language: &str) -> Option<&String> {
        let l = language.trim().to_lowercase();
        self.languages.iter().find(|c| c.to_lowercase() == l).or_else(|| self.languages.iter().find(|c| canonical(&c.to_lowercase()) == canonical(&l)))
    }

    /// The benchmark grade for `language`; None when unmeasured.
    pub fn grade(&self, language: &str) -> Option<String> {
        let r = root();
        let cell = r.results.get(&self.id)?.accuracy.get(canonical(&language.to_lowercase()))?;
        Some(grade(cell.error))
    }

    /// Seconds to transcribe the benchmark's 30 s dictation.
    pub fn wait_secs(&self, cpu: bool) -> Option<f64> {
        let r = root();
        let p = r.results.get(&self.id)?.performance;
        let xrt = if cpu { p.cpu } else { p.accelerated }?;
        Some(r.methodology.dictation_seconds / xrt)
    }

    /// Whether `engine.model` can do auto without the detector.
    pub fn needs_detector(&self) -> bool {
        !self.caps.language_detection && self.languages.iter().map(|l| canonical(&l.to_lowercase()).to_string()).collect::<HashSet<_>>().len() > 1
    }
}

/// A–F with + and - steps, from the error percent (recommendations.js).
pub fn grade(error: f64) -> String {
    if error >= 30.0 {
        return "F".into();
    }
    if error >= 20.0 {
        return "D".into();
    }
    let step = 2f64.cbrt();
    let (letter, ceil) = [("A", 5.0), ("B", 10.0), ("C", 20.0)].into_iter().find(|(_, c)| error < *c).unwrap();
    let modifier = if error < ceil / (step * step) {
        "+"
    } else if error < ceil / step {
        ""
    } else {
        "-"
    };
    format!("{letter}{modifier}")
}

pub const SPEED_STEPS: usize = 4;

/// Handy's speed bands, in seconds for 30 s of speech.
pub const SPEED_CUTOFFS: [f64; 4] = [2.0, 3.5, 7.5, 20.0];

/// 0..=4 bars, as Handy shows: how many cutoffs the wait is under.
pub fn speed_level(secs: f64) -> usize {
    SPEED_CUTOFFS.iter().filter(|c| secs < **c).count()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub id: String,
    /// "best", "fast", "accurate".
    pub roles: Vec<&'static str>,
    /// "eligible", "experimental", "unsupported", "unbenchmarked".
    pub status: &'static str,
}

struct Scored {
    id: String,
    error: f64,
    worst: f64,
    worst_ci_lower: Option<f64>,
    wait: f64,
    cpu_wait: Option<f64>,
    manual: bool,
    score: f64,
}

fn identities(languages: &[String]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for l in languages {
        let c = canonical(&l.trim().to_lowercase()).to_string();
        if !v.contains(&c) {
            v.push(c);
        }
    }
    v
}

/// Supported preferences the detector cannot tell apart.
fn undetectable(e: &Entry, preferred: &[String], labels: &[String]) -> usize {
    if !e.needs_detector() {
        return 0;
    }
    let mut seen = HashSet::new();
    preferred
        .iter()
        .filter_map(|p| e.speaks(p))
        .filter(|c| seen.insert(canonical(&c.to_lowercase()).to_string()))
        .filter(|c| crate::langdetect::detector_label(labels, c).is_none())
        .count()
}

fn score_models(models: &[Entry], languages: &[String]) -> Vec<Scored> {
    let r = root();
    let m = r.methodology;
    let wanted = identities(languages);
    let labels = detector_labels();
    let mut out = Vec::new();
    if wanted.is_empty() {
        return out;
    }
    for e in models {
        if !wanted.iter().all(|l| e.speaks(l).is_some()) {
            continue;
        }
        let Some(data) = r.results.get(&e.id) else { continue };
        let Some(xrt) = data.performance.accelerated else { continue };
        let cells: Option<Vec<Cell>> = wanted.iter().map(|l| data.accuracy.get(l).copied()).collect();
        let Some(cells) = cells else { continue };
        let errors: Vec<f64> = cells.iter().map(|c| c.error).collect();
        let error = (errors.iter().map(|v| v.ln()).sum::<f64>() / errors.len() as f64).exp();
        let wait = m.dictation_seconds / xrt;
        let worst = errors.iter().cloned().fold(f64::MIN, f64::max);
        let wi = errors.iter().position(|v| *v == worst).unwrap_or(0);
        let blended = (1.0 - m.worst_language_weight) * error + m.worst_language_weight * worst;
        let acc = if e.caps.streaming { blended * (1.0 - m.streaming_error_discount) } else { blended };
        let beta = (1.0 / (1.0 - m.speed_trade_error_share)).ln() / 3f64.ln();
        out.push(Scored {
            id: e.id.clone(),
            error,
            worst,
            worst_ci_lower: cells[wi].ci_lower,
            wait,
            cpu_wait: data.performance.cpu.map(|c| m.dictation_seconds / c),
            manual: wanted.len() > 1 && undetectable(e, languages, &labels) > 0,
            score: (acc + m.error_offset_percent).ln() + beta * wait.max(m.instant_wait_seconds).ln(),
        });
    }
    out
}

fn lowest<'a>(items: impl IntoIterator<Item = &'a Scored>, key: impl Fn(&Scored) -> f64) -> Option<&'a Scored> {
    items.into_iter().fold(None, |best: Option<&Scored>, s| match best {
        Some(b) if key(b) <= key(s) => Some(b),
        _ => Some(s),
    })
}

/// Recommended, Faster and More accurate for these languages, from the
/// curated models.
pub fn recommend(languages: &[String]) -> Vec<Pick> {
    if languages.is_empty() {
        return Vec::new();
    }
    let curated: Vec<Entry> = entries().into_iter().filter(|e| e.curated).collect();
    let scored = score_models(&curated, languages);
    let m = method();
    if scored.is_empty() {
        let wanted = identities(languages);
        let labels = detector_labels();
        let speaking: Vec<&Entry> = curated.iter().filter(|e| wanted.iter().all(|l| e.speaks(l).is_some())).collect();
        let detecting: Vec<&Entry> = speaking.iter().copied().filter(|e| wanted.len() == 1 || undetectable(e, languages, &labels) == 0).collect();
        let mut pool = if detecting.is_empty() { speaking } else { detecting };
        pool.sort_by(|a, b| a.name.cmp(&b.name));
        return pool
            .first()
            .map(|e| vec![Pick { id: e.id.clone(), roles: vec!["best", "fast", "accurate"], status: "unbenchmarked" }])
            .unwrap_or_default();
    }
    let within: Vec<&Scored> = scored.iter().filter(|s| s.worst < m.max_language_error_percent).collect();
    let detecting: Vec<&Scored> = within.iter().copied().filter(|s| !s.manual).collect();
    let usable = !within.is_empty();
    let pool: Vec<&Scored> = if !detecting.is_empty() {
        detecting
    } else if usable {
        within
    } else {
        scored.iter().collect()
    };
    let overall = if usable {
        lowest(pool.iter().copied().filter(|s| s.wait <= m.overall_max_wait_seconds), |s| s.score)
            .or_else(|| lowest(pool.iter().copied().filter(|s| s.wait <= m.accurate_max_wait_seconds), |s| s.score))
            .or_else(|| lowest(pool.iter().copied(), |s| s.wait + s.error / 1000.0))
    } else {
        lowest(pool.iter().copied(), |s| s.worst + s.error / 1000.0)
    }
    .unwrap();
    let fast = if usable {
        let on_cpu: Vec<&Scored> = pool.iter().copied().filter(|s| s.cpu_wait.is_some()).collect();
        lowest(on_cpu.iter().copied().filter(|s| s.cpu_wait.unwrap() <= m.fast_cpu_max_wait_seconds), |s| s.error)
            .or_else(|| lowest(on_cpu.iter().copied(), |s| s.cpu_wait.unwrap() + s.error / 1000.0))
            .unwrap_or(overall)
    } else {
        overall
    };
    let accurate = if usable {
        lowest(pool.iter().copied().filter(|s| s.wait <= m.accurate_max_wait_seconds), |s| s.error)
            .or_else(|| lowest(pool.iter().copied(), |s| s.error))
            .unwrap_or(overall)
    } else {
        overall
    };
    let mut out: Vec<Pick> = Vec::new();
    for (s, role) in [(overall, "best"), (fast, "fast"), (accurate, "accurate")] {
        if let Some(p) = out.iter_mut().find(|p| p.id == s.id) {
            p.roles.push(role);
            continue;
        }
        let status = if usable {
            "eligible"
        } else if s.worst < m.experimental_max_error_percent || s.worst_ci_lower.is_some_and(|c| c <= m.experimental_max_error_percent) {
            "experimental"
        } else {
            "unsupported"
        };
        out.push(Pick { id: s.id.clone(), roles: vec![role], status });
    }
    out
}

/// Languages worth offering in the spoken-languages picker: some curated
/// model handles them (eligible or experimental). English first.
pub fn recommendable_languages() -> Vec<String> {
    let mut set: Vec<String> = Vec::new();
    for e in entries().into_iter().filter(|e| e.curated) {
        for l in &e.languages {
            let c = canonical(&l.to_lowercase()).to_string();
            if !set.contains(&c) {
                set.push(c);
            }
        }
    }
    let mut v: Vec<String> = set
        .into_iter()
        .filter(|l| recommend(std::slice::from_ref(l)).first().is_some_and(|p| p.status == "eligible" || p.status == "experimental"))
        .collect();
    v.sort_by(|a, b| (a != "en").cmp(&(b != "en")).then_with(|| language_name(a).cmp(&language_name(b))));
    v
}

/// Handy's onboarding guess from the system's languages: up to three that a
/// recommended model handles, plus English.
pub fn suggested_languages(tags: &[String]) -> Vec<String> {
    let offered = recommendable_languages();
    let mut v: Vec<String> = Vec::new();
    for t in tags {
        if v.len() == 3 {
            break;
        }
        let c = crate::langdetect::canonical(&t.to_lowercase()).to_string();
        if offered.contains(&c) && !v.contains(&c) {
            v.push(c);
        }
    }
    if !v.iter().any(|l| l == "en") {
        v.push("en".into());
    }
    v
}

/// The language choices for a model, as Handy's tray and panel show them.
pub struct LanguageMenu {
    /// "auto" or the canonical code in use.
    pub active: String,
    /// Whether auto-detect works for this model and these settings.
    pub auto_ok: bool,
    pub status: crate::langdetect::Status,
    /// Your spoken languages the model handles, plus the active one.
    pub main: Vec<String>,
    /// The model's other languages, sorted by name: (code, name).
    pub others: Vec<(String, String)>,
}

pub fn language_menu(tr: &crate::config::Transcription, e: &Entry) -> LanguageMenu {
    use crate::langdetect::{self, ModelLanguages, Status};
    let intent = if tr.language.is_empty() { "auto" } else { tr.language.as_str() };
    let m = ModelLanguages { languages: &e.languages, detects: e.caps.language_detection, streaming: e.caps.streaming };
    let ready = crate::engine::detector_path().is_some();
    let status = langdetect::status(intent, &tr.spoken_languages, &m, tr.language_detection == "always", &detector_labels(), ready);
    let id = |c: &str| canonical(c).to_string();
    let (active, auto_ok) = match &status {
        Status::Auto => ("auto".to_string(), true),
        Status::Selected(l) => (id(l), true),
        Status::DetectorMissing { fallback: l } | Status::OneLanguage(l) | Status::NoMatch(l) | Status::Undetectable { language: l, .. } => (id(l), false),
    };
    let mut codes: Vec<String> = Vec::new();
    for c in e.languages.iter().map(|c| id(c)) {
        if !codes.contains(&c) {
            codes.push(c);
        }
    }
    let mut main: Vec<String> = Vec::new();
    for c in tr.spoken_languages.iter().map(|c| id(c)).chain((active != "auto").then(|| active.clone())) {
        if codes.contains(&c) && !main.contains(&c) {
            main.push(c);
        }
    }
    let mut others: Vec<(String, String)> = codes.iter().filter(|c| !main.contains(c)).map(|c| (c.clone(), language_name(c))).collect();
    others.sort_by(|a, b| a.1.cmp(&b.1));
    LanguageMenu { active, auto_ok, status, main, others }
}

/// English name of a language code (zh is "Mandarin (Chinese)").
pub fn language_name(code: &str) -> String {
    let base = crate::langdetect::base(code).to_lowercase();
    if base == "zh" {
        return "Mandarin (Chinese)".into();
    }
    let name = NAMES.iter().find(|(c, _)| *c == base).map(|(_, n)| *n);
    match (name, code.split_once(['-', '_'])) {
        (Some(n), Some((_, region))) => format!("{n} ({})", region.to_uppercase()),
        (Some(n), None) => n.to_string(),
        (None, _) => code.to_string(),
    }
}

const NAMES: &[(&str, &str)] = &[
    ("ab", "Abkhazian"), ("af", "Afrikaans"), ("am", "Amharic"), ("ar", "Arabic"), ("as", "Assamese"),
    ("az", "Azerbaijani"), ("ba", "Bashkir"), ("be", "Belarusian"), ("bg", "Bulgarian"), ("bn", "Bangla"),
    ("bo", "Tibetan"), ("br", "Breton"), ("bs", "Bosnian"), ("ca", "Catalan"), ("ceb", "Cebuano"),
    ("cs", "Czech"), ("cy", "Welsh"), ("da", "Danish"), ("de", "German"), ("el", "Greek"),
    ("en", "English"), ("eo", "Esperanto"), ("es", "Spanish"), ("et", "Estonian"), ("eu", "Basque"),
    ("fa", "Persian"), ("fi", "Finnish"), ("fil", "Filipino"), ("fo", "Faroese"), ("fr", "French"),
    ("ga", "Irish"), ("gl", "Galician"), ("gn", "Guarani"), ("gu", "Gujarati"), ("gv", "Manx"),
    ("ha", "Hausa"), ("haw", "Hawaiian"), ("he", "Hebrew"), ("hi", "Hindi"), ("hr", "Croatian"),
    ("ht", "Haitian Creole"), ("hu", "Hungarian"), ("hy", "Armenian"), ("ia", "Interlingua"), ("id", "Indonesian"),
    ("is", "Icelandic"), ("it", "Italian"), ("iw", "Hebrew"), ("ja", "Japanese"), ("jv", "Javanese"),
    ("jw", "Javanese"), ("ka", "Georgian"), ("kk", "Kazakh"), ("km", "Khmer"), ("kn", "Kannada"),
    ("ko", "Korean"), ("ky", "Kyrgyz"), ("la", "Latin"), ("lb", "Luxembourgish"), ("ln", "Lingala"),
    ("lo", "Lao"), ("lt", "Lithuanian"), ("lv", "Latvian"), ("mg", "Malagasy"), ("mi", "Māori"),
    ("mk", "Macedonian"), ("ml", "Malayalam"), ("mn", "Mongolian"), ("mr", "Marathi"), ("ms", "Malay"),
    ("mt", "Maltese"), ("my", "Burmese"), ("nb", "Norwegian Bokmål"), ("ne", "Nepali"), ("nl", "Dutch"),
    ("nn", "Norwegian Nynorsk"), ("no", "Norwegian"), ("oc", "Occitan"), ("pa", "Punjabi"), ("pl", "Polish"),
    ("ps", "Pashto"), ("pt", "Portuguese"), ("ro", "Romanian"), ("ru", "Russian"), ("sa", "Sanskrit"),
    ("sco", "Scots"), ("sd", "Sindhi"), ("si", "Sinhala"), ("sk", "Slovak"), ("sl", "Slovenian"),
    ("sn", "Shona"), ("so", "Somali"), ("sq", "Albanian"), ("sr", "Serbian"), ("su", "Sundanese"),
    ("sv", "Swedish"), ("sw", "Swahili"), ("ta", "Tamil"), ("te", "Telugu"), ("tg", "Tajik"),
    ("th", "Thai"), ("tk", "Turkmen"), ("tl", "Tagalog"), ("tr", "Turkish"), ("tt", "Tatar"),
    ("uk", "Ukrainian"), ("ur", "Urdu"), ("uz", "Uzbek"), ("vi", "Vietnamese"), ("war", "Waray"),
    ("yi", "Yiddish"), ("yo", "Yoruba"), ("yue", "Cantonese"), ("zh", "Chinese"),
];

/// Other names of languages: what their speakers call them, and what else
/// people type for them.
const OTHER_NAMES: &str = include_str!("../assets/language_names.tsv");

/// How well `query` names the language `code`: 0 the start of one of its
/// names, 1 a part of one; `shown` is its name in the interface.
pub fn language_match(code: &str, shown: &str, query: &str) -> Option<u8> {
    let q = query.trim().to_lowercase();
    let base = canonical(&code.to_lowercase()).to_string();
    let others = OTHER_NAMES.lines().filter_map(|l| l.split_once('\t')).find(|(c, _)| *c == base).map(|(_, n)| n).unwrap_or_default();
    let names = [code.to_lowercase(), shown.to_lowercase(), language_name(code).to_lowercase(), others.to_string()];
    let starts = |n: &str| n.starts_with(&q) || n.split([' ', '(']).any(|w| w.starts_with(&q));
    if names.iter().any(|n| starts(n)) {
        Some(0)
    } else {
        names[1..].iter().any(|n| n.contains(&q)).then_some(1)
    }
}

pub fn human_size(b: u64) -> String {
    let mb = b as f64 / 1_000_000.0;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else {
        format!("{mb:.0} MB")
    }
}

#[derive(Clone, PartialEq)]
pub enum Status {
    Downloading,
    Verifying,
    Done,
    Failed(String),
}

/// A download running in its own thread.
pub struct Download {
    pub status: Arc<Mutex<Status>>,
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<Mutex<bool>>,
    part: PathBuf,
    pub total: u64,
    /// When it started, and the bytes an earlier attempt had left.
    began: (std::time::Instant, u64),
}

impl Download {
    pub fn start(e: &Entry) -> Download {
        let dir = models_dir();
        let _ = std::fs::create_dir_all(&dir);
        let part = dir.join(format!("{}.part", e.file));
        let d = Download {
            status: Arc::new(Mutex::new(Status::Downloading)),
            child: Arc::new(Mutex::new(None)),
            cancelled: Arc::new(Mutex::new(false)),
            total: e.size,
            began: (std::time::Instant::now(), std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0)),
            part: part.clone(),
        };
        let (status, child, cancelled) = (d.status.clone(), d.child.clone(), d.cancelled.clone());
        let e = e.clone();
        std::thread::spawn(move || {
            let urls = [
                format!("https://huggingface.co/{}/resolve/{}/{}", e.repo, e.revision, e.file),
                format!("https://blob.handy.computer/{}/{}/{}", e.repo, e.revision, e.file),
            ];
            let stopped = || *cancelled.lock().unwrap();
            let mut result = Err(String::new());
            for url in &urls {
                if stopped() {
                    return;
                }
                *status.lock().unwrap() = Status::Downloading;
                // An attempt that ended while checking left it whole, and
                // servers refuse to go on from the end of a file.
                let whole = e.size > 0 && std::fs::metadata(&part).is_ok_and(|m| m.len() == e.size);
                result = if whole { Ok(()) } else { run_curl(url, &part, &child) };
                if stopped() {
                    return;
                }
                if result.as_ref().is_err_and(|e| cannot_resume(e)) {
                    crate::log!("{url} cannot go on from a part; starting over");
                    let _ = std::fs::remove_file(&part);
                    result = run_curl(url, &part, &child);
                    if stopped() {
                        return;
                    }
                }
                if result.is_ok() {
                    *status.lock().unwrap() = Status::Verifying;
                    let sum = sha256_file(&part);
                    // The file may be another download's by now.
                    if stopped() {
                        return;
                    }
                    result = match sum {
                        Ok(h) if e.sha256.is_empty() || h == e.sha256 => std::fs::rename(&part, e.own_path()).map_err(|x| x.to_string()),
                        Ok(_) => {
                            let _ = std::fs::remove_file(&part);
                            Err("checksum mismatch; the file was corrupted".into())
                        }
                        Err(x) => Err(x),
                    };
                }
                match &result {
                    Ok(()) => break,
                    Err(err) => crate::log!("download failed from {url}: {err}"),
                }
            }
            *status.lock().unwrap() = match result {
                Ok(()) => {
                    crate::log!("downloaded model {}", e.file);
                    Status::Done
                }
                Err(x) => Status::Failed(x),
            };
        });
        d
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn received(&self) -> u64 {
        std::fs::metadata(&self.part).map(|m| m.len()).unwrap_or(0)
    }

    pub fn percent(&self) -> u64 {
        if self.total > 0 { (self.received() * 100 / self.total).min(100) } else { 0 }
    }

    /// The seconds left at the speed so far, once that says something.
    pub fn left(&self) -> Option<f32> {
        let secs = self.began.0.elapsed().as_secs_f32();
        let got = self.received();
        let speed = got.saturating_sub(self.began.1) as f32 / secs;
        (secs > 3.0 && speed > 0.0 && self.total > got).then(|| (self.total - got) as f32 / speed)
    }

    /// Stops it and keeps what came, for the next start to go on from.
    pub fn pause(&self) {
        *self.cancelled.lock().unwrap() = true;
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn cancel(&self) {
        self.pause();
        let _ = std::fs::remove_file(&self.part);
    }
}

/// Whether curl failed because the server takes no request for the rest of a
/// file: "(33) … Cannot resume", "(36) … bad resume" or HTTP's 416.
fn cannot_resume(error: &str) -> bool {
    ["curl: (33)", "curl: (36)", "error: 416"].iter().any(|e| error.contains(e))
}

fn run_curl(url: &str, part: &PathBuf, slot: &Arc<Mutex<Option<Child>>>) -> Result<(), String> {
    let mut cmd = crate::proxy::curl();
    // -C - resumes a partial file left by an earlier attempt.
    cmd.args(["-L", "-f", "-sS", "--retry", "2", "-C", "-"]).args(crate::util::CURL_STALLS).arg("-o").arg(part).arg(url);
    cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    let c = cmd.spawn().map_err(|e| format!("cannot run curl: {e}"))?;
    *slot.lock().unwrap() = Some(c);
    // Wait without holding the lock, so cancel can kill it.
    loop {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let mut g = slot.lock().unwrap();
        let c = g.as_mut().unwrap();
        if let Some(st) = c.try_wait().map_err(|e| e.to_string())? {
            let mut err = String::new();
            if let Some(mut s) = c.stderr.take() {
                let _ = s.read_to_string(&mut err);
            }
            *g = None;
            return match (st.success(), err.trim()) {
                (true, _) => Ok(()),
                (false, "") => Err(format!("curl failed ({st})")),
                (false, e) => Err(e.to_string()),
            };
        }
    }
}

pub fn sha256_file(p: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn delete(e: &Entry) -> Result<(), String> {
    std::fs::remove_file(e.own_path()).map_err(|x| x.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_system_languages() {
        let tags = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(suggested_languages(&tags(&["pt-BR", "en-US", "pt-PT"])), ["pt", "en"]);
        assert_eq!(suggested_languages(&tags(&["de-DE", "fr-FR", "es-ES", "it-IT"])), ["de", "fr", "es", "en"]);
        assert_eq!(suggested_languages(&tags(&["C"])), ["en"]);
    }

    #[test]
    fn catalog_parses_and_ranks() {
        let e = entries();
        assert!(e.len() > 20);
        assert_eq!(e[0].id, "parakeet-unified-en-0.6b");
        assert!(e[0].recommended && e[0].size > 0 && !e[0].sha256.is_empty());
        assert!(e.iter().all(|m| !m.file.contains('/')));
        let d = detector().expect("detector");
        assert!(d.file.ends_with(".gguf") && d.size > 0);
        assert!(detector_labels().len() > 100);
    }

    #[test]
    fn grades_and_speed() {
        assert_eq!(grade(2.0), "A+");
        assert_eq!(grade(4.5), "A-");
        assert_eq!(grade(12.0), "C+");
        assert_eq!(grade(25.0), "D");
        assert_eq!(grade(31.0), "F");
        assert_eq!(speed_level(1.0), 4);
        assert_eq!(speed_level(4.0), 2);
        assert_eq!(speed_level(30.0), 0);
    }

    #[test]
    fn recommends_for_english_and_more() {
        let p = recommend(&["en".into()]);
        assert!(!p.is_empty());
        assert!(p.iter().any(|p| p.roles.contains(&"best")));
        assert_eq!(p[0].status, "eligible");
        let roles: usize = p.iter().map(|p| p.roles.len()).sum();
        assert_eq!(roles, 3);
        let p = recommend(&["pt".into(), "en".into()]);
        assert!(!p.is_empty());
        let langs = recommendable_languages();
        assert_eq!(langs[0], "en");
        assert!(langs.len() > 10);
        assert_eq!(language_name("pt-BR"), "Portuguese (BR)");
        assert_eq!(language_name("zh"), "Mandarin (Chinese)");
    }

    #[test]
    fn languages_by_any_name() {
        let hit = |code, q| language_match(code, "", q);
        assert_eq!((hit("de", "deutsch"), hit("ja", "日本"), hit("fa", "farsi"), hit("pt", "portugu")), (Some(0), Some(0), Some(0), Some(0)));
        assert_eq!((hit("zh", "manda"), hit("nb", "bokm"), hit("en", "nglis"), hit("en", "xx")), (Some(0), Some(0), Some(1), None));
        assert_eq!(hit("en", ""), Some(0));
    }

    #[test]
    fn engine_gate() {
        assert!(engine_ok(&None));
        assert!(engine_ok(&Some("0.6.0".into())));
        assert!(engine_ok(&Some("0.5.9".into())));
        assert!(!engine_ok(&Some("0.7.0".into())));
    }
}
