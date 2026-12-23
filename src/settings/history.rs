//! History: past transcripts with star, copy, play, re-transcribe and
//! delete; audio and video files to transcribe, picked or dropped, in a queue.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, vec2, Align, Color32, RichText};

use super::ui::{self, tr, trf, ACCENT, DANGER};
use super::{App, FileState, Job, QueuedFile};
use crate::{decode, history, util};

/// Transcripts longer than this fold behind "Show more".
const FOLD_CHARS: usize = 320;

fn friendly_time(t: &str) -> String {
    let (date, clock) = t.split_once(' ').unwrap_or((t, ""));
    let hm = clock.get(..5).unwrap_or(clock);
    if util::now_string().starts_with(date) {
        trf("Today, {{time}}", &[("time", hm)])
    } else {
        format!("{date}, {hm}")
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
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
            if !self.queue.iter().any(|q| q.path == p) {
                self.queue.push(QueuedFile { path: p, state: FileState::Waiting });
            }
        }
    }

    /// Runs the queue one job at a time, and collects the file picker.
    pub(super) fn pump_history(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.picker_rx {
            match rx.try_recv() {
                Ok(paths) => {
                    self.picker_rx = None;
                    self.enqueue(paths);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(150)),
                Err(_) => self.picker_rx = None,
            }
        }
        let result = match &self.job {
            Some((_, rx)) => match rx.try_recv() {
                Ok(r) => Some(r),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(200));
                    return;
                }
                Err(_) => Some(Err(tr("Transcription failed. Please try again."))),
            },
            None => None,
        };
        if let (Some(r), Some((job, _))) = (result, self.job.take()) {
            match (job, r) {
                (Job::File(p), Ok(text)) => {
                    history::push_file(&self.cfg.history, &text, &file_name(&p));
                    self.queue.retain(|q| q.path != p);
                }
                (Job::File(p), Err(e)) => {
                    if let Some(q) = self.queue.iter_mut().find(|q| q.path == p) {
                        q.state = FileState::Failed(e);
                    }
                }
                (Job::Entry(t), Ok(text)) => history::set_text(&t, &text),
                (Job::Entry(_), Err(e)) => self.error = trf("Transcription failed: {{error}}", &[("error", &e)]),
            }
            self.history = history::entries();
            self.starred = history::starred();
        }
        if let Some(q) = self.queue.iter_mut().find(|q| matches!(q.state, FileState::Waiting)) {
            q.state = FileState::Running;
            let path = q.path.clone();
            self.job = Some((Job::File(path.clone()), spawn(move || history::transcribe_file(&path, false))));
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    pub(super) fn page_history(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let picking = self.picker_rx.is_some();
            if ui.add_enabled(!picking, egui::Button::new(RichText::new(format!("📂 {}", tr("Transcribe File"))).color(Color32::WHITE).strong()).fill(ACCENT)).clicked() {
                self.picker_rx = Some(spawn(pick_files));
            }
            if ui.button(tr("Open Recordings Folder")).clicked() {
                let dir = history::recordings_dir();
                let _ = std::fs::create_dir_all(&dir);
                util::open_path(&dir);
            }
            if !self.history.is_empty() {
                ui.with_layout(ui::trail(Align::Center), |ui| {
                    if self.confirm_delete.as_deref() == Some("\u{0}history") {
                        if ui.add(egui::Button::new(RichText::new(tr("Clear")).color(Color32::WHITE)).fill(DANGER)).clicked() {
                            history::clear();
                            self.history = history::entries();
                            self.starred = history::starred();
                            self.confirm_delete = None;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            self.confirm_delete = None;
                        }
                        ui.label(RichText::new(tr("Delete every entry except saved ones?")).small().color(DANGER));
                    } else if ui::danger_button(ui, "Clear") {
                        self.confirm_delete = Some("\u{0}history".into());
                    }
                });
            }
        });
        ui.add_space(4.0);
        ui::note(ui, "Drop audio or video files on this window to transcribe them.");
        ui.add_space(10.0);

        self.queue_list(ui);

        if self.history.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("🕘").size(34.0).color(ui::weak(ui))); // no-tr
                ui.add_space(6.0);
                ui.label(RichText::new(tr("No transcriptions yet. Start recording to build your history!")).color(ui::weak(ui)));
            });
            return;
        }

        let busy_entry = match &self.job {
            Some((Job::Entry(t), _)) => Some(t.clone()),
            _ => None,
        };
        let entries: Vec<history::Entry> = self.history.clone();
        let mut act: Option<(&str, String)> = None;
        for entry in &entries {
            let (time, text) = (&entry.time, &entry.text);
            let starred = self.starred.contains(time);
            let rec = history::recording(time);
            let busy = busy_entry.as_deref() == Some(time);
            ui::panel_frame(ui).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(friendly_time(time)).small().strong().color(ui::weak(ui)));
                    if let Some(f) = &entry.file {
                        ui.label(RichText::new(format!("🎵 {f}")).small().color(ui::weak(ui))); // no-tr
                    }
                    ui.with_layout(ui::trail(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if ui::icon_button(ui, "🗑", tr("Delete entry")).clicked() { // no-tr
                            act = Some(("delete", time.clone()));
                        }
                        if let Some(r) = &rec {
                            if busy {
                                ui.add(egui::Spinner::new()).on_hover_text(tr("Transcribing..."));
                            } else if ui.add_enabled(self.job.is_none(), egui::Button::new(RichText::new("⟳").size(15.0)).frame(false).min_size(vec2(26.0, 26.0))).on_hover_text(tr("Re-transcribe")).clicked() { // no-tr
                                act = Some(("retry", time.clone()));
                            }
                            if ui::icon_button(ui, "▶", tr("Play")).clicked() { // no-tr
                                crate::sound::play_file(r, &self.cfg.audio.output_device);
                            }
                        }
                        if ui::icon_button(ui, "📋", tr("Copy transcription to clipboard")).clicked() { // no-tr
                            ui.ctx().copy_text(text.clone());
                        }
                        let (star, tip) = if starred { ("★", tr("Remove from saved")) } else { ("☆", tr("Save transcription")) }; // no-tr
                        let b = egui::Button::new(RichText::new(star).size(16.0).color(if starred { ACCENT } else { ui::weak(ui) })).frame(false).min_size(vec2(26.0, 26.0));
                        if ui.add(b).on_hover_text(tip).clicked() {
                            act = Some(("star", time.clone()));
                        }
                    });
                });
                let long = text.chars().count() > FOLD_CHARS;
                let open = self.expanded.contains(time);
                if text.trim().is_empty() {
                    ui.label(RichText::new(tr("Not transcribed. You can transcribe it using the retry icon.")).italics().color(ui::weak(ui)));
                } else if long && !open {
                    let cut: String = text.chars().take(FOLD_CHARS).collect();
                    ui::wrapped(ui, format!("{}…", cut.trim_end()), true);
                } else {
                    ui::wrapped(ui, text, true);
                }
                if long {
                    let label = if open { tr("Show less") } else { tr("Show more") };
                    if ui.add(egui::Button::new(RichText::new(label).small().color(ACCENT)).frame(false)).clicked() {
                        act = Some(("fold", time.clone()));
                    }
                }
            });
            ui.add_space(8.0);
        }
        match act {
            Some(("delete", t)) => {
                history::delete(&t);
                self.history = history::entries();
                self.starred = history::starred();
            }
            Some(("star", t)) => {
                let on = !self.starred.contains(&t);
                history::set_starred(&t, on);
                self.starred = history::starred();
            }
            Some(("fold", t)) => {
                if !self.expanded.remove(&t) {
                    self.expanded.insert(t);
                }
            }
            Some(("retry", t)) => {
                if let Some(e) = entries.into_iter().find(|e| e.time == t) {
                    let cfg = self.cfg.clone();
                    self.job = Some((Job::Entry(t), spawn(move || history::retry(&cfg, &e))));
                }
            }
            _ => {}
        }
    }

    fn queue_list(&mut self, ui: &mut egui::Ui) {
        if self.queue.is_empty() {
            return;
        }
        let mut retry = None;
        let mut remove = None;
        ui::panel_frame(ui).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, q) in self.queue.iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    ui.label("🎵"); // no-tr
                    ui::column(ui, |ui| {
                        ui.label(RichText::new(file_name(&q.path)).strong());
                        match &q.state {
                            FileState::Waiting => {
                                ui.label(RichText::new(tr("Waiting to transcribe")).small().color(ui::weak(ui)));
                            }
                            FileState::Running => {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(12.0));
                                    ui.label(RichText::new(tr("Transcribing...")).small().color(ui::weak(ui)));
                                });
                            }
                            FileState::Failed(e) => {
                                ui.label(RichText::new(tr("Transcription failed. Please try again.")).small().color(DANGER)).on_hover_text(e);
                            }
                        }
                    });
                    ui.with_layout(ui::trail(Align::Center), |ui| {
                        if !matches!(q.state, FileState::Running) && ui::icon_button(ui, "×", tr("Cancel transcription")).clicked() { // no-tr
                            remove = Some(i);
                        }
                        if matches!(q.state, FileState::Failed(_)) && ui::icon_button(ui, "⟳", tr("Re-transcribe")).clicked() { // no-tr
                            retry = Some(i);
                        }
                    });
                });
            }
        });
        ui.add_space(10.0);
        if let Some(i) = retry {
            self.queue[i].state = FileState::Waiting;
        }
        if let Some(i) = remove {
            self.queue.remove(i);
        }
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
