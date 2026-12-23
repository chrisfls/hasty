//! Work that outlives the window: downloads, and files that wait for their
//! transcription. Handy hides its window and goes on; here the panel's
//! process goes on without one until the work is done. When hasty quits, or
//! the panel opens again, the rest is written down for the next panel.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use serde_json::json;

use super::history::Job;
use super::App;
use crate::catalog::{self, Download, Status};
use crate::config::Config;
use crate::{history, ipc, log, util};

/// Tells a new panel to wait for the lock of the one that started it.
const WAIT: &str = "HASTY_SETTINGS_WAIT"; // no-tr

fn work_path() -> PathBuf {
    Config::dir().join("settings-work.json")
}

fn focus_path() -> PathBuf {
    Config::dir().join("settings-focus")
}

/// What the window leaves when it closes.
#[derive(Default)]
pub(super) struct Left {
    downloads: HashMap<String, Download>,
    use_after: HashSet<String>,
    job: Option<Job>,
    waiting: VecDeque<String>,
    files: Vec<PathBuf>,
    follow_main: bool,
    /// The program to open the panel with again, after an update.
    relaunch: Option<PathBuf>,
}

static LEFT: Mutex<Option<Left>> = Mutex::new(None);

/// Whether this is the only panel. Otherwise the open one comes to the front,
/// on `page` when one is given.
pub(super) fn only_panel(page: Option<&str>) -> bool {
    let tries = if std::env::var_os(WAIT).is_some() { 50 } else { 1 };
    for i in 0..tries {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        if util::single_instance_named("hasty-settings") {
            let _ = std::fs::remove_file(focus_path());
            return true;
        }
    }
    let _ = std::fs::write(focus_path(), page.unwrap_or_default());
    false
}

fn focus_asked() -> Option<String> {
    let page = std::fs::read_to_string(focus_path()).ok()?;
    let _ = std::fs::remove_file(focus_path());
    Some(page)
}

/// Brings the window to the front each time another `hasty settings` asks,
/// until `stop`; the page it asks for comes out of the receiver.
pub(super) fn watch_focus(ctx: egui::Context, stop: Arc<AtomicBool>) -> Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while !stop.load(Relaxed) {
            if let Some(page) = focus_asked() {
                let _ = tx.send(page);
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                ctx.request_repaint();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    rx
}

impl App {
    /// Stops the work and writes it down for the next panel.
    pub(super) fn park_work(&mut self) {
        self.take_work().park();
    }

    /// Goes on with what an earlier panel wrote down.
    pub(super) fn resume_work(&mut self) {
        let Ok(text) = std::fs::read_to_string(work_path()) else { return };
        let _ = std::fs::remove_file(work_path());
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return };
        let all: Vec<catalog::Entry> = self.catalog().iter().cloned().chain(catalog::detector()).collect();
        for (id, then_use) in v["downloads"].as_object().into_iter().flatten() {
            if let Some(e) = all.iter().find(|e| e.id == *id && !e.installed()) {
                self.downloads.insert(id.clone(), Download::start(e));
                if then_use.as_bool() == Some(true) {
                    self.use_after.insert(id.clone());
                }
            }
        }
        let list = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect::<Vec<_>>();
        let known: HashSet<String> = self.history.iter().map(|e| e.time.clone()).collect();
        self.hist.waiting.extend(list("history").into_iter().filter(|t| known.contains(t)));
        self.enqueue(list("files").into_iter().map(PathBuf::from).collect());
    }

    fn take_work(&mut self) -> Left {
        Left {
            downloads: std::mem::take(&mut self.downloads),
            use_after: std::mem::take(&mut self.use_after),
            job: self.hist.job.take(),
            waiting: std::mem::take(&mut self.hist.waiting),
            files: self.hist.take_reads(),
            follow_main: self.follow_main,
            relaunch: self.relaunch.take(),
        }
    }

    /// The window closes: its work stays for `finish`.
    pub(super) fn leave_work(&mut self) {
        *LEFT.lock().unwrap() = Some(self.take_work());
    }
}

impl Left {
    fn idle(&self) -> bool {
        self.downloads.is_empty() && self.job.is_none() && self.waiting.is_empty()
    }

    fn park(mut self) {
        if let Some(j) = self.job.take() {
            self.waiting.push_front(j.stop());
        }
        for d in self.downloads.values() {
            d.pause();
        }
        if self.idle() && self.files.is_empty() {
            return;
        }
        let downloads: serde_json::Map<_, _> = self.downloads.keys().map(|id| (id.clone(), self.use_after.contains(id).into())).collect();
        let v = json!({"downloads": downloads, "history": self.waiting, "files": self.files});
        if let Err(e) = std::fs::write(work_path(), v.to_string()) {
            log!("cannot keep the panel's work: {e}");
        }
    }

    /// One look at the work; starts what comes next.
    fn step(&mut self) {
        let mut ended = Vec::new();
        for (id, d) in &self.downloads {
            match d.status() {
                Status::Done => ended.push((id.clone(), true)),
                Status::Failed(e) => {
                    log!("download of {id} failed: {e}");
                    ended.push((id.clone(), false));
                }
                _ => {}
            }
        }
        for (id, ok) in ended {
            self.downloads.remove(&id);
            if self.use_after.remove(&id) && ok {
                if let Some(e) = catalog::entries().iter().find(|e| e.id == id) {
                    let _ = Config::set_path("engine.model", &toml::Value::String(e.config_value()).to_string());
                }
            }
        }
        if let Some(path) = self.files.pop() {
            match crate::decode::read(&path) {
                Ok(pcm) if !pcm.is_empty() => {
                    let keep = Config::load().unwrap_or_default().history;
                    self.waiting.push_back(history::begin_file(&keep, &pcm, &super::history::file_name(&path)));
                }
                r => log!("cannot read {}: {}", path.display(), r.err().unwrap_or("no audio in it".into())), // no-tr
            }
        }
        if self.job.as_ref().is_some_and(|j| !matches!(j.done.try_recv(), Err(TryRecvError::Empty))) {
            self.job = None;
        }
        if self.job.is_none() {
            self.job = self.waiting.pop_front().and_then(|t| Job::start(&t).map_err(|e| log!("cannot transcribe: {e}")).ok());
        }
    }
}

/// After the window closed: finishes its work, unless hasty quits or the
/// panel opens again first.
pub(super) fn finish() {
    let Some(mut left) = LEFT.lock().unwrap().take() else { return };
    let again = |exe: PathBuf, page: &str| {
        let _ = std::process::Command::new(exe).arg("settings").args(Some(page).filter(|p| !p.is_empty())).env(WAIT, "1").spawn();
    };
    if let Some(exe) = left.relaunch.take() {
        left.park();
        return again(exe, "about");
    }
    while !left.idle() || !left.files.is_empty() {
        if let Some(page) = focus_asked() {
            left.park();
            if let Ok(exe) = std::env::current_exe() {
                again(exe, &page);
            }
            return;
        }
        if left.follow_main && !ipc::running() {
            return left.park();
        }
        left.step();
        std::thread::sleep(Duration::from_millis(300));
    }
}
