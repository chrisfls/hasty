#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod catalog;
mod config;
mod custom_words;
mod engine;
mod history;
mod hotkey;
mod mute;
mod output;
mod overlay;
mod postprocess;
mod settings;
mod sound;
mod text;
mod tray;
mod util;
mod worker;

use config::Config;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("settings") {
        settings::run(args.get(1).map(String::as_str));
        return;
    }
    if !args.is_empty() {
        util::attach_console();
        std::process::exit(cli(&args));
    }
    if !util::single_instance() {
        // Already running (maybe with the tray icon hidden): open the settings.
        util::launch_settings();
        return;
    }
    let cfg = Config::load().unwrap_or_else(|e| {
        log!("config error: {e}; using defaults");
        Config::default()
    });
    log!("hasty {} starting", env!("CARGO_PKG_VERSION"));
    tray::run(cfg);
}

fn cli(args: &[String]) -> i32 {
    match args[0].as_str() {
        "models" => {
            for m in catalog::entries() {
                let mark = if m.installed() { "*" } else { " " };
                println!("{mark} {:<40} {:>9}  {}", m.id, catalog::human_size(m.size), m.name);
            }
            0
        }
        "download" if args.len() >= 2 => {
            let Some(m) = catalog::entries().into_iter().find(|m| m.id == args[1]) else {
                eprintln!("unknown model {}; see `hasty models`", args[1]);
                return 1;
            };
            let d = catalog::Download::start(&m);
            loop {
                std::thread::sleep(std::time::Duration::from_millis(500));
                match d.status() {
                    catalog::Status::Done => {
                        println!("saved {}", m.own_path().display());
                        return 0;
                    }
                    catalog::Status::Failed(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                    _ => eprint!("\r{} / {}   ", catalog::human_size(d.received()), catalog::human_size(m.size)),
                }
            }
        }
        "devices" => {
            engine::list_devices();
            0
        }
        "transcribe" if args.len() >= 2 => {
            let cfg = Config::load().unwrap_or_default();
            let pcm = match audio::read_wav(&args[1]) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            };
            let mut eng = engine::Engine::new();
            match eng.transcribe(&cfg, &pcm) {
                Ok(t) => {
                    let t = text::clean(&t, &cfg);
                    println!("{t}");
                    if args.iter().any(|a| a == "--post") {
                        println!("--- post-processed ---\n{}", postprocess::run(&cfg, &t));
                    }
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        _ => {
            eprintln!(
                "usage:\n  hasty                 run in the tray\n  hasty devices         list compute devices\n  hasty models          list the model catalog (* = on disk)\n  hasty download <id>   download a model from the catalog\n  hasty transcribe <wav> [--post]"
            );
            2
        }
    }
}
