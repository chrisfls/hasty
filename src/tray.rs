//! Main thread: tray icon, hotkeys, overlay and the event loop.
//! The menu follows Handy's: version, copy last transcript, the model and
//! language submenus, unload, settings, update check and quit; while a take
//! is recording or transcribing it shows Cancel instead of the submenus.
//! The menu is built here as plain data; tray/win.rs and tray/mac.rs show it
//! with muda, tray/linux.rs as a StatusNotifierItem.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use crate::cli::Launch;
use crate::config::Config;
use crate::i18n::t;
use crate::overlay::raster::Canvas;
use crate::overlay::view::{Rgb, Shape};
use crate::settings::short_model;
use crate::worker::{self, Msg};
use crate::{catalog, history, hotkey, i18n, ipc, log, notice, overlay, update, util};

#[cfg(any(windows, target_os = "macos"))]
mod muda_menu;
#[cfg(windows)]
#[path = "tray/win.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "tray/mac.rs"]
mod platform;
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "tray/linux.rs"]
mod platform;

/// What the main thread acts on.
pub enum Main {
    ConfigChanged,
    Busy,
    /// Something else that the tray shows changed.
    Tray,
    Menu(String),
    /// The settings panel captures a shortcut (true) or is done (false).
    Suspend(bool),
    Quit,
}

static MAIN_TX: OnceLock<Mutex<Sender<Main>>> = OnceLock::new();
static DOING: AtomicU8 = AtomicU8::new(0);
/// Whether hasty has a tray icon to live in; without one, closing the
/// settings panel quits, as in Handy.
static HAS_TRAY: AtomicBool = AtomicBool::new(true);

/// Hands `m` to the main thread from any thread.
pub fn post(m: Main) {
    if let Some(tx) = MAIN_TX.get() {
        let _ = tx.lock().unwrap().send(m);
        platform::wake();
    }
}

/// What hasty is doing, which the icon shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Doing {
    Nothing = 0,
    Recording = 1,
    Transcribing = 2,
    /// Nothing, while something waits for you: the last dictation failed, or
    /// macOS keeps some shortcuts from hasty.
    Trouble = 3,
}

fn doing() -> Doing {
    match DOING.load(Ordering::Relaxed) {
        1 => Doing::Recording,
        2 => Doing::Transcribing,
        _ => Doing::Nothing,
    }
}

fn busy() -> bool {
    doing() != Doing::Nothing
}

fn recording() -> bool {
    doing() == Doing::Recording
}

/// Called by the worker when a take starts, moves on or ends.
pub fn set_doing(d: Doing) {
    if DOING.swap(d as u8, Ordering::Relaxed) != d as u8 {
        post(Main::Busy);
    }
}

pub fn quit() {
    post(Main::Quit);
}

/// The settings panel closed.
pub fn panel_closed() {
    if !HAS_TRAY.load(Ordering::Relaxed) {
        log!("settings closed with no tray icon; quitting");
        quit();
    }
}

/// One menu entry, shown by the platform's tray.
pub enum Item {
    Action { id: String, label: String, enabled: bool },
    Check { id: String, label: String, enabled: bool, checked: bool },
    Separator,
    Sub { label: String, items: Vec<Item> },
}

fn action(id: &str, label: &str, enabled: bool) -> Item {
    Item::Action { id: id.into(), label: label.into(), enabled }
}

fn check(id: String, label: &str, enabled: bool, checked: bool) -> Item {
    Item::Check { id, label: label.into(), enabled, checked }
}

/// The icon as RGBA: a microphone at rest, the level while recording, and
/// dots while transcribing, each on a disc of its own colour.
pub fn icon_rgba(doing: Doing) -> (Vec<u8>, u32) {
    const WHITE: Rgb = [255, 255, 255];
    let disc = |c| Shape::Disc { x: 16.0, y: 16.0, r: 15.5, c };
    let bar = |x: f32, h: f32| Shape::Bar { x: x - 1.5, y: 16.0 - h / 2.0, w: 3.0, h, r: 1.5, c: WHITE };
    let dot = |x| Shape::Disc { x, y: 16.0, r: 2.7, c: WHITE };
    let rest = || {
        vec![
            disc([0xe0, 0x62, 0x9e]),
            Shape::Bar { x: 12.0, y: 6.0, w: 8.0, h: 13.0, r: 4.0, c: WHITE },
            Shape::Line { a: (16.0, 19.0), b: (16.0, 25.0), w: 2.4, c: WHITE },
            Shape::Line { a: (12.0, 25.0), b: (20.0, 25.0), w: 2.0, c: WHITE },
        ]
    };
    let mut shapes = match doing {
        Doing::Nothing | Doing::Trouble => rest(),
        Doing::Recording => vec![disc([0xe0, 0x30, 0x38]), bar(6.5, 5.0), bar(11.25, 11.0), bar(16.0, 18.0), bar(20.75, 11.0), bar(25.5, 5.0)],
        Doing::Transcribing => vec![disc([0x7c, 0x4d, 0xc4]), dot(8.5), dot(16.0), dot(23.5)],
    };
    if doing == Doing::Trouble {
        const INK: Rgb = [0x20, 0x18, 0x00];
        shapes.extend([
            Shape::Disc { x: 24.5, y: 24.5, r: 7.5, c: [0xf5, 0xa6, 0x23] },
            Shape::Line { a: (24.5, 20.5), b: (24.5, 25.0), w: 2.2, c: INK },
            Shape::Disc { x: 24.5, y: 28.2, r: 1.3, c: INK },
        ]);
    }
    let mut c = Canvas::new(64, 64, 2.0);
    shapes.iter().for_each(|s| c.draw(s));
    (c.px, 64)
}

/// The main thread's state; the platform loop feeds it `Main` messages.
pub struct App {
    cfg: Config,
    tx: Sender<Msg>,
    no_tray: bool,
    tray: Option<platform::Tray>,
    /// macOS keeps some shortcuts from hasty.
    blocked: bool,
    #[cfg(target_os = "macos")]
    secure: crate::secure_input::Watch,
    #[cfg(target_os = "macos")]
    looked: std::time::Instant,
}

impl App {
    /// Looks once a second whether Secure Input hides shortcuts.
    #[cfg(target_os = "macos")]
    pub fn tick(&mut self) {
        if self.looked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.looked = std::time::Instant::now();
        self.secure.look();
        let hidden = self.secure.lasts() && hotkey::quiet_under_secure_input(&self.cfg) > 0;
        hotkey::stand_in(hidden, recording());
        if hidden != self.blocked {
            self.blocked = hidden;
            if let (true, Some(name)) = (hidden, &self.secure.holder) {
                log!("Secure Input may come from {name}");
            }
            self.sync_tray();
        }
    }

    fn want_tray(&self) -> bool {
        self.cfg.app.show_tray_icon && !self.no_tray
    }

    fn sync_tray(&mut self) {
        let want = self.want_tray();
        HAS_TRAY.store(want, Ordering::Relaxed);
        if !want {
            self.tray = None;
            return;
        }
        let (items, tip) = build_menu(&self.cfg, busy(), self.blocked);
        let trouble = self.blocked || notice::title().is_some();
        let shown = if trouble && !busy() { Doing::Trouble } else { doing() };
        if self.tray.is_none() {
            self.tray = platform::Tray::new(&items, &tip);
        }
        if let Some(t) = &mut self.tray {
            t.set(&items, &tip, shown);
        }
    }

    /// Acts on one message; false to quit.
    pub fn handle(&mut self, m: Main) -> bool {
        match m {
            Main::ConfigChanged => {
                if let Ok(c) = Config::load().map(Config::with_a_model) {
                    if c.app.language != self.cfg.app.language {
                        i18n::init(&c.app.language);
                    }
                    self.cfg = c;
                }
                hotkey::sync_registered(recording());
            }
            Main::Busy => {
                #[cfg(target_os = "macos")]
                crate::output::mac::read_layout();
                hotkey::sync_registered(recording());
            }
            Main::Tray => {}
            Main::Menu(id) => {
                if id == "quit" {
                    return false;
                }
                if on_menu(&id, &self.tx) {
                    self.cfg = Config::load().map(Config::with_a_model).unwrap_or_else(|_| self.cfg.clone());
                }
            }
            Main::Suspend(on) => {
                hotkey::set_suspended(on);
                return true;
            }
            Main::Quit => return false,
        }
        self.sync_tray();
        true
    }
}

pub fn run(cfg: Config, launch: Launch) {
    platform::init();
    i18n::init(&cfg.app.language);
    util::set_log_level(if launch.debug { "debug" } else { &cfg.app.log_level });
    if launch.debug {
        util::force_debug();
    }
    hotkey::set_bindings(&cfg);
    overlay::set_position(cfg.feedback.overlay_position == "bottom");
    overlay::create();

    let (mtx, mrx) = mpsc::channel::<Main>();
    let _ = MAIN_TX.set(Mutex::new(mtx));

    // Of the last hasty.
    notice::clear();
    // Of a hasty that crashed; there is no other one now.
    history::settle();
    let (tx, rx) = mpsc::channel::<Msg>();
    let (wcfg, back) = (cfg.clone(), tx.clone());
    let worker = std::thread::Builder::new().name("worker".into()).spawn(move || worker::run(wcfg, back, rx)).unwrap();
    let stop_tx = tx.clone();

    let (ktx, krx) = mpsc::channel();
    let fwd = tx.clone();
    std::thread::spawn(move || {
        for k in krx {
            if fwd.send(Msg::Key(k)).is_err() {
                return;
            }
        }
    });
    hotkey::install(ktx);
    hotkey::sync_registered(false);
    ipc::listen(tx.clone());
    watch_config(tx.clone());

    let mut app = App {
        cfg,
        tx,
        no_tray: launch.no_tray,
        tray: None,
        blocked: false,
        #[cfg(target_os = "macos")]
        secure: Default::default(),
        #[cfg(target_os = "macos")]
        looked: std::time::Instant::now(),
    };
    app.sync_tray();
    let cfg = &app.cfg;

    // Start-up, as in Handy: the panel opens unless started hidden (the
    // setting counts only when there is a tray to live in), and on the
    // first run it opens the welcome.
    if !cfg.app.onboarded {
        // The welcome sets onboarded when you finish it; until then it
        // comes back at each start, as Handy's does.
        util::launch_settings_page("welcome");
    } else if !(launch.start_hidden || (cfg.app.start_hidden && app.want_tray())) || !(util::microphone_allowed() && util::accessibility_allowed()) {
        // Also when the system withdrew a permission, as Handy does.
        util::launch_settings();
    }
    if update::just_updated() && cfg.app.show_whats_new {
        update::show_whats_new();
    }
    if cfg.app.update_checks {
        std::thread::spawn(|| loop {
            match update::check() {
                Ok(Some(r)) => {
                    log!("hasty {} is out: {}", r.version, r.url);
                    overlay::notice("Update available");
                }
                Ok(None) => {}
                Err(e) => log!("update check failed: {e}"),
            }
            std::thread::sleep(Duration::from_secs(24 * 3600));
            if !Config::load().is_ok_and(|c| c.app.update_checks) {
                return;
            }
        });
    }
    if let Some(c) = launch.command {
        ipc::dispatch(c);
    }
    platform::run_loop(app, mrx);
    overlay::shutdown();
    worker::stop(&stop_tx);
    let t = std::time::Instant::now();
    while !worker.is_finished() && t.elapsed() < worker::LAST_PASTE + std::time::Duration::from_secs(1) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Drains the pending messages; false to quit. Linux handles them one by one.
#[cfg(not(target_os = "linux"))]
pub fn drain(app: &mut App, rx: &mpsc::Receiver<Main>) -> bool {
    while let Ok(m) = rx.try_recv() {
        if !app.handle(m) {
            return false;
        }
    }
    true
}

/// The newest dictation with text, as Handy's menu copies it.
fn last_transcript() -> Option<String> {
    history::entries().into_iter().find(|e| e.file.is_none() && !e.text.is_empty()).map(|e| e.text)
}

/// Handles a menu click; true when it changed the config.
fn on_menu(id: &str, tx: &Sender<Msg>) -> bool {
    let edit = |f: &dyn Fn(&mut Config)| -> bool {
        let Ok(old) = Config::load() else { return false };
        let mut c = old.clone();
        f(&mut c);
        match c.save_over(&old) {
            Ok(()) => {
                let _ = tx.send(Msg::Reload(c.with_a_model()));
                true
            }
            Err(e) => {
                log!("cannot save config: {e}");
                false
            }
        }
    };
    match id {
        "settings" | "secure_input" | "notice" => util::launch_settings(),
        "copy_last" => {
            if let Some(text) = last_transcript() {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(text);
                }
            }
        }
        "cancel" => ipc::dispatch(ipc::Command::Cancel),
        "unload" => {
            let _ = tx.send(Msg::UnloadNow);
        }
        "check_updates" => util::launch_settings_page(crate::settings::UPDATE),
        _ => {
            if let Some(m) = id.strip_prefix("model:") {
                let m = m.to_string();
                return edit(&move |c| c.engine.model = m.clone());
            }
            if let Some(l) = id.strip_prefix("language:") {
                let l = l.to_string();
                return edit(&move |c| c.transcription.language = l.clone());
            }
            if let Some(p) = id.strip_prefix("pp:") {
                let p = p.to_string();
                return edit(&move |c| {
                    c.post_process.enabled = !p.is_empty();
                    if !p.is_empty() {
                        c.post_process.provider = p.clone();
                    }
                });
            }
        }
    }
    false
}

/// The menu for this config and state, and the tooltip. `blocked` says that
/// macOS keeps some shortcuts from hasty.
fn build_menu(cfg: &Config, busy: bool, blocked: bool) -> (Vec<Item>, String) {
    let version = format!("hasty v{}", env!("CARGO_PKG_VERSION"));
    let version_i = action("version", &version, false);
    let mut head = vec![version_i, Item::Separator];
    if blocked {
        head.extend([action("secure_input", &t("⚠ Shortcuts blocked by Secure Input"), true), Item::Separator]);
    }
    // The panel's footer has the details.
    if let Some(title) = notice::title() {
        head.extend([action("notice", &t(&title), true), Item::Separator]);
    }
    let copy_i = action("copy_last", &t("Copy Last Transcript"), last_transcript().is_some());
    let tail = |m: &mut Vec<Item>| {
        m.push(Item::Separator);
        m.push(action("settings", &t("Settings..."), true));
        m.push(action("check_updates", &t("Check for Updates..."), cfg.app.update_checks));
        m.push(Item::Separator);
        m.push(action("quit", &t("Quit"), true));
    };
    if busy {
        let mut m = head;
        m.extend([action("cancel", &t("Cancel"), true), Item::Separator, copy_i]);
        tail(&mut m);
        return (m, version);
    }

    let entries = catalog::entries();
    let selected = entries.iter().find(|e| e.is_selected(&cfg.engine.model));
    // Your own models, from the models folder.
    let own = catalog::own_models(&entries);
    let file = |m: &str| m.rsplit(['/', '\\']).next().map(String::from);
    let own_selected = own.iter().find(|m| selected.is_none() && file(m) == file(&cfg.engine.model));
    let model_label = selected.map(|e| e.name.clone()).or(own_selected.map(|m| short_model(m))).unwrap_or_else(|| t("Model"));
    let models = entries
        .iter()
        .filter(|e| e.installed())
        .map(|e| check(format!("model:{}", e.config_value()), &e.name, true, e.is_selected(&cfg.engine.model)))
        .chain(own.iter().map(|m| check(format!("model:{m}"), &short_model(m), true, own_selected == Some(m))))
        .collect();
    let mut m = head;
    m.extend([copy_i, Item::Separator, Item::Sub { label: model_label, items: models }]);
    if let Some(lang) = selected.and_then(|e| language_submenu(cfg, e)) {
        m.push(lang);
    }
    m.push(action("unload", &t("Unload Model"), crate::remote::any_loaded()));
    if !cfg.post_process.providers.is_empty() {
        let mut pp = vec![check("pp:".into(), &t("Off"), true, !cfg.post_process.enabled)];
        for p in &cfg.post_process.providers {
            let on = cfg.post_process.enabled && p.name == cfg.post_process.provider;
            pp.push(check(format!("pp:{}", p.name), &p.name, true, on));
        }
        m.push(Item::Sub { label: t("Post Process"), items: pp });
    }
    tail(&mut m);
    let tip = format!("{version} · {}", cfg.hotkeys.transcribe);
    (m, tip)
}

/// Handy's language submenu: Auto, the spoken languages the model hears,
/// and the rest under "Other Languages". None when there is no choice.
fn language_submenu(cfg: &Config, e: &catalog::Entry) -> Option<Item> {
    if e.languages.len() < 2 {
        return None;
    }
    let catalog::LanguageMenu { active, auto_ok, main, others, .. } = catalog::language_menu(&cfg.transcription, e);
    if usize::from(auto_ok) + main.len() + others.len() < 2 {
        return None;
    }
    let label = if active == "auto" { t("Auto") } else { catalog::language_name(&active) };
    let lang = |code: &str, name: &str, enabled: bool| check(format!("language:{code}"), name, enabled, active == code);
    let mut items = vec![lang("auto", &t("Auto"), auto_ok)];
    if !main.is_empty() {
        items.push(Item::Separator);
        for c in &main {
            items.push(lang(c, &catalog::language_name(c), true));
        }
    }
    if !others.is_empty() {
        items.push(Item::Separator);
        let o = others.iter().map(|(c, n)| lang(c, n, true)).collect();
        items.push(Item::Sub { label: t("Other Languages"), items: o });
    }
    Some(Item::Sub { label: format!("{} ({label})", t("Language")), items })
}

/// Polls the config file's mtime; on change, reloads hotkeys, the worker and
/// the tray menu.
fn watch_config(tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let mtime = || std::fs::metadata(Config::path()).and_then(|m| m.modified()).ok();
        let mut last: Option<SystemTime> = mtime();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = mtime();
            if now == last {
                continue;
            }
            last = now;
            match Config::load().map(Config::with_a_model) {
                Ok(c) => {
                    util::set_log_level(&c.app.log_level);
                    hotkey::set_bindings(&c);
                    log!("config reloaded");
                    if tx.send(Msg::Reload(c)).is_err() {
                        return;
                    }
                    post(Main::ConfigChanged);
                }
                Err(e) => log!("config not reloaded: {e}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each state has an icon of its own. HASTY_ICON_SHOTS names a folder to
    /// keep them in, as raw RGBA.
    #[test]
    fn icons_differ_by_state() {
        let all = [Doing::Nothing, Doing::Recording, Doing::Transcribing, Doing::Trouble].map(icon_rgba);
        for (i, (px, n)) in all.iter().enumerate() {
            assert_eq!(px.len(), (n * n * 4) as usize);
            assert_eq!(px[3], 0, "clear corners");
            assert!(all[..i].iter().all(|o| o.0 != *px));
            if let Some(dir) = std::env::var_os("HASTY_ICON_SHOTS") {
                std::fs::write(std::path::Path::new(&dir).join(format!("tray-{i}.rgba")), px).unwrap();
            }
        }
    }
}
