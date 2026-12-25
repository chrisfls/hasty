//! History: past transcripts with copy, star, re-transcribe, delete and a
//! player for each recording; audio and video files, picked or dropped, which
//! are read into an entry and then transcribed like one.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Align, Color32, RichText, Sense, Stroke};

use super::icons;
use super::ui::{self, tr, trf, Weight, DANGER};
use super::App;
use crate::sound::{wav_secs, Player};
use crate::{decode, history, util};

/// How long the copy button shows its check, as in Handy.
const COPIED: Duration = Duration::from_secs(2);

/// Longer transcripts fold to this many lines behind "Show more".
const FOLD_ROWS: usize = 4;

/// Entries drawn at first, and added each time the end of the list shows.
const PAGE: usize = 30;

fn friendly_time(t: &str) -> String {
    let (date, clock) = t.split_once(' ').unwrap_or((t, ""));
    let hm = clock.get(..5).unwrap_or(clock);
    if util::now_string().starts_with(date) {
        trf("Today, {{time}}", &[("time", hm)])
    } else {
        format!("{date}, {hm}")
    }
}

pub(super) fn file_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// "1:05", or "1:02:05" from an hour on.
pub(super) fn clock(secs: f32) -> String {
    let (h, m, s) = (secs as u32 / 3600, secs as u32 / 60 % 60, secs as u32 % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") } // no-tr
}

/// A file whose audio is being read, before it is an entry.
pub(super) struct FileRead {
    path: PathBuf,
    /// Why its audio cannot be read.
    failed: Option<String>,
}

/// An entry being transcribed by a `hasty history retry` of its own, which
/// saves the text itself, even after this window closes.
pub(super) struct Job {
    time: String,
    child: Arc<Mutex<Child>>,
    percent: Arc<AtomicU8>,
    pub(super) done: Receiver<Result<(), String>>,
    cancelled: bool,
}

impl Job {
    pub(super) fn start(time: &str) -> Result<Job, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = util::quiet_command(exe)
            .args(["history", "retry", time, "--progress"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stderr = child.stderr.take();
        let child = Arc::new(Mutex::new(child));
        let percent = Arc::new(AtomicU8::new(0));
        let (its, shown) = (child.clone(), percent.clone());
        let done = spawn(move || {
            let mut last = String::new();
            for line in stderr.into_iter().flat_map(|e| BufReader::new(e).lines()).map_while(Result::ok) {
                match line.strip_prefix(history::PROGRESS).and_then(|p| p.parse().ok()) {
                    Some(p) => shown.store(p, Relaxed),
                    None if !line.trim().is_empty() => last = line,
                    None => {}
                }
            }
            match its.lock().unwrap().wait() {
                Ok(s) if s.success() => Ok(()),
                _ => Err(last),
            }
        });
        Ok(Job { time: time.into(), child, percent, done, cancelled: false })
    }

    fn cancel(&mut self) {
        self.cancelled = true;
        let _ = self.child.lock().unwrap().kill();
    }

    /// Ends it with nothing saved, and gives the entry back.
    pub(super) fn stop(mut self) -> String {
        self.cancel();
        self.time
    }

    /// What the row and the footer say about it.
    fn status(&self) -> String {
        match self.percent.load(Relaxed) {
            0 => tr("Transcribing..."),
            p => trf("Transcribing, {{percent}}%", &[("percent", &p.to_string())]),
        }
    }
}

/// The file being read. Whoever sets the flag first has it: the thread that
/// reads it, to make an entry, or `take_reads`, to leave it for later.
type Reading = (Arc<AtomicBool>, Receiver<Result<String, String>>);

/// The page's own state.
#[derive(Default)]
pub(super) struct HistoryView {
    reads: VecDeque<FileRead>,
    reading: Option<Reading>,
    pub(super) waiting: VecDeque<String>,
    pub(super) job: Option<Job>,
    /// The recording being played, and the entry it belongs to.
    player: Option<(String, Player)>,
    /// Where the playback handle is while it is dragged.
    seeking: Option<f32>,
    /// Length of each recording, by entry.
    lengths: HashMap<String, Option<f32>>,
    copied: Option<(String, Instant)>,
    /// Entries that show the transcript post-processing was given.
    raw: HashSet<String>,
    shown: usize,
    /// hasty itself runs, so a pending entry will get its text.
    alive: bool,
}

impl HistoryView {
    /// The files not read yet. One that just became an entry waits with the
    /// others for its transcription.
    pub(super) fn take_reads(&mut self) -> Vec<PathBuf> {
        if let Some((taken, rx)) = self.reading.take() {
            if taken.swap(true, Relaxed) {
                if let Some(i) = self.reads.iter().position(|r| r.failed.is_none()) {
                    self.reads.remove(i);
                }
                self.waiting.extend(rx.recv().ok().and_then(Result::ok));
            }
        }
        self.reads.drain(..).filter(|r| r.failed.is_none()).map(|r| r.path).collect()
    }

    /// What it is doing, for the footer.
    pub(super) fn status(&self) -> Option<String> {
        match &self.job {
            Some(j) => Some(j.status()),
            None => self.busy().then(|| tr("Waiting to transcribe")),
        }
    }

    fn busy(&self) -> bool {
        self.job.is_some() || !self.waiting.is_empty() || self.reading.is_some()
    }
}

/// What a click on an entry asks for.
enum Act {
    Delete,
    Star,
    Fold,
    Raw,
    Retry,
    Cancel,
    Copy,
    Play,
    Pause,
    Seek(f32),
}

impl App {
    /// Adds files to the transcription queue; unsupported ones are refused.
    pub(super) fn enqueue(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !p.is_file() || !decode::EXTENSIONS.contains(&ext.as_str()) {
                self.error = trf("Couldn't read audio from {{name}}.", &[("name", &file_name(&p))]);
                continue;
            }
            let reads = &mut self.hist.reads;
            reads.retain(|r| r.path != p || r.failed.is_none());
            if !reads.iter().any(|r| r.path == p) {
                reads.push_back(FileRead { path: p, failed: None });
            }
        }
    }

    /// Reads the files and transcribes the entries that wait, one at a time,
    /// and collects the file picker.
    pub(super) fn pump_history(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.picker_rx {
            match rx.try_recv() {
                Ok(paths) => {
                    self.picker_rx = None;
                    self.enqueue(paths);
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(150)),
                Err(_) => self.picker_rx = None,
            }
        }
        if let Some(r) = self.hist.reading.as_ref().and_then(|(_, rx)| ended(rx.try_recv())) {
            self.hist.reading = None;
            if let Some(i) = self.hist.reads.iter().position(|r| r.failed.is_none()) {
                match r {
                    Ok(time) => {
                        self.hist.reads.remove(i);
                        self.hist.waiting.push_back(time);
                    }
                    Err(e) => self.hist.reads[i].failed = Some(e),
                }
            }
            self.reload_history();
        }
        if self.hist.reading.is_none() {
            if let Some(path) = self.hist.reads.iter().find(|r| r.failed.is_none()).map(|r| r.path.clone()) {
                let keep = self.cfg.history.clone();
                let taken = Arc::new(AtomicBool::new(false));
                let its = taken.clone();
                let rx = spawn(move || {
                    let pcm = decode::read(&path)?;
                    if pcm.is_empty() {
                        return Err("no audio in it".into()); // no-tr
                    }
                    if its.swap(true, Relaxed) {
                        return Err("left for later".into()); // no-tr
                    }
                    Ok(history::begin_file(&keep, &pcm, &file_name(&path)))
                });
                self.hist.reading = Some((taken, rx));
            }
        }
        if let Some(r) = self.hist.job.as_ref().and_then(|j| ended(j.done.try_recv())) {
            let job = self.hist.job.take().unwrap();
            // Its recording may be gone, when none are kept.
            self.hist.lengths.remove(&job.time);
            if let (Err(e), false) = (r, job.cancelled) {
                self.error = trf("Transcription failed: {{error}}", &[("error", &e)]);
            }
            self.reload_history();
        }
        if self.hist.job.is_none() {
            if let Some(time) = self.hist.waiting.pop_front() {
                match Job::start(&time) {
                    Ok(j) => self.hist.job = Some(j),
                    Err(e) => self.error = trf("Transcription failed: {{error}}", &[("error", &e)]),
                }
            }
        }
        if self.hist.busy() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    pub(super) fn reload_history(&mut self) {
        self.hist.alive = crate::ipc::running();
        self.history = history::entries();
        self.starred = history::starred();
    }

    pub(super) fn page_history(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let picking = self.picker_rx.is_some();
            if ui::button(ui, !picking, icons::AUDIO, "Transcribe File", true).clicked() {
                self.picker_rx = Some(spawn(pick_files));
            }
            if ui::button(ui, true, icons::FOLDER, "Open Recordings Folder", false).clicked() {
                let dir = history::recordings_dir();
                let _ = std::fs::create_dir_all(&dir);
                util::open_path(&dir);
            }
            if !self.history.is_empty() {
                ui.with_layout(ui::trail(Align::Center), |ui| {
                    if ui::confirmed(ui, &mut self.confirm_delete, "\u{0}history", "Clear") {
                        self.hist.player = None;
                        history::clear();
                        self.reload_history();
                    }
                    if self.confirm_delete.is_some() {
                        ui.label(RichText::new(tr("Delete every entry except saved ones?")).small().color(ui::ink(ui, DANGER)));
                    }
                });
            }
        });
        ui.add_space(4.0);
        ui::note(ui, "Drop audio or video files on this window to transcribe them.");
        ui.add_space(10.0);

        if self.history.is_empty() && self.hist.reads.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                let c = ui::weak(ui);
                ui::icon(ui, icons::HISTORY, 34.0, c);
                ui.add_space(6.0);
                ui.label(RichText::new(tr("No transcriptions yet. Start recording to build your history!")).color(ui::weak(ui)));
            });
            return;
        }

        let mut act: Option<(Act, usize)> = None;
        let mut drop_read = None;
        self.hist.shown = self.hist.shown.max(PAGE);
        ui::panel_frame(ui).inner_margin(egui::Margin::symmetric(16, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, r) in self.hist.reads.iter().enumerate() {
                if i > 0 {
                    line(ui);
                }
                if read_row(ui, r) {
                    drop_read = Some(i);
                }
            }
            for i in 0..self.history.len().min(self.hist.shown) {
                if i > 0 || !self.hist.reads.is_empty() {
                    line(ui);
                }
                if let Some(a) = self.entry(ui, i) {
                    act = Some((a, i));
                }
            }
        });
        if self.history.len() > self.hist.shown {
            let (end, _) = ui.allocate_exact_size(vec2(1.0, 1.0), Sense::hover());
            if ui.is_rect_visible(end.expand(300.0)) {
                self.hist.shown += PAGE;
                ui.ctx().request_repaint();
            }
        }
        if let Some(i) = drop_read {
            self.hist.reads.remove(i);
        }
        if let Some((a, i)) = act {
            self.act(ui.ctx(), a, i);
        }
        if self.hist.player.as_ref().is_some_and(|(_, p)| p.playing()) {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        if let Some((_, at)) = &self.hist.copied {
            if at.elapsed() < COPIED {
                ui.ctx().request_repaint_after(COPIED - at.elapsed());
            } else {
                self.hist.copied = None;
            }
        }
    }

    fn act(&mut self, ctx: &egui::Context, act: Act, i: usize) {
        let entry = self.history[i].clone();
        let time = entry.time.clone();
        let toggle = |set: &mut HashSet<String>, t: String| {
            if !set.remove(&t) {
                set.insert(t);
            }
        };
        match act {
            Act::Delete => {
                self.stop(&time);
                history::delete(&time);
                self.reload_history();
            }
            Act::Star => {
                history::set_starred(&time, !self.starred.contains(&time));
                self.starred = history::starred();
            }
            Act::Fold => toggle(&mut self.expanded, time),
            Act::Raw => toggle(&mut self.hist.raw, time),
            Act::Retry => {
                self.pause_player();
                self.hist.waiting.push_back(time);
            }
            Act::Cancel => self.stop(&time),
            Act::Copy => {
                let raw = entry.raw.filter(|_| self.hist.raw.contains(&time));
                ctx.copy_text(raw.unwrap_or(entry.text));
                self.hist.copied = Some((time, Instant::now()));
            }
            Act::Pause => self.pause_player(),
            Act::Play => {
                if let Some(p) = self.player(&time) {
                    p.play();
                }
            }
            Act::Seek(secs) => {
                if let Some(p) = self.player(&time) {
                    p.seek(secs);
                }
            }
        }
    }

    fn pause_player(&mut self) {
        if let Some((_, p)) = &mut self.hist.player {
            p.pause();
        }
    }

    /// Forgets the player and the transcription of the entry stamped `time`.
    fn stop(&mut self, time: &str) {
        self.hist.waiting.retain(|t| t != time);
        if let Some(j) = self.hist.job.as_mut().filter(|j| j.time == time) {
            j.cancel();
        }
        if self.hist.player.as_ref().is_some_and(|(t, _)| t == time) {
            self.hist.player = None;
        }
    }

    /// The player of the entry stamped `time`. There is one at a time, so
    /// asking for it stops another entry's.
    fn player(&mut self, time: &str) -> Option<&mut Player> {
        if self.hist.player.as_ref().is_none_or(|(t, _)| t != time) {
            self.hist.player = None;
            match Player::open(&history::recording(time)?, &self.cfg.audio.output_device) {
                Ok(p) => self.hist.player = Some((time.to_string(), p)),
                Err(e) => {
                    crate::log!("cannot play the recording: {e}");
                    return None;
                }
            }
        }
        self.hist.player.as_mut().map(|(_, p)| p)
    }

    /// One entry: when, its buttons, its text and its player, as in Handy.
    fn entry(&mut self, ui: &mut egui::Ui, i: usize) -> Option<Act> {
        let mut act = None;
        let e = &self.history[i];
        let time = &e.time;
        let view = &mut self.hist;
        let secs = *view.lengths.entry(time.clone()).or_insert_with(|| history::recording(time).and_then(|r| wav_secs(&r)));
        let running = view.job.as_ref().filter(|j| j.time == *time);
        // hasty is at it, not this panel.
        let pending = e.pending && view.alive && running.is_none();
        let status = running.map(Job::status).or_else(|| view.waiting.contains(time).then(|| tr("Waiting to transcribe"))).or_else(|| pending.then(|| tr("Transcribing...")));
        let has_text = !e.text.trim().is_empty();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            ui.label(RichText::new(friendly_time(time)).medium());
            ui.with_layout(ui::trail(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if ui::icon_button_if(ui, !pending, icons::TRASH, tr("Delete entry")).clicked() {
                    act = Some(Act::Delete);
                }
                if pending {
                } else if status.is_some() {
                    if ui::icon_button(ui, icons::CLOSE, tr("Cancel transcription")).clicked() {
                        act = Some(Act::Cancel);
                    }
                } else if secs.is_some() && ui::icon_button(ui, icons::RESET, tr("Re-transcribe")).clicked() {
                    act = Some(Act::Retry);
                }
                let starred = self.starred.contains(time);
                let tip = if starred { tr("Remove from saved") } else { tr("Save transcription") };
                if ui::icon_button_tinted(ui, true, icons::STAR, tip, starred.then(|| ui::p(ui).link)).clicked() {
                    act = Some(Act::Star);
                }
                let copied = view.copied.as_ref().is_some_and(|(t, _)| t == time);
                let icon = if copied { icons::CHECK } else { icons::COPY };
                if ui::icon_button_if(ui, has_text && status.is_none(), icon, tr("Copy transcription to clipboard")).clicked() {
                    act = Some(Act::Copy);
                }
                if let Some(f) = &e.file {
                    ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.add_space(6.0);
                        let c = ui::weak(ui);
                        ui::icon(ui, icons::AUDIO, 14.0, c);
                        ui.add(egui::Label::new(RichText::new(f).color(c)).truncate()).on_hover_text(f);
                    });
                }
            });
        });
        ui.add_space(4.0);
        if let Some(status) = status {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(13.0));
                ui.label(RichText::new(status).color(ui::weak(ui)));
            });
        } else if !has_text {
            let why = if e.file.is_some() { "Not transcribed. You can transcribe it using the retry icon." } else { "Transcription failed. You can re-transcribe using the retry icon." };
            ui.label(RichText::new(tr(why)).color(ui::weak(ui)));
        } else {
            let raw = e.raw.as_ref().filter(|_| view.raw.contains(time));
            let text = raw.unwrap_or(&e.text);
            let open = self.expanded.contains(time);
            let galley = ui.painter().layout(text.clone(), egui::TextStyle::Body.resolve(ui.style()), Color32::WHITE, ui.available_width());
            let long = galley.rows.len() > FOLD_ROWS;
            if long && !open {
                let n: usize = galley.rows[..FOLD_ROWS].iter().map(|r| r.char_count_including_newline().0).sum();
                let cut: String = text.chars().take(n.saturating_sub(2)).collect();
                ui::wrapped(ui, format!("{}…", cut.trim_end()), true);
            } else {
                ui::wrapped(ui, text, true);
            }
            let links = long || e.raw.is_some();
            if links {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let link = |ui: &mut egui::Ui, label: String| {
                    let b = egui::Button::new(RichText::new(label).small().color(ui::weak(ui))).frame(false);
                    ui.add(b).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                };
                if long && link(ui, if open { tr("Show less") } else { tr("Show more") }) {
                    act = Some(Act::Fold);
                }
                if e.raw.is_some() && link(ui, if raw.is_some() { tr("Pasted") } else { tr("What you said") }) {
                    act = Some(Act::Raw);
                }
            });
            }
        }
        if let Some(secs) = secs {
            let player = view.player.as_ref().filter(|(t, _)| t == time).map(|(_, p)| p);
            if let Some(a) = player_row(ui, secs, player, &mut view.seeking) {
                act = Some(a);
            }
        }
        ui.add_space(8.0);
        act
    }
}

/// Play or pause, where it is, a handle to move it, and how long it is.
fn player_row(ui: &mut egui::Ui, secs: f32, player: Option<&Player>, seeking: &mut Option<f32>) -> Option<Act> {
    let mut act = None;
    let playing = player.is_some_and(|p| p.playing());
    // The handle belongs to the entry that has the player.
    let mut at = player.map(|p| seeking.unwrap_or(p.position())).unwrap_or(0.0).min(secs);
    ui.horizontal(|ui| {
        let (icon, tip) = if playing { (icons::PAUSE, tr("Pause")) } else { (icons::PLAY, tr("Play")) };
        if ui::icon_button_tinted(ui, true, icon, tip, Some(ui::p(ui).text)).clicked() {
            act = Some(if playing { Act::Pause } else { Act::Play });
        }
        let c = ui::weak(ui);
        let time = |ui: &mut egui::Ui, t: f32| ui.add_sized([34.0, 20.0], egui::Label::new(RichText::new(clock(t)).small().color(c)));
        time(ui, at);
        ui.spacing_mut().slider_width = ui.available_width() - 34.0 - 2.0 * ui.spacing().item_spacing.x;
        ui.spacing_mut().interact_size.y = 14.0;
        let r = ui.add(egui::Slider::new(&mut at, 0.0..=secs.max(0.01)).show_value(false).trailing_fill(true));
        r.widget_info(|| egui::WidgetInfo::slider(true, at as f64, tr("Playback position")));
        if r.dragged() && player.is_some() {
            *seeking = Some(at);
        } else if r.changed() || r.drag_stopped() {
            *seeking = None;
            act = Some(Act::Seek(at));
        }
        time(ui, secs);
    });
    act
}

/// A file before it is an entry. True when it is to go.
fn read_row(ui: &mut egui::Ui, r: &FileRead) -> bool {
    let mut gone = false;
    let c = ui::weak(ui);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.set_height(28.0);
        ui::icon(ui, icons::AUDIO, 14.0, c);
        ui.label(RichText::new(file_name(&r.path)).color(c));
        ui.with_layout(ui::trail(Align::Center), |ui| {
            if r.failed.is_some() {
                gone = ui::icon_button(ui, icons::CLOSE, tr("Close")).clicked();
            }
        });
    });
    match &r.failed {
        Some(e) => {
            let text = trf("Couldn't read audio from {{name}}.", &[("name", &file_name(&r.path))]);
            ui.label(RichText::new(text).color(ui::ink(ui, DANGER))).on_hover_text(e);
        }
        None => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(13.0));
                ui.label(RichText::new(tr("Reading file...")).color(c));
            });
        }
    }
    ui.add_space(12.0);
    gone
}

/// The line between two entries, from edge to edge of the card.
fn line(ui: &mut egui::Ui) {
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.left() - 16.0..=r.right() + 16.0, r.top(), Stroke::new(1.0, ui::p(ui).stroke));
}

/// The result, once there is one. A thread that died is an error.
fn ended<T>(r: Result<Result<T, String>, TryRecvError>) -> Option<Result<T, String>> {
    match r {
        Ok(r) => Some(r),
        Err(TryRecvError::Empty) => None,
        Err(_) => Some(Err(String::new())),
    }
}

/// Runs `f` on a thread; its result arrives on the receiver.
fn spawn<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> std::sync::mpsc::Receiver<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

/// The system "Open" dialog, several files at once, audio and video only.
#[cfg(windows)]
fn pick_files() -> Vec<PathBuf> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OPENFILENAMEW};

    let pattern = decode::EXTENSIONS.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";");
    let filter = format!("{} ({pattern})\0{pattern}\0", tr("Audio and video"));
    let filter: Vec<u16> = filter.encode_utf16().chain([0]).collect();
    let mut buf = vec![0u16; 32 * 1024];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return Vec::new();
    }
    // One file: "C:\dir\a.wav\0\0". Several: "C:\dir\0a.wav\0b.mp3\0\0".
    let parts: Vec<String> = buf.split(|&c| c == 0).take_while(|s| !s.is_empty()).map(String::from_utf16_lossy).collect();
    match parts.as_slice() {
        [] => Vec::new(),
        [one] => vec![PathBuf::from(one)],
        [dir, files @ ..] => files.iter().map(|f| PathBuf::from(dir).join(f)).collect(),
    }
}

/// macOS: AppleScript's chooser. Linux: zenity (GTK) or kdialog (KDE),
/// whichever is installed; hasty links neither toolkit.
#[cfg(unix)]
fn pick_files() -> Vec<PathBuf> {
    use std::process::Command;
    const NL: char = '\n';
    let title = tr("Audio and video");
    let lines = |c: &mut Command, sep: char| -> Option<Vec<PathBuf>> {
        let o = c.output().ok()?;
        o.status.success().then(|| {
            String::from_utf8_lossy(&o.stdout).trim_end().split(sep).filter(|s| !s.is_empty()).map(PathBuf::from).collect()
        })
    };
    #[cfg(target_os = "macos")]
    {
        let types = decode::EXTENSIONS.iter().map(|e| format!("\"{e}\"")).collect::<Vec<_>>().join(", ");
        let script = format!(
            "set fs to choose file of type {{{types}}} with multiple selections allowed
set out to \"\"
repeat with f in fs
set out to out & POSIX path of f & linefeed
end repeat
return out"
        );
        let _ = &title;
        return lines(Command::new("osascript").args(["-e", &script]), NL).unwrap_or_default();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let pattern = decode::EXTENSIONS.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(" ");
        if let Some(v) = lines(
            Command::new("zenity").args(["--file-selection", "--multiple", "--separator=\n", "--title", &title]).arg(format!("--file-filter={title} | {pattern}")),
            NL,
        ) {
            return v;
        }
        let home = std::env::var("HOME").unwrap_or_default();
        lines(
            Command::new("kdialog").args(["--getopenfilename", &home, &format!("{pattern}|{title}"), "--multiple", "--separate-output"]),
            NL,
        )
        .unwrap_or_default()
    }
}
