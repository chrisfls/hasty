//! Main thread: tray icon, keyboard hook, overlay and the message loop.

use std::sync::mpsc::{self, Sender};
use std::time::{Duration, SystemTime};

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIconBuilder};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostQuitMessage, PostThreadMessageW, TranslateMessage, MSG, WM_APP,
};

use crate::config::Config;
use crate::worker::{self, Msg};
use crate::{history, hotkey, log, overlay, util};

const WM_CONFIG_CHANGED: u32 = WM_APP + 10;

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

pub fn run(cfg: Config) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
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

    let main_tid = unsafe { GetCurrentThreadId() };
    watch_config(tx.clone(), main_tid);

    // Menu.
    let menu = Menu::new();
    let copy_last = MenuItem::new("Copiar última transcrição", true, None);
    let pp = Submenu::new("Pós-processamento (Ctrl+Shift+Space)", true);
    let mut pp_items: Vec<(String, CheckMenuItem)> = Vec::new();
    let rebuild_pp = |pp: &Submenu, items: &mut Vec<(String, CheckMenuItem)>, cfg: &Config| {
        for (_, it) in items.drain(..) {
            let _ = pp.remove(&it);
        }
        let mut names = vec![String::new()];
        names.extend(cfg.post_process.tools.iter().map(|t| t.name.clone()));
        for name in names {
            let label = if name.is_empty() { "Desligado".to_string() } else { name.clone() };
            let it = CheckMenuItem::new(label, true, name == cfg.post_process.tool, None);
            let _ = pp.append(&it);
            items.push((name, it));
        }
    };
    rebuild_pp(&pp, &mut pp_items, &cfg);
    let unload = MenuItem::new("Descarregar modelo agora", true, None);
    let autostart = CheckMenuItem::new("Iniciar com o Windows", true, util::autostart_enabled(), None);
    let edit = MenuItem::new("Editar configurações…", true, None);
    let open_log = MenuItem::new("Abrir log", true, None);
    let quit = MenuItem::new("Sair", true, None);
    let _ = menu.append_items(&[
        &copy_last,
        &pp,
        &PredefinedMenuItem::separator(),
        &unload,
        &autostart,
        &edit,
        &open_log,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);

    let _tray = TrayIconBuilder::new()
        .with_icon(icon())
        .with_tooltip("lesto — Ctrl+Space para ditar")
        .with_menu(Box::new(menu))
        .build()
        .expect("tray icon");

    let (mtx, mrx) = mpsc::channel::<MenuEvent>();
    MenuEvent::set_event_handler(Some(move |e| {
        let _ = mtx.send(e);
        // Wake the loop below.
        unsafe {
            let _ = PostThreadMessageW(main_tid, WM_APP + 11, WPARAM(0), LPARAM(0));
        }
    }));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd.is_invalid() && msg.message == WM_CONFIG_CHANGED {
                if let Ok(c) = Config::load() {
                    rebuild_pp(&pp, &mut pp_items, &c);
                }
            }
            while let Ok(e) = mrx.try_recv() {
                let id = e.id;
                if id == *copy_last.id() {
                    if let Some((_, t)) = history::entries().into_iter().next() {
                        if let Ok(mut cb) = arboard::Clipboard::new() {
                            let _ = cb.set_text(t);
                        }
                    }
                } else if id == *unload.id() {
                    let _ = tx.send(Msg::UnloadNow);
                } else if id == *autostart.id() {
                    util::set_autostart(autostart.is_checked());
                } else if id == *edit.id() {
                    open(&Config::path());
                } else if id == *open_log.id() {
                    open(&util::log_path());
                } else if id == *quit.id() {
                    PostQuitMessage(0);
                } else if let Some((name, _)) = pp_items.iter().find(|(_, it)| *it.id() == id) {
                    if let Err(e) = Config::set("post_process", "tool", name) {
                        log!("cannot save config: {e}");
                    }
                    for (n, it) in &pp_items {
                        it.set_checked(n == name);
                    }
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn open(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer").arg(path).creation_flags(0x0800_0000).spawn();
}

/// Polls the config file's mtime; on change, reloads hotkeys, the worker and
/// the tray menu.
fn watch_config(tx: Sender<Msg>, main_tid: u32) {
    std::thread::spawn(move || {
        let mtime = || std::fs::metadata(Config::path()).and_then(|m| m.modified()).ok();
        let mut last: Option<SystemTime> = mtime();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let now = mtime();
            if now == last {
                continue;
            }
            last = now;
            match Config::load() {
                Ok(c) => {
                    if let Err(e) = hotkey::set_bindings(&c.hotkeys) {
                        log!("hotkeys: {e}");
                    }
                    log!("config reloaded");
                    if tx.send(Msg::Reload(c)).is_err() {
                        return;
                    }
                    unsafe {
                        let _ = PostThreadMessageW(main_tid, WM_CONFIG_CHANGED, WPARAM(0), LPARAM(0));
                    }
                }
                Err(e) => log!("config not reloaded: {e}"),
            }
        }
    });
}
