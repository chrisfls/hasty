//! Main thread: tray icon, keyboard hook, overlay and the message loop.
//! The menu follows Handy's: version, copy last transcript, the model and
//! language submenus, unload, settings, update check and quit; while a take
//! is recording or transcribing it shows Cancel instead of the submenus.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, SystemTime};

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostQuitMessage, PostThreadMessageW, TranslateMessage, MSG, WM_APP, WM_HOTKEY,
};

use crate::cli::Launch;
use crate::config::Config;
use crate::i18n::t;
use crate::langdetect::{self, ModelLanguages, Status};
use crate::worker::{self, Msg};
use crate::{catalog, history, hotkey, i18n, ipc, log, overlay, update, util};

const WM_CONFIG_CHANGED: u32 = WM_APP + 10;
const WM_MENU: u32 = WM_APP + 11;
const WM_BUSY: u32 = WM_APP + 12;

static MAIN_TID: AtomicU32 = AtomicU32::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
/// Whether hasty has a tray icon to live in; without one, closing the
/// settings panel quits, as in Handy.
static HAS_TRAY: AtomicBool = AtomicBool::new(true);

fn wake(msg: u32) {
    let tid = MAIN_TID.load(Ordering::Relaxed);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, msg, WPARAM(0), LPARAM(0));
        }
    }
}

/// Called by the worker when a take starts or ends.
pub fn set_busy(busy: bool) {
    if BUSY.swap(busy, Ordering::Relaxed) != busy {
        wake(WM_BUSY);
    }
}

/// The settings panel closed. Runs on the main thread (from the IPC window).
pub fn panel_closed() {
    if !HAS_TRAY.load(Ordering::Relaxed) {
        log!("settings closed with no tray icon; quitting");
        unsafe { PostQuitMessage(0) };
    }
}

fn icon() -> Icon {
    // A pink disc with a white microphone, drawn at 32x32.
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
            let c: [u8; 3] = if mic { [255, 255, 255] } else { [0xe0, 0x62, 0x9e] };
            let i = (y * n + x) * 4;
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], (a * 255.0) as u8]);
        }
    }
    Icon::from_rgba(px, n as u32, n as u32).unwrap()
}

pub fn run(cfg: Config, launch: Launch) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    MAIN_TID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    i18n::init(&cfg.app.language);
    util::set_log_level(if launch.debug { "debug" } else { &cfg.app.log_level });
    if launch.debug {
        util::force_debug();
    }
    if let Err(e) = hotkey::set_bindings(&cfg.hotkeys) {
        log!("hotkeys: {e}");
    }
    overlay::set_position(cfg.feedback.overlay_position == "bottom");
    overlay::create();

    let (tx, rx) = mpsc::channel::<Msg>();
    let wcfg = cfg.clone();
    std::thread::Builder::new().name("worker".into()).spawn(move || worker::run(wcfg, rx)).unwrap();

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

    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        PENDING.lock().unwrap().push(e.id.0);
        wake(WM_MENU);
    }));

    let mut cfg = cfg;
    let want_tray = |c: &Config| c.app.show_tray_icon && !launch.no_tray;
    let mut tray: Option<TrayIcon> = None;
    let sync_tray = |tray: &mut Option<TrayIcon>, c: &Config| {
        HAS_TRAY.store(want_tray(c), Ordering::Relaxed);
        if !want_tray(c) {
            *tray = None;
            return;
        }
        let (menu, tip) = build_menu(c, BUSY.load(Ordering::Relaxed));
        match tray {
            Some(t) => {
                t.set_menu(Some(Box::new(menu)));
                let _ = t.set_tooltip(Some(tip));
            }
            None => {
                *tray = TrayIconBuilder::new()
                    .with_icon(icon())
                    .with_tooltip(tip)
                    .with_menu(Box::new(menu))
                    .build()
                    .map_err(|e| log!("tray icon: {e}"))
                    .ok();
            }
        }
    };
    sync_tray(&mut tray, &cfg);

    // Start-up, as in Handy: the panel opens unless started hidden (the
    // setting counts only when there is a tray to live in), and on the
    // first run it opens on the models page.
    if !cfg.app.onboarded {
        util::launch_settings_page("model");
        let old = cfg.clone();
        cfg.app.onboarded = true;
        if let Err(e) = cfg.save_over(&old) {
            log!("cannot save config: {e}");
        }
    } else if !(launch.start_hidden || (cfg.app.start_hidden && want_tray(&cfg))) {
        util::launch_settings();
    }
    if update::just_updated() && cfg.app.show_whats_new {
        update::show_whats_new();
    }
    if cfg.app.update_checks {
        std::thread::spawn(|| match update::check() {
            Ok(Some(r)) => {
                log!("hasty {} is out: {}", r.version, r.url);
                overlay::notice("Update available");
            }
            Ok(None) => {}
            Err(e) => log!("update check failed: {e}"),
        });
    }
    if let Some(c) = launch.command {
        ipc::dispatch(c);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd.is_invalid() {
                match msg.message {
                    WM_CONFIG_CHANGED => {
                        if let Ok(c) = Config::load() {
                            if c.app.language != cfg.app.language {
                                i18n::init(&c.app.language);
                            }
                            cfg = c;
                        }
                        hotkey::sync_registered(BUSY.load(Ordering::Relaxed));
                        sync_tray(&mut tray, &cfg);
                    }
                    WM_BUSY => {
                        hotkey::sync_registered(BUSY.load(Ordering::Relaxed));
                        sync_tray(&mut tray, &cfg);
                    }
                    WM_HOTKEY => hotkey::on_hotkey(msg.wParam.0),
                    WM_MENU => {
                        let ids: Vec<String> = std::mem::take(&mut *PENDING.lock().unwrap());
                        for id in ids {
                            if on_menu(&id, &tx) {
                                cfg = Config::load().unwrap_or(cfg);
                            }
                        }
                        sync_tray(&mut tray, &cfg);
                    }
                    _ => {}
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

static PENDING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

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
            if let Some((_, text)) = history::entries().into_iter().next() {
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
        "quit" => unsafe { PostQuitMessage(0) },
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
fn build_menu(cfg: &Config, busy: bool) -> (Menu, String) {
    let version = format!("hasty v{}", env!("CARGO_PKG_VERSION"));
    let menu = Menu::new();
    let sep = PredefinedMenuItem::separator;
    let item = |id: &str, label: &str, enabled: bool| MenuItem::with_id(id, label, enabled, None);
    let version_i = item("version", &version, false);
    let copy_i = item("copy_last", &t("Copy Last Transcript"), !history::entries().is_empty());
    let settings_i = item("settings", &t("Settings..."), true);
    let updates_i = item("check_updates", &t("Check for Updates..."), cfg.app.update_checks);
    let quit_i = item("quit", &t("Quit"), true);
    if busy {
        let cancel_i = item("cancel", &t("Cancel"), true);
        let _ = menu.append_items(&[&version_i, &sep(), &cancel_i, &sep(), &copy_i, &sep(), &settings_i, &updates_i, &sep(), &quit_i]);
        return (menu, version);
    }

    let entries = catalog::entries();
    let installed: Vec<&catalog::Entry> = entries.iter().filter(|e| e.installed()).collect();
    let selected = entries.iter().find(|e| e.is_selected(&cfg.engine.model));
    let model_label = selected.map(|e| e.name.clone()).unwrap_or_else(|| t("Model"));
    let models = Submenu::with_id("models", model_label, true);
    for e in &installed {
        let on = e.is_selected(&cfg.engine.model);
        let _ = models.append(&CheckMenuItem::with_id(format!("model:{}", e.config_value()), &e.name, true, on, None));
    }
    let unload_i = item("unload", &t("Unload Model"), true);

    let _ = menu.append_items(&[&version_i, &sep(), &copy_i, &sep(), &models]);
    if let Some(lang) = selected.and_then(|e| language_submenu(cfg, e)) {
        let _ = menu.append(&lang);
    }
    let _ = menu.append(&unload_i);
    if !cfg.post_process.providers.is_empty() {
        let pp = Submenu::with_id("pp", t("Post Process"), true);
        let _ = pp.append(&CheckMenuItem::with_id("pp:", t("Off"), true, !cfg.post_process.enabled, None));
        for p in &cfg.post_process.providers {
            let on = cfg.post_process.enabled && p.name == cfg.post_process.provider;
            let _ = pp.append(&CheckMenuItem::with_id(format!("pp:{}", p.name), &p.name, true, on, None));
        }
        let _ = menu.append(&pp);
    }
    let _ = menu.append_items(&[&sep(), &settings_i, &updates_i, &sep(), &quit_i]);
    let tip = format!("{version} · {}", cfg.hotkeys.transcribe);
    (menu, tip)
}

/// Handy's language submenu: Auto, the spoken languages the model hears,
/// and the rest under "Other Languages". None when there is no choice.
fn language_submenu(cfg: &Config, e: &catalog::Entry) -> Option<Submenu> {
    if e.languages.len() < 2 {
        return None;
    }
    let tr = &cfg.transcription;
    let intent = if tr.language.is_empty() { "auto" } else { tr.language.as_str() };
    let m = ModelLanguages { languages: &e.languages, detects: e.caps.language_detection, streaming: e.caps.streaming };
    let ready = crate::engine::detector_path().is_some();
    let status = langdetect::status(intent, &tr.spoken_languages, &m, tr.language_detection == "always", &catalog::detector_labels(), ready);
    let id = |c: &str| langdetect::canonical(c).to_string();
    let (active, auto_ok) = match status {
        Status::Auto => ("auto".to_string(), true),
        Status::Selected(l) => (id(&l), true),
        Status::DetectorMissing { fallback: l } | Status::OneLanguage(l) | Status::NoMatch(l) | Status::Undetectable { language: l, .. } => (id(&l), false),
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
    let mut others: Vec<(String, String)> = codes.iter().filter(|c| !main.contains(c)).map(|c| (c.clone(), catalog::language_name(c))).collect();
    others.sort_by(|a, b| a.1.cmp(&b.1));
    if usize::from(auto_ok) + main.len() + others.len() < 2 {
        return None;
    }
    let label = if active == "auto" { t("Auto") } else { catalog::language_name(&active) };
    let sub = Submenu::with_id("language", format!("{} ({label})", t("Language")), true);
    let check = |code: &str, name: &str, enabled: bool| CheckMenuItem::with_id(format!("language:{code}"), name, enabled, active == code, None);
    let _ = sub.append(&check("auto", &t("Auto"), auto_ok));
    if !main.is_empty() {
        let _ = sub.append(&PredefinedMenuItem::separator());
        for c in &main {
            let _ = sub.append(&check(c, &catalog::language_name(c), true));
        }
    }
    if !others.is_empty() {
        let _ = sub.append(&PredefinedMenuItem::separator());
        let o = Submenu::with_id("language_others", t("Other Languages"), true);
        for (c, n) in &others {
            let _ = o.append(&check(c, n, true));
        }
        let _ = sub.append(&o);
    }
    Some(sub)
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
                    if let Err(e) = hotkey::set_bindings(&c.hotkeys) {
                        log!("hotkeys: {e}");
                    }
                    log!("config reloaded");
                    if tx.send(Msg::Reload(c)).is_err() {
                        return;
                    }
                    wake(WM_CONFIG_CHANGED);
                }
                Err(e) => log!("config not reloaded: {e}"),
            }
        }
    });
}
