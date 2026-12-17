//! Handy's model catalog (assets/catalog.json, MIT) and model downloads.
//! Downloads run `curl` in a thread, verify the sha256, then rename the file
//! into the models folder.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::{hf_hub, models_dir};

const CATALOG: &str = include_str!("../assets/catalog.json");

/// Handy's own ordering; the first five are its recommendations.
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
struct Root {
    models: Vec<Raw>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Raw {
    id: String,
    name: String,
    description: String,
    repository: String,
    revision: String,
    languages: Vec<String>,
    capabilities: Caps,
    quant: String,
    role: String,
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
    pub file: String,
    pub size: u64,
    pub sha256: String,
    pub languages: Vec<String>,
    pub caps: Caps,
    pub recommended: bool,
}

/// Speech models offered for download, Handy's picks first.
pub fn entries() -> Vec<Entry> {
    let root: Root = match serde_json::from_str(CATALOG) {
        Ok(r) => r,
        Err(e) => {
            crate::log!("catalog parse error: {e}");
            return Vec::new();
        }
    };
    let mut out: Vec<Entry> = root
        .models
        .into_iter()
        .filter(|m| m.role == "asr")
        .filter_map(|m| {
            let f = m.files.get(&m.quant)?.clone();
            if f.filename.is_empty() || f.filename.contains('/') {
                return None;
            }
            let rank = RANKING.iter().position(|r| *r == m.id);
            Some(Entry {
                recommended: rank.is_some_and(|r| r < RECOMMENDED),
                id: m.id,
                name: m.name,
                description: m.description,
                repo: m.repository,
                revision: m.revision,
                file: f.filename,
                size: f.size,
                sha256: f.sha256.to_lowercase(),
                languages: m.languages,
                caps: m.capabilities,
            })
        })
        .collect();
    let rank = |e: &Entry| RANKING.iter().position(|r| *r == e.id).unwrap_or(RANKING.len());
    out.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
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

    pub fn installed(&self) -> bool {
        self.own_path().exists() || self.hf_path().is_some()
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
            part: part.clone(),
            total: e.size,
        };
        let (status, child, cancelled) = (d.status.clone(), d.child.clone(), d.cancelled.clone());
        let e = e.clone();
        std::thread::spawn(move || {
            let urls = [
                format!("https://huggingface.co/{}/resolve/{}/{}", e.repo, e.revision, e.file),
                format!("https://blob.handy.computer/{}/{}/{}", e.repo, e.revision, e.file),
            ];
            let mut last_err = String::new();
            let mut ok = false;
            for url in &urls {
                if *cancelled.lock().unwrap() {
                    return;
                }
                match run_curl(url, &part, &child) {
                    Ok(()) => {
                        ok = true;
                        break;
                    }
                    Err(err) => {
                        crate::log!("download failed from {url}: {err}");
                        last_err = err;
                    }
                }
            }
            if *cancelled.lock().unwrap() {
                let _ = std::fs::remove_file(&part);
                return;
            }
            if !ok {
                *status.lock().unwrap() = Status::Failed(last_err);
                return;
            }
            *status.lock().unwrap() = Status::Verifying;
            let result = match sha256_file(&part) {
                Ok(h) if e.sha256.is_empty() || h == e.sha256 => std::fs::rename(&part, e.own_path()).map_err(|x| x.to_string()),
                Ok(_) => {
                    let _ = std::fs::remove_file(&part);
                    Err("checksum mismatch; the file was corrupted".into())
                }
                Err(x) => Err(x),
            };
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

    pub fn cancel(&self) {
        *self.cancelled.lock().unwrap() = true;
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
    }
}

fn run_curl(url: &str, part: &PathBuf, slot: &Arc<Mutex<Option<Child>>>) -> Result<(), String> {
    let mut cmd = Command::new("curl");
    // -C - resumes a partial file left by an earlier attempt.
    cmd.args(["-L", "-f", "-sS", "--retry", "2", "-C", "-", "-o"]).arg(part).arg(url);
    cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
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

fn sha256_file(p: &PathBuf) -> Result<String, String> {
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
    #[test]
    fn catalog_parses_and_ranks() {
        let e = super::entries();
        assert!(e.len() > 20);
        assert_eq!(e[0].id, "parakeet-unified-en-0.6b");
        assert!(e[0].recommended && e[0].size > 0 && !e[0].sha256.is_empty());
        assert!(e.iter().all(|m| !m.file.contains('/')));
    }
}
