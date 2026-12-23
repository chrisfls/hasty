//! Main thread: tray icon, hotkeys, overlay and the event loop.
//! The menu follows Handy's: version, copy last transcript, the model and
//! language submenus, unload, settings, update check and quit; while a take
//! is recording or transcribing it shows Cancel instead of the submenus.
//! The menu is built here as plain data; tray/win.rs and tray/mac.rs show it
//! with muda, tray/linux.rs as a StatusNotifierItem.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use crate::cli::Launch;
use crate::config::Config;
use crate::i18n::t;
use crate::worker::{self, Msg};
use crate::{catalog, history, hotkey, i18n, ipc, log, overlay, update, util};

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
    Menu(String),
    /// The settings panel captures a shortcut (true) or is done (false).
    Suspend(bool),
    Quit,
}

static MAIN_TX: OnceLock<Mutex<Sender<Main>>> = OnceLock::new();
static BUSY: AtomicBool = AtomicBool::new(false);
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

/// Called by the worker when a take starts or ends.
pub fn set_busy(busy: bool) {
    if BUSY.swap(busy, Ordering::Relaxed) != busy {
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

/// The icon as 32x32 RGBA: a pink disc with a white microphone.
pub fn icon_rgba(busy: bool) -> (Vec<u8>, u32) {
    // A pink disc with a white microphone, drawn at 32x32. During a take the
    // colours swap, so the tray shows it with the overlay off too.
    let (pink, white) = ([0xe0, 0x62, 0x9e], [255, 255, 255]);
    let (disc, mark) = if busy { (white, pink) } else { (pink, white) };
    let n = 32usize;
    let mut px = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5 - 16.0, y as f32 + 0.5 - 16.0);
            let d = (fx * fx + fy * fy).sqrt();
            let a = (15.5 - d).clamp(0.0, 1.0);
            let mic = (fx.abs() <= 4.0 && (-10.0..=3.0).contains(&fy) && (fy > -6.0 || fx * fx + (fy + 6.0).powi(2) <= 16.0))
                || (fx.abs() <= 1.2 && (3.0..=9.0).contains(&fy))
                || (fx.abs() <= 5.0 && (8.0..=9.5).contains(&fy));
            let c: [u8; 3] = if mic { mark } else { disc };
            let i = (y * n + x) * 4;
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], (a * 255.0) as u8]);
        }
    }
    (px, n as u32)
}

/// The main thread's state; the platform loop feeds it `Main` messages.
pub struct App {
    cfg: Config,
    tx: Sender<Msg>,
    no_tray: bool,
    tray: Option<platform::Tray>,
}

impl App {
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
        let busy = BUSY.load(Ordering::Relaxed);
        let (items, tip) = build_menu(&self.cfg, busy);
        if self.tray.is_none() {
            self.tray = platform::Tray::new(&items, &tip);
        }
        if let Some(t) = &mut self.tray {
            t.set(&items, &tip, busy);
        }
    }

    /// Acts on one message; false to quit.
    pub fn handle(&mut self, m: Main) -> bool {
        match m {
            Main::ConfigChanged => {
                if let Ok(c) = Config::load() {
                    if c.app.language != self.cfg.app.language {
                        i18n::init(&c.app.language);
                    }
                    self.cfg = c;
                }
                hotkey::sync_registered(BUSY.load(Ordering::Relaxed));
            }
            Main::Busy => hotkey::sync_registered(BUSY.load(Ordering::Relaxed)),
            Main::Menu(id) => {
                if id == "quit" {
                    return false;
                }
                if on_menu(&id, &self.tx) {
                    self.cfg = Config::load().unwrap_or_else(|_| self.cfg.clone());
                }
            }
            Main::Suspend(on) => {
                #[cfg(unix)]
                hotkey::set_suspended(on);
                let _ = on;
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

    let mut app = App { cfg, tx, no_tray: launch.no_tray, tray: None };
    app.sync_tray();
    let cfg = &app.cfg;

    // Start-up, as in Handy: the panel opens unless started hidden (the
    // setting counts only when there is a tray to live in), and on the
    // first run it opens the welcome.
    if !cfg.app.onboarded {
        // The welcome sets onboarded when you finish it; until then it
        // comes back at each start, as Handy's does.
        util::launch_settings_page("welcome");
    } else if !(launch.start_hidden || (cfg.app.start_hidden && app.want_tray())) {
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
    while !worker.is_finished() && t.elapsed() < std::time::Duration::from_secs(3) {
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
                let _ = tx.send(Msg::Reload(c));
                true
            }
            Err(e) => {
                log!("cannot save config: {e}");
                false
            }
        }
    };
    match id {
        "settings" => util::launch_settings(),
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
        "check_updates" => {
            overlay::notice("Checking for updates...");
            std::thread::spawn(|| match update::check() {
                Ok(Some(r)) => {
                    overlay::notice("Update available");
                    update::open_url(&r.url);
                }
                Ok(None) => overlay::notice("Up to date"),
                Err(e) => {
                    log!("update check failed: {e}");
                    overlay::notice("Update check failed");
                }
            });
        }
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

/// The menu for this config and state, and the tooltip.
fn build_menu(cfg: &Config, busy: bool) -> (Vec<Item>, String) {
    let version = format!("hasty v{}", env!("CARGO_PKG_VERSION"));
    let version_i = action("version", &version, false);
    let copy_i = action("copy_last", &t("Copy Last Transcript"), last_transcript().is_some());
    let tail = |m: &mut Vec<Item>| {
        m.push(Item::Separator);
        m.push(action("settings", &t("Settings..."), true));
        m.push(action("check_updates", &t("Check for Updates..."), cfg.app.update_checks));
        m.push(Item::Separator);
        m.push(action("quit", &t("Quit"), true));
    };
    if busy {
        let mut m = vec![version_i, Item::Separator, action("cancel", &t("Cancel"), true), Item::Separator, copy_i];
        tail(&mut m);
        return (m, version);
    }

    let entries = catalog::entries();
    let selected = entries.iter().find(|e| e.is_selected(&cfg.engine.model));
    let model_label = selected.map(|e| e.name.clone()).unwrap_or_else(|| t("Model"));
    let models = entries
        .iter()
        .filter(|e| e.installed())
        .map(|e| check(format!("model:{}", e.config_value()), &e.name, true, e.is_selected(&cfg.engine.model)))
        .collect();
    let mut m = vec![version_i, Item::Separator, copy_i, Item::Separator, Item::Sub { label: model_label, items: models }];
    if let Some(lang) = selected.and_then(|e| language_submenu(cfg, e)) {
        m.push(lang);
    }
    m.push(action("unload", &t("Unload Model"), true));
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
            match Config::load() {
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
