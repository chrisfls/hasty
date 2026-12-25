//! The last dictation that went wrong. It stays until one goes well or you
//! dismiss it, as in Handy: a line in the tray's menu, a mark on its icon and
//! a count in the panel's footer. The panel reads it from a file.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::config::Config;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    /// In English.
    pub title: String,
    /// What to do about it, translated.
    pub advice: String,
    /// What only the code that failed knows, such as an error's text.
    pub detail: String,
}

impl Notice {
    /// Whether nothing came out; otherwise the text came, but not as asked.
    pub fn is_error(&self) -> bool {
        self.title != "Pasted Without Post-Processing"
    }
}

/// The title of the notice, in the tray's process.
static KEPT: Mutex<Option<String>> = Mutex::new(None);

pub fn path() -> PathBuf {
    Config::dir().join("notice.json")
}

pub fn keep(n: Notice) {
    if let Err(e) = crate::util::write_whole(&path(), &serde_json::to_string(&n).unwrap_or_default()) {
        crate::log!("cannot keep the notice: {e}");
    }
    *KEPT.lock().unwrap() = Some(n.title);
    crate::tray::post(crate::tray::Main::Tray);
}

pub fn clear() {
    let _ = std::fs::remove_file(path());
    if KEPT.lock().unwrap().take().is_some() {
        crate::tray::post(crate::tray::Main::Tray);
    }
}

/// Clears what a model that loaded proves wrong.
pub fn model_loaded() {
    if title().is_some_and(|t| t == "Failed to Load Model" || t == "No Model Selected") {
        clear();
    }
}

pub fn title() -> Option<String> {
    KEPT.lock().unwrap().clone()
}

/// The notice, from any process.
pub fn read() -> Option<Notice> {
    serde_json::from_str(&std::fs::read_to_string(path()).ok()?).ok()
}
