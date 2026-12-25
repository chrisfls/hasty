#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apple;
mod audio;
mod catalog;
mod chinese;
mod cli;
mod config;
mod custom_words;
mod decode;
mod engine;
mod from_handy;
mod history;
mod hotkey;
mod i18n;
mod ipc;
mod kbdiag;
mod langdetect;
mod mute;
mod notice;
mod output;
mod overlay;
#[cfg(any(windows, target_os = "macos"))]
mod paste_tx;
mod postprocess;
mod proxy;
mod remote;
mod secure_input;
mod settings;
mod sound;
mod text;
mod tray;
mod update;
mod util;
mod worker;

use config::Config;

fn main() {
    util::init_allocator();
    util::quiet_alsa();
    // `pkill -USR2 hasty` reaches every process of hasty, and only the tray,
    // which sets its own handler, acts on it.
    util::ignore_signals();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("settings") {
        let page = args.get(1).map(String::as_str);
        if let Some(p) = page.filter(|p| !settings::known_page(p)) {
            util::attach_console();
            eprintln!("hasty: unknown page '{p}'; pages: {}", settings::page_keys().join(" "));
            std::process::exit(2);
        }
        settings::run(page);
        return;
    }
    if args.first().map(String::as_str) == Some("engine") {
        std::process::exit(remote::serve(args.iter().any(|a| a == "--cpu")));
    }
    #[cfg(unix)]
    if args.first().map(String::as_str) == Some("overlay") {
        std::process::exit(overlay::child_main());
    }
    let Some(launch) = cli::Launch::parse(&args) else {
        util::attach_console();
        std::process::exit(cli::run(&args));
    };
    if ipc::running() {
        // Like Handy's second instance: hand the command over and leave.
        match launch.command {
            Some(c) => {
                ipc::send(c);
            }
            None => {
                ipc::send(ipc::Command::Settings);
            }
        }
        return;
    }
    if launch.command == Some(ipc::Command::Cancel) {
        // Nothing to cancel when hasty is not running.
        return;
    }
    if !util::single_instance() {
        // Starting up in another process right now.
        return;
    }
    Config::make_dir();
    let (cfg, wrong) = Config::load_what_reads();
    if let Some(e) = wrong {
        log!("config error: {e}; using what reads of it");
    }
    let chosen = cfg.engine.model.clone();
    let cfg = cfg.with_a_model();
    if cfg.engine.model != chosen {
        log!("{chosen} is gone; using {}", cfg.engine.model);
    }
    util::renew_autostart();
    log!("hasty {} starting", env!("CARGO_PKG_VERSION"));
    tray::run(cfg, launch);
}
