//! Linux and macOS: the paste chord and typing go through enigo (XTest on
//! X11, CGEvent on macOS). On Linux the same command-line tools Handy uses
//! come first, in Handy's order, since enigo cannot reach Wayland apps:
//! wtype (not on KDE or GNOME), kwtype (KDE), dotool, ydotool, and xdotool on
//! X11. A tool that is installed but fails hands over to the next one.

use std::sync::Mutex;

use enigo::{Direction, Enigo, Key, Keyboard, Settings};


static ENIGO: Mutex<Option<Enigo>> = Mutex::new(None);

fn with_enigo(f: impl FnOnce(&mut Enigo) -> enigo::InputResult<()>) -> Result<(), String> {
    let mut g = ENIGO.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        // macOS: no permission prompt from here; hasty explains it itself.
        let s = Settings { open_prompt_to_get_permissions: false, ..Default::default() };
        *g = Some(Enigo::new(&s).map_err(|e| format!("input: {e}"))?);
    }
    f(g.as_mut().unwrap()).map_err(|e| format!("input: {e}"))
}

fn chord(mods: &[Key], k: Key) -> Result<(), String> {
    with_enigo(|e| {
        for &m in mods {
            e.key(m, Direction::Press)?;
        }
        let r = e.key(k, Direction::Click);
        if !mods.is_empty() {
            // As Handy: some apps look at the modifier only a moment later.
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for &m in mods.iter().rev() {
            e.key(m, Direction::Release)?;
        }
        r
    })
}

/// The V key. On macOS a key code, since enigo looks Unicode keys up through
/// APIs that want the main thread.
fn v() -> Key {
    #[cfg(target_os = "macos")]
    return Key::Other(super::mac::v_key());
    #[cfg(not(target_os = "macos"))]
    Key::Unicode('v')
}

/// Ctrl on Linux, Cmd on macOS: the shortcut modifier.
#[cfg(target_os = "macos")]
const PRIMARY_MOD: Key = Key::Meta;
#[cfg(not(target_os = "macos"))]
const PRIMARY_MOD: Key = Key::Control;

pub fn paste_chord(method: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if linux::paste_chord(method) {
        return Ok(());
    }
    match method {
        #[cfg(target_os = "linux")]
        "shift_insert" => chord(&[Key::Shift], Key::Insert),
        "ctrl_shift_v" => chord(&[PRIMARY_MOD, Key::Shift], v()),
        _ => chord(&[PRIMARY_MOD], v()),
    }
}

pub fn submit_key(key: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if linux::submit_key(key) {
        return Ok(());
    }
    match key {
        "ctrl_enter" => chord(&[Key::Control], Key::Return),
        "shift_enter" => chord(&[Key::Shift], Key::Return),
        // Cmd+Enter on macOS, Super+Enter elsewhere.
        "super_enter" => chord(&[Key::Meta], Key::Return),
        _ => chord(&[], Key::Return),
    }
}

pub fn type_text(text: &str, tool: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if linux::type_text(text, tool)? {
        return Ok(());
    }
    let _ = tool;
    with_enigo(|e| e.text(text))
}

/// Synthetic keys go out on their own event stream on both systems, so held
/// modifiers matter less than on Windows; a short pause lets the hotkey's
/// own release land first.
pub fn wait_for_modifiers() {
    std::thread::sleep(std::time::Duration::from_millis(50));
}

/// Only Windows drops input into elevated apps.
pub fn target_is_elevated() -> bool {
    false
}

/// Runs a tool and turns a failure into its message.
#[cfg(target_os = "linux")]
fn run(mut c: std::process::Command, name: &str) -> Result<(), String> {
    let out = c.stdin(std::process::Stdio::null()).output().map_err(|e| format!("{name}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    // ydotool prints its errors on stdout.
    let msg = [String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout)]
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Err(format!("{name} failed ({}): {msg}", out.status))
}

#[cfg(target_os = "linux")]
fn which(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{run, which};
    use crate::log;
    use std::process::{Command, Stdio};
    use std::io::Write;

    pub fn wayland() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
    }

    fn desktop(name: &str) -> bool {
        std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|v| v.to_uppercase().contains(name))
    }

    /// wtype needs the virtual-keyboard protocol, which KDE and GNOME lack.
    fn wtype_ok() -> bool {
        !desktop("KDE") && !desktop("GNOME") && which("wtype")
    }

    /// ydotool finds ydotoold's socket by itself only when YDOTOOL_SOCKET is
    /// set; distros put it in different places.
    fn ydotool() -> Command {
        use std::os::unix::fs::MetadataExt;
        let mut c = Command::new("ydotool");
        if std::env::var_os("YDOTOOL_SOCKET").is_none_or(|v| v.is_empty()) {
            let rt = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
            let uid = unsafe { libc::getuid() };
            // Only sockets owned by root or by us: /tmp is world-writable.
            if let Some(s) = [format!("{rt}/.ydotool_socket"), "/tmp/.ydotool_socket".into(), "/run/ydotoold/socket".into()]
                .into_iter()
                .find(|p| std::fs::metadata(p).is_ok_and(|m| m.uid() == 0 || m.uid() == uid))
            {
                c.env("YDOTOOL_SOCKET", s);
            }
        }
        c
    }

    /// Older ydotool takes "ctrl+v"; current ydotool takes raw key codes.
    fn ydotool_symbolic() -> bool {
        static SYMBOLIC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *SYMBOLIC.get_or_init(|| {
            let out = ydotool().args(["key", "--help"]).stdin(Stdio::null()).output();
            let help = out
                .map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).to_lowercase())
                .unwrap_or_default();
            help.contains("separated by plus (+)") && !help.contains("<keycode>:<pressed>")
        })
    }

    fn dotool(script: &str) -> Result<(), String> {
        let mut child = Command::new("dotool")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("dotool: {e}"))?;
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(script.as_bytes()).map_err(|e| format!("dotool: {e}"))?;
        }
        let out = child.wait_with_output().map_err(|e| format!("dotool: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("dotool failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    /// Tries each tool for a key chord. `keys` is (wtype args, dotool and
    /// xdotool spelling, ydotool raw codes).
    fn send_keys(wtype: &[&str], combo: &str, raw: &[&str]) -> bool {
        let mut tools: Vec<(&str, Box<dyn Fn() -> Result<(), String>>)> = Vec::new();
        if wayland() {
            if wtype_ok() {
                let a: Vec<String> = wtype.iter().map(|s| s.to_string()).collect();
                tools.push(("wtype", Box::new(move || {
                    let mut c = Command::new("wtype");
                    c.args(&a);
                    run(c, "wtype")
                })));
            }
            if which("dotool") {
                let s = format!("key {combo}\n");
                tools.push(("dotool", Box::new(move || dotool(&s))));
            }
        } else if which("xdotool") {
            let k = combo.to_string();
            tools.push(("xdotool", Box::new(move || {
                let mut c = Command::new("xdotool");
                c.args(["key", "--clearmodifiers", &k]);
                run(c, "xdotool")
            })));
        }
        if which("ydotool") {
            let combo = combo.to_string();
            let raw: Vec<String> = raw.iter().map(|s| s.to_string()).collect();
            tools.push(("ydotool", Box::new(move || {
                let mut c = ydotool();
                c.arg("key");
                if ydotool_symbolic() {
                    c.arg(&combo);
                } else {
                    c.args(&raw);
                }
                run(c, "ydotool")
            })));
        }
        for (name, send) in tools {
            match send() {
                Ok(()) => {
                    log!("keys {combo} sent with {name}");
                    return true;
                }
                Err(e) => log!("{name} could not send {combo}: {e}"),
            }
        }
        false
    }

    pub fn paste_chord(method: &str) -> bool {
        match method {
            "shift_insert" => send_keys(&["-M", "shift", "-k", "Insert", "-m", "shift"], "shift+Insert", &["42:1", "110:1", "110:0", "42:0"]),
            "ctrl_shift_v" => send_keys(
                &["-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl"],
                "ctrl+shift+v",
                &["29:1", "42:1", "47:1", "47:0", "42:0", "29:0"],
            ),
            _ => send_keys(&["-M", "ctrl", "-k", "v", "-m", "ctrl"], "ctrl+v", &["29:1", "47:1", "47:0", "29:0"]),
        }
    }

    pub fn submit_key(key: &str) -> bool {
        match key {
            "ctrl_enter" => send_keys(&["-M", "ctrl", "-k", "Return", "-m", "ctrl"], "ctrl+Return", &["29:1", "28:1", "28:0", "29:0"]),
            "shift_enter" => send_keys(&["-M", "shift", "-k", "Return", "-m", "shift"], "shift+Return", &["42:1", "28:1", "28:0", "42:0"]),
            "super_enter" => send_keys(&["-M", "logo", "-k", "Return", "-m", "logo"], "super+Return", &["125:1", "28:1", "28:0", "125:0"]),
            _ => send_keys(&["-k", "Return"], "Return", &["28:1", "28:0"]),
        }
    }

    /// dotool reads one command per line, so line breaks become `key enter`.
    fn dotool_script(text: &str) -> String {
        let mut s = String::new();
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                s.push_str("key enter\n");
            }
            let line = line.strip_suffix('\r').unwrap_or(line);
            if !line.is_empty() {
                s.push_str("type ");
                s.push_str(line);
                s.push('\n');
            }
        }
        s
    }

    fn type_with(tool: &str, text: &str) -> Result<(), String> {
        match tool {
            "wtype" | "kwtype" => {
                let mut c = Command::new(tool);
                c.arg("--").arg(text);
                run(c, tool)
            }
            "dotool" => dotool(&dotool_script(text)),
            "ydotool" => {
                let mut c = ydotool();
                c.args(["type", "--"]).arg(text);
                run(c, "ydotool")
            }
            _ => {
                let mut c = Command::new("xdotool");
                c.args(["type", "--clearmodifiers", "--"]).arg(text);
                let r = run(c, "xdotool");
                // --clearmodifiers can leave a modifier latched when the user
                // lets go of it mid-typing; release them all (Handy #1817).
                let mut up = Command::new("xdotool");
                up.args(["keyup", "Control_L", "Control_R", "Shift_L", "Shift_R", "Alt_L", "Alt_R", "Super_L", "Super_R"]);
                let _ = run(up, "xdotool");
                r
            }
        }
    }

    /// Ok(true) when a tool typed the text, Ok(false) to fall back to enigo.
    pub fn type_text(text: &str, tool: &str) -> Result<bool, String> {
        if tool != "auto" {
            if which(tool) {
                return type_with(tool, text).map(|()| true);
            }
            log!("typing tool {tool} not found; picking one");
        }
        let mut order: Vec<&str> = Vec::new();
        if wayland() {
            if desktop("KDE") && which("kwtype") {
                order.push("kwtype");
            }
            if wtype_ok() {
                order.push("wtype");
            }
            if which("dotool") {
                order.push("dotool");
            }
        } else if which("xdotool") {
            order.push("xdotool");
        }
        if which("ydotool") {
            order.push("ydotool");
        }
        for t in order {
            match type_with(t, text) {
                Ok(()) => return Ok(true),
                Err(e) => log!("{e}"),
            }
        }
        Ok(false)
    }
}

#[cfg(target_os = "linux")]
pub use linux::wayland;

/// The typing tools on PATH, for the settings list, as Handy offers them.
#[cfg(target_os = "linux")]
pub fn typing_tools() -> Vec<&'static str> {
    ["wtype", "kwtype", "dotool", "ydotool", "xdotool"].into_iter().filter(|t| which(t)).collect()
}
