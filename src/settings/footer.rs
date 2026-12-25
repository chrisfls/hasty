//! The line under every page, after Handy's: the model in use, what is
//! downloading or being transcribed, and hasty's version with its updates.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, vec2, Align, Margin, RichText};

use super::icons;
use super::ui::{self, tr, trf, Weight, ACCENT, DANGER, GOOD, WARNING};
use super::{App, Page};
use crate::catalog;
use crate::config::Config;
use crate::ipc::ModelState;
use crate::update::{self, Release};

const HEIGHT: f32 = 40.0;

/// Where the look for a newer hasty stands.
pub(super) enum Check {
    Idle,
    Running(Receiver<Result<Option<Release>, String>>),
    Done(Result<Option<Release>, String>),
    Installing { done: Receiver<Result<(), String>>, percent: Arc<AtomicU8>, exe: PathBuf },
}

/// A disc with an exclamation mark, as the pill has for a notice.
fn notice_mark(ui: &egui::Ui, at: egui::Pos2, r: f32, color: egui::Color32) {
    let ink = egui::Stroke::new(r * 0.25, ui::p(ui).nav);
    ui.painter().circle_filled(at, r, color);
    ui.painter().line_segment([at - vec2(0.0, r * 0.5), at + vec2(0.0, r * 0.08)], ink);
    ui.painter().circle_filled(at + vec2(0.0, r * 0.48), r * 0.15, ink.color);
}

impl App {
    pub(super) fn check_updates(&mut self) {
        if matches!(self.update, Check::Running(_) | Check::Installing { .. }) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(update::check());
        });
        self.update = Check::Running(rx);
    }

    /// Installs the release that was found, or opens its page when this copy
    /// cannot replace itself.
    fn install_update(&mut self) {
        let Check::Done(Ok(Some(_))) = &self.update else { return };
        let exe = std::env::current_exe().unwrap_or_default();
        let Check::Done(Ok(Some(r))) = std::mem::replace(&mut self.update, Check::Idle) else { return };
        if update::installed_in().is_none() {
            update::open_url(&r.url);
            self.update = Check::Done(Ok(Some(r)));
            return;
        }
        // On Windows the installer ends this process without a word.
        self.park_work();
        let (tx, done) = std::sync::mpsc::channel();
        let percent = Arc::new(AtomicU8::new(0));
        let shown = percent.clone();
        std::thread::spawn(move || {
            let _ = tx.send(update::install(&r, &|p| shown.store(p, Relaxed)));
        });
        self.update = Check::Installing { done, percent, exe };
    }

    pub(super) fn installing(&self) -> bool {
        matches!(self.update, Check::Installing { .. })
    }

    /// The update under way, for the panel's process to see it through.
    pub(super) fn take_install(&mut self) -> Option<(Receiver<Result<(), String>>, PathBuf)> {
        match std::mem::replace(&mut self.update, Check::Idle) {
            Check::Installing { done, exe, .. } => Some((done, exe)),
            other => {
                self.update = other;
                None
            }
        }
    }

    pub(super) fn pump_update(&mut self, ctx: &egui::Context) {
        match &self.update {
            Check::Running(rx) => match rx.try_recv() {
                Ok(r) => self.update = Check::Done(r),
                Err(_) => ctx.request_repaint_after(Duration::from_millis(200)),
            },
            Check::Installing { done, exe, .. } => match done.try_recv() {
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(200)),
                Ok(Ok(())) => {
                    self.relaunch = Some(exe.clone());
                    self.update = Check::Idle;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                r => {
                    let e = r.ok().and_then(Result::err).unwrap_or_default();
                    self.error = trf("Update failed: {{error}}", &[("error", &e)]);
                    self.update = Check::Done(Err(e));
                    self.resume_work();
                }
            },
            _ => {}
        }
    }

    /// The update's state, with what to press: in the footer, and with full
    /// buttons on the About page. Items go from the end of the line.
    pub(super) fn update_line(&mut self, ui: &mut egui::Ui, footer: bool) {
        let (mut check, mut install) = (false, false);
        let link = |ui: &mut egui::Ui, text: String, color| ui.add(egui::Button::new(RichText::new(text).size(12.5).medium().color(color)).frame(false)).on_hover_cursor(egui::CursorIcon::PointingHand);
        let quiet = |ui: &mut egui::Ui, text: String| {
            ui.label(RichText::new(text).size(if footer { 12.5 } else { 14.0 }).color(ui::weak(ui)));
            ui.add(egui::Spinner::new().size(13.0));
        };
        match &self.update {
            Check::Idle if footer => check = link(ui, tr("Check for updates"), ui::weak(ui)).clicked(),
            Check::Idle => check = ui.button(tr("Check for updates")).clicked(),
            Check::Running(_) => quiet(ui, tr("Checking for updates...")),
            Check::Installing { percent, .. } => quiet(ui, match percent.load(Relaxed) {
                100 => tr("Installing..."),
                p => trf("Downloading... {{progress}}%", &[("progress", &p.to_string())]),
            }),
            Check::Done(Ok(None)) if footer => check = link(ui, tr("Up to date"), ui::weak(ui)).on_hover_text(tr("Check for updates")).clicked(),
            Check::Done(Ok(None)) => {
                check = ui::icon_button(ui, icons::REFRESH, tr("Check for updates")).clicked();
                ui.label(RichText::new(format!("✔ {}", tr("Up to date"))).color(ui::ink(ui, GOOD)));
            }
            Check::Done(Ok(Some(r))) => {
                let b = if footer { link(ui, tr("Update available"), ui::ink(ui, ACCENT)) } else { ui::accent_button(ui, format!("{} v{}", tr("Update available"), r.version)) };
                let b = if Config::portable() {
                    b.on_hover_text(tr("Portable installs cannot be updated automatically. Download the latest version for your system from GitHub Releases and install it to the same folder — your Data/ folder (settings, models, recordings) is kept in place."))
                } else {
                    b.on_hover_text(format!("v{}", r.version))
                };
                install = b.clicked();
            }
            Check::Done(Err(e)) if footer => check = link(ui, tr("Check for updates"), ui::weak(ui)).on_hover_text(e.as_str()).clicked(),
            Check::Done(Err(e)) => {
                if ui.button(tr("Open GitHub Releases")).clicked() {
                    update::open_url(&update::releases_url());
                }
                check = ui::icon_button(ui, icons::REFRESH, tr("Check for updates")).clicked();
                ui.add(egui::Label::new(RichText::new(e).small().color(ui::ink(ui, DANGER))).truncate()).on_hover_text(e.as_str());
            }
        }
        if check {
            self.check_updates();
        }
        if install {
            self.install_update();
        }
    }

    /// The name of the model in use; None when there is none to use.
    pub(super) fn model_in_use(&mut self) -> Option<String> {
        self.catalog();
        let m = &self.cfg.engine.model;
        match self.catalog.iter().find(|e| e.is_selected(m)) {
            Some(e) => e.installed().then(|| e.name.clone()),
            None => (!m.is_empty() && self.cfg.model_path().exists()).then(|| ui::short_model(m)),
        }
    }

    /// What the models do right now, when it is more than being there.
    fn models_status(&self) -> Option<String> {
        let mut all = self.downloads.values();
        let d = all.next()?;
        Some(match (all.count(), d.status()) {
            (0, catalog::Status::Verifying) => tr("Verifying..."),
            (0, _) => trf("Downloading {{percentage}}%", &[("percentage", &d.percent().to_string())]),
            (n, _) => trf("Downloading {{count}} models...", &[("count", &(n + 1).to_string())]),
        })
    }

    pub(super) fn footer(&mut self, ui: &mut egui::Ui) {
        let pl = ui::p(ui);
        let frame = egui::Frame::new().fill(pl.nav).inner_margin(Margin::symmetric(14, 0));
        egui::Panel::bottom("footer").exact_size(HEIGHT).resizable(false).frame(frame).show(ui, |ui| self.footer_line(ui));
    }

    /// The last dictation that went wrong, as Handy's chip and its card.
    fn notice_chip(&mut self, ui: &mut egui::Ui) {
        let Some(n) = self.notice.clone() else { return };
        let (color, text) = if n.is_error() { (DANGER, "{{n}} error") } else { (WARNING, "{{n}} warning") };
        let text = trf(text, &[("n", "1")]);
        let font = egui::FontId::new(12.5, ui::medium());
        let galley = ui.painter().layout_no_wrap(text.clone(), font, ui::weak(ui));
        let (rect, chip) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, 28.0), egui::Sense::click());
        chip.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
        let (mark, at) = if ui::rtl() { (rect.right() - 7.0, rect.left()) } else { (rect.left() + 7.0, rect.left() + 20.0) };
        notice_mark(ui, egui::pos2(mark, rect.center().y), 6.0, color);
        ui.painter().galley(egui::pos2(at, rect.center().y - galley.size().y / 2.0), galley, ui::weak(ui));
        ui::focus_ring(ui, &chip, rect.shrink(2.0), 5.0);
        let chip = chip.on_hover_cursor(egui::CursorIcon::PointingHand);
        let mut close = false;
        egui::Popup::from_toggle_button_response(&chip)
            .align(egui::RectAlign::TOP_END)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(320.0);
                ui.with_layout(ui::trail(Align::Min), |ui| {
                    close = ui::icon_button(ui, icons::CLOSE, tr("Dismiss")).clicked();
                    ui::column(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.with_layout(ui::lead(Align::Center), |ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(14.0, 20.0), egui::Sense::hover());
                            notice_mark(ui, r.center(), 7.0, color);
                            ui.label(RichText::new(tr(&n.title)).medium());
                        });
                        for text in [&n.advice, &n.detail] {
                            if !text.is_empty() {
                                ui::wrapped(ui, RichText::new(crate::i18n::visual(text)).size(12.5).color(ui::weak(ui)), true);
                            }
                        }
                    });
                });
            });
        if close {
            self.notice = None;
            // Without a hasty to tell, there is only the file.
            if !crate::ipc::send(crate::ipc::Command::DismissNotice) {
                let _ = std::fs::remove_file(crate::notice::path());
            }
        }
    }

    pub(super) fn footer_line(&mut self, ui: &mut egui::Ui) {
        let model = self.model_in_use();
        let status = self.models_status();
        let job = self.hist.status();
        let row = vec2(ui.available_width(), HEIGHT);
        ui.allocate_ui_with_layout(row, ui::trail(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            self.notice_chip(ui);
            ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).size(12.5).color(ui::weak(ui)));
            ui.label(RichText::new("•").size(12.5).color(ui::weak(ui))); // no-tr
            self.update_line(ui, true);
            let rest = vec2(ui.available_width(), HEIGHT);
            ui.allocate_ui_with_layout(rest, ui::lead(Align::Center), |ui| {
                let ready = model.is_some();
                let (color, state) = match self.model_state {
                    _ if status.is_some() => (ACCENT, None),
                    _ if !ready => (DANGER, None),
                    Some(ModelState::Unloaded) => (ui::weak(ui), Some(tr("Model Unloaded"))),
                    Some(ModelState::Loading) => (WARNING, Some(tr("Loading..."))),
                    Some(ModelState::Loaded) => (GOOD, Some(tr("Model Ready"))),
                    None => (GOOD, None),
                };
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color);
                let shown = status.or(model).unwrap_or_else(|| tr("No Model - Download Required"));
                ui.spacing_mut().interact_size.y = 28.0;
                let r = ui::combo("footer-model").width(220.0).height(320.0).selected_text(RichText::new(&shown).size(12.5)).show_ui(ui, |ui| self.model_menu(ui));
                let mut name = format!("{}: {shown}", tr("Model")); // no-tr
                if let Some(s) = state {
                    name = format!("{name} ({s})"); // no-tr
                    r.response.clone().on_hover_text(s);
                }
                r.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &name));
                if let Some(text) = job {
                    let b = egui::Button::new(RichText::new(text).size(12.5).color(ui::weak(ui))).frame(false).truncate();
                    if ui.add(b).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.page = Page::History;
                    }
                }
            });
        });
    }

    /// The installed models, and the way to more.
    fn model_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(260.0);
        let mut pick = None;
        let installed: Vec<(String, String)> = self.catalog.iter().filter(|e| e.installed()).map(|e| (e.name.clone(), e.config_value())).collect();
        let own = self.custom.iter().map(|m| (ui::short_model(m), m.clone()));
        for (name, value) in installed.into_iter().chain(own) {
            let file = |m: &str| Path::new(m).file_name().map(|f| f.to_os_string());
            if ui.selectable_label(file(&self.cfg.engine.model) == file(&value), name).clicked() {
                pick = Some(value);
            }
        }
        if let Some(m) = pick {
            self.cfg.engine.model = m;
        }
        ui.separator();
        let count = self.catalog.iter().filter(|e| e.curated).count().to_string();
        if ui.selectable_label(false, trf("Show all {{count}} models", &[("count", &count)])).clicked() {
            self.page = Page::Models;
        }
    }
}
