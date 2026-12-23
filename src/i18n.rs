//! UI translations. Strings are looked up by their English text, as gettext
//! does, so the code reads naturally and an untranslated string falls back to
//! English by itself. The tables in assets/i18n/ come from Handy's locales
//! (MIT) plus hasty's own strings; `tools/gen_i18n.py` rebuilds them.

use std::collections::HashMap;
use std::sync::RwLock;

/// "auto" plus Handy's 29 UI languages, in Handy's menu order.
pub const CODES: &[&str] = &[
    "auto", "en", "zh", "zh-TW", "es", "fr", "de", "ja", "ko", "vi", "pl", "it", "ru", "uk", "pt", "cs", "tr", "ar", "he",
    "sv", "bg", "nl", "ne", "hi", "da", "ca", "id", "th", "hu", "hy",
];

/// The language's own name, for the language menu.
pub fn native_name(code: &str) -> &'static str {
    match code {
        "en" => "English",
        "zh" => "简体中文",
        "zh-TW" => "繁體中文",
        "es" => "Español",
        "fr" => "Français",
        "de" => "Deutsch",
        "ja" => "日本語",
        "ko" => "한국어",
        "vi" => "Tiếng Việt",
        "pl" => "Polski",
        "it" => "Italiano",
        "ru" => "Русский",
        "uk" => "Українська",
        "pt" => "Português",
        "cs" => "Čeština",
        "tr" => "Türkçe",
        "ar" => "العربية",
        "he" => "עברית",
        "sv" => "Svenska",
        "bg" => "Български",
        "nl" => "Nederlands",
        "ne" => "नेपाली",
        "hi" => "हिन्दी",
        "da" => "Dansk",
        "ca" => "Català",
        "id" => "Bahasa Indonesia",
        "th" => "ไทย",
        "hu" => "Magyar",
        "hy" => "Հայերեն",
        _ => "Auto",
    }
}

fn table_json(code: &str) -> Option<&'static str> {
    Some(match code {
        "zh" => include_str!("../assets/i18n/zh.json"),
        "zh-TW" => include_str!("../assets/i18n/zh-TW.json"),
        "es" => include_str!("../assets/i18n/es.json"),
        "fr" => include_str!("../assets/i18n/fr.json"),
        "de" => include_str!("../assets/i18n/de.json"),
        "ja" => include_str!("../assets/i18n/ja.json"),
        "ko" => include_str!("../assets/i18n/ko.json"),
        "vi" => include_str!("../assets/i18n/vi.json"),
        "pl" => include_str!("../assets/i18n/pl.json"),
        "it" => include_str!("../assets/i18n/it.json"),
        "ru" => include_str!("../assets/i18n/ru.json"),
        "uk" => include_str!("../assets/i18n/uk.json"),
        "pt" => include_str!("../assets/i18n/pt.json"),
        "cs" => include_str!("../assets/i18n/cs.json"),
        "tr" => include_str!("../assets/i18n/tr.json"),
        "ar" => include_str!("../assets/i18n/ar.json"),
        "he" => include_str!("../assets/i18n/he.json"),
        "sv" => include_str!("../assets/i18n/sv.json"),
        "bg" => include_str!("../assets/i18n/bg.json"),
        "nl" => include_str!("../assets/i18n/nl.json"),
        "ne" => include_str!("../assets/i18n/ne.json"),
        "hi" => include_str!("../assets/i18n/hi.json"),
        "da" => include_str!("../assets/i18n/da.json"),
        "ca" => include_str!("../assets/i18n/ca.json"),
        "id" => include_str!("../assets/i18n/id.json"),
        "th" => include_str!("../assets/i18n/th.json"),
        "hu" => include_str!("../assets/i18n/hu.json"),
        "hy" => include_str!("../assets/i18n/hy.json"),
        _ => return None,
    })
}

struct State {
    code: String,
    table: HashMap<String, String>,
}

static STATE: RwLock<Option<State>> = RwLock::new(None);

/// The UI language in use: `setting` ("auto" or a code) resolved against the
/// system's language.
pub fn resolve(setting: &str) -> String {
    if setting != "auto" {
        // Also a full tag, such as "pt-BR".
        return from_locale(setting);
    }
    // An app started from Finder has no LANG.
    #[cfg(target_os = "macos")]
    return from_locale(&system_languages().remove(0));
    #[cfg(not(target_os = "macos"))]
    from_locale(&system_locale())
}

/// Maps a BCP 47 locale such as "pt-BR" or "zh-Hant-TW" to a UI language.
pub fn from_locale(loc: &str) -> String {
    let l = loc.replace('_', "-");
    let lower = l.to_lowercase();
    if lower.starts_with("zh") {
        let traditional = ["-tw", "-hk", "-mo", "-hant"].iter().any(|s| lower.contains(s));
        return if traditional { "zh-TW" } else { "zh" }.to_string();
    }
    let primary = lower.split('-').next().unwrap_or("en");
    // Hebrew's old code.
    let primary = if primary == "iw" { "he" } else { primary };
    if CODES[1..].contains(&primary) {
        primary.to_string()
    } else {
        "en".to_string()
    }
}

#[cfg(windows)]
fn system_locale() -> String {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buf = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(&mut buf) } as usize;
    if n > 1 {
        String::from_utf16_lossy(&buf[..n - 1])
    } else {
        "en".into()
    }
}

#[cfg(not(windows))]
fn system_locale() -> String {
    std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LC_MESSAGES"))
        .or_else(|_| std::env::var("LANG"))
        .map(|s| s.split('.').next().unwrap_or("en").to_string())
        .unwrap_or_else(|_| "en".into())
}

/// The system's languages, most preferred first, as BCP 47 tags ("pt-BR").
/// Windows: the display languages, the regional format and the keyboard
/// layouts, close to the Time & Language list Handy reads. macOS: the
/// Preferred Languages. Linux: LANGUAGE, then the locale.
#[cfg(windows)]
pub fn system_languages() -> Vec<String> {
    use windows::core::PWSTR;
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, LCIDToLocaleName, MUI_LANGUAGE_NAME};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayoutList, HKL};
    let mut out = Vec::new();
    let (mut n, mut len) = (0u32, 0u32);
    unsafe {
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut n, None, &mut len).is_ok() && len > 0 {
            let mut buf = vec![0u16; len as usize];
            if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut n, Some(PWSTR(buf.as_mut_ptr())), &mut len).is_ok() {
                out.extend(buf.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy));
            }
        }
    }
    out.push(system_locale());
    let count = unsafe { GetKeyboardLayoutList(None) }.max(0) as usize;
    let mut hkls = vec![HKL::default(); count];
    let got = unsafe { GetKeyboardLayoutList(Some(&mut hkls)) }.max(0) as usize;
    for h in &hkls[..got.min(count)] {
        // The low word is the language.
        let lcid = (h.0 as usize & 0xffff) as u32;
        let mut buf = [0u16; 85];
        let n = unsafe { LCIDToLocaleName(lcid, Some(&mut buf), 0) } as usize;
        if n > 1 {
            out.push(String::from_utf16_lossy(&buf[..n - 1]));
        }
    }
    out.dedup();
    out
}

#[cfg(target_os = "macos")]
pub fn system_languages() -> Vec<String> {
    // A plist array: ( "en-US", "pt-BR" ).
    let out = std::process::Command::new("defaults").args(["read", "-g", "AppleLanguages"]).output();
    let mut v: Vec<String> = out
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
        .split([',', '(', ')', '\n'])
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if v.is_empty() {
        v.push(system_locale());
    }
    v
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn system_languages() -> Vec<String> {
    let mut v: Vec<String> = std::env::var("LANGUAGE").unwrap_or_default().split(':').filter(|s| !s.is_empty()).map(String::from).collect();
    v.push(system_locale());
    // "pt_BR.UTF-8@euro" -> "pt-BR".
    let mut out: Vec<String> = Vec::new();
    for l in v {
        let l = l.split(['.', '@']).next().unwrap_or_default().replace('_', "-");
        if !l.is_empty() && l != "C" && l != "POSIX" && !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// Switches the UI language. `setting` is app.language.
pub fn init(setting: &str) {
    let code = resolve(setting);
    let table = table_json(&code).and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default();
    *STATE.write().unwrap() = Some(State { code, table });
}

/// The language code in use ("en" before `init`).
pub fn code() -> String {
    STATE.read().unwrap().as_ref().map(|s| s.code.clone()).unwrap_or_else(|| "en".into())
}

/// Whether the UI language reads right to left. Handy mirrors its layout for
/// these, and the panel does the same.
pub fn is_rtl() -> bool {
    STATE.read().unwrap().as_ref().is_some_and(|s| matches!(s.code.as_str(), "ar" | "he"))
}

/// The translation of `en`, or `en` itself.
pub fn t(en: &str) -> String {
    let g = STATE.read().unwrap();
    match g.as_ref().and_then(|s| s.table.get(en)) {
        Some(x) => x.clone(),
        None => en.to_string(),
    }
}

/// `t` with {{name}} placeholders filled in.
pub fn tf(en: &str, args: &[(&str, &str)]) -> String {
    let mut s = t(en);
    for (k, v) in args {
        s = s.replace(&format!("{{{{{k}}}}}"), v);
    }
    s
}

/// System fonts that cover the script of `code`, best first, for the panel
/// and the overlay. egui's built-in font covers Latin, Greek and Cyrillic only.
#[cfg(windows)]
pub fn font_files(code: &str) -> Vec<std::path::PathBuf> {
    let names: &[&str] = match code {
        "zh" => &["msyh.ttc", "simsun.ttc"],
        "zh-TW" => &["msjh.ttc", "mingliub.ttc", "msyh.ttc"],
        "ja" => &["YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"],
        "ko" => &["malgun.ttf", "gulim.ttc"],
        "hi" | "ne" | "bn" | "pa" | "gu" | "ta" | "te" | "kn" | "ml" | "si" => &["Nirmala.ttc", "Nirmala.ttf", "mangal.ttf"],
        "th" | "lo" | "km" => &["leelawui.ttf", "tahoma.ttf"],
        "my" => &["mmrtext.ttf"],
        "am" => &["ebrima.ttf"],
        "ar" | "he" | "hy" | "ka" => &["segoeui.ttf", "tahoma.ttf", "arial.ttf"],
        _ => &[],
    };
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()); // no-tr
    names.iter().map(|n| std::path::Path::new(&windir).join("Fonts").join(n)).collect() // no-tr
}

#[cfg(target_os = "macos")]
pub fn font_files(code: &str) -> Vec<std::path::PathBuf> {
    let names: &[&str] = match code {
        "zh" => &["STHeiti Medium.ttc", "Hiragino Sans GB.ttc"],
        "zh-TW" => &["STHeiti Medium.ttc", "Hiragino Sans GB.ttc"],
        "ja" => &["ヒラギノ角ゴシック W3.ttc", "Hiragino Sans GB.ttc"],
        "ko" => &["AppleSDGothicNeo.ttc"],
        "hi" | "ne" => &["Kohinoor.ttc"],
        "th" => &["Thonburi.ttc"],
        "ar" => &["GeezaPro.ttc"],
        "he" => &["SFHebrew.ttf", "ArialHB.ttc"],
        "hy" => &["SFArmenian.ttf"],
        "ka" => &["SFGeorgian.ttf"],
        "bn" => &["KohinoorBangla.ttc"],
        "gu" => &["KohinoorGujarati.ttc"],
        "te" => &["KohinoorTelugu.ttc"],
        "pa" => &["MuktaMahee.ttc"],
        "kn" => &["NotoSansKannada.ttc"],
        "my" => &["NotoSansMyanmar.ttc"],
        "ta" => &["Supplemental/Tamil Sangam MN.ttc"],
        "ml" => &["Supplemental/Malayalam Sangam MN.ttc"],
        "si" => &["Supplemental/Sinhala Sangam MN.ttc"],
        "lo" => &["Supplemental/Lao Sangam MN.ttf"],
        "km" => &["Supplemental/Khmer Sangam MN.ttf"],
        "am" => &["Supplemental/Kefa.ttc"],
        _ => &[],
    };
    names.iter().map(|n| std::path::Path::new("/System/Library/Fonts").join(n)).collect() // no-tr
}

/// Asks fontconfig for a font with the language's script.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn font_files(code: &str) -> Vec<std::path::PathBuf> {
    let lang = match code {
        "zh" => "zh-cn",
        "zh-TW" => "zh-tw",
        "ja" | "ko" | "hi" | "ne" | "th" | "ar" | "he" | "hy" | "ka" | "bn" | "gu" | "te" | "pa" | "kn" | "my" | "ta" | "ml" | "si" | "lo" | "km" | "am" => code,
        _ => return Vec::new(),
    };
    let pattern = format!(":lang={lang}");
    let out = |args: &[&str]| {
        std::process::Command::new("fc-list") // no-tr
            .args(args)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    let mut files: Vec<std::path::PathBuf> = out(&[&pattern, "file"]) // no-tr
        .lines()
        .map(|l| l.trim().trim_end_matches(':').into())
        .filter(|p: &std::path::PathBuf| p.extension().is_some_and(|e| e == "ttf" || e == "otf" || e == "ttc"))
        .collect();
    // Noto and regular weights first.
    files.sort_by_key(|p| {
        let n = p.to_string_lossy().to_lowercase();
        (!n.contains("noto"), !(n.contains("regular") || !n.contains('-')), n.len())
    });
    files.truncate(3);
    files
}

/// A language of each script in `text` that egui's fonts lack, for
/// `font_files`.
pub fn scripts_in(text: &str) -> std::collections::BTreeSet<&'static str> {
    text.chars()
        .filter(|c| *c as u32 >= 0x530)
        .filter_map(|c| {
            Some(match c as u32 {
                0x0530..=0x058F => "hy",
                0x0590..=0x05FF => "he",
                0x0600..=0x06FF | 0x0750..=0x077F => "ar",
                0x0900..=0x097F => "hi",
                0x0980..=0x09FF => "bn",
                0x0A00..=0x0A7F => "pa",
                0x0A80..=0x0AFF => "gu",
                0x0B80..=0x0BFF => "ta",
                0x0C00..=0x0C7F => "te",
                0x0C80..=0x0CFF => "kn",
                0x0D00..=0x0D7F => "ml",
                0x0D80..=0x0DFF => "si",
                0x0E00..=0x0E7F => "th",
                0x0E80..=0x0EFF => "lo",
                0x1000..=0x109F => "my",
                0x10A0..=0x10FF => "ka",
                0x1200..=0x137F => "am",
                0x1780..=0x17FF => "km",
                0x3040..=0x30FF => "ja",
                0xAC00..=0xD7AF | 0x1100..=0x11FF => "ko",
                0x3400..=0x9FFF | 0xF900..=0xFAFF => "zh",
                _ => return None,
            })
        })
        .collect()
}

/// Puts text with Arabic or Hebrew in display order. egui shapes each word,
/// so its letters stay in reading order here, but it lays the words out left
/// to right only. Each line is reordered on its own.
pub fn visual(s: &str) -> String {
    if !has_rtl(s) {
        return s.to_string();
    }
    s.split('\n').map(|l| visual_line(l, is_rtl())).collect::<Vec<_>>().join("\n")
}

/// Whether `s` has Arabic or Hebrew letters.
pub fn has_rtl(s: &str) -> bool {
    s.chars().any(is_rtl_char)
}

/// `rtl`: the line reads from the right even when it starts with a Latin word.
fn visual_line(s: &str, rtl: bool) -> String {
    let rtl = rtl || s.chars().find(|c| c.is_alphabetic()).is_some_and(is_rtl_char);
    // Runs of one direction. The punctuation and spaces around a run read in
    // the direction of the line.
    let mut runs: Vec<(bool, Vec<char>)> = Vec::new();
    for c in s.chars() {
        let dir = if is_rtl_char(c) {
            Some(true)
        } else if c.is_alphanumeric() {
            Some(false)
        } else {
            None
        };
        match (dir, runs.last_mut()) {
            (Some(d), Some((rd, v))) if *rd == d => v.push(c),
            (Some(d), _) => runs.push((d, vec![c])),
            (None, Some((_, v))) => v.push(c),
            (None, None) => runs.push((rtl, vec![c])),
        }
    }
    let mut fixed: Vec<(bool, Vec<char>)> = Vec::new();
    for (d, mut v) in runs {
        let mut tail = Vec::new();
        while d != rtl && v.last().is_some_and(|c| !c.is_alphanumeric() && !is_rtl_char(*c) && !"%)]".contains(*c)) {
            tail.push(v.pop().unwrap());
        }
        fixed.push((d, v));
        if !tail.is_empty() {
            tail.reverse();
            fixed.push((rtl, tail));
        }
    }
    if rtl {
        fixed.reverse();
    }
    fixed.into_iter().map(|(d, v)| if d { from_the_right(&v) } else { v.into_iter().collect() }).collect()
}

/// The words of `v` from last to first, each still in reading order.
fn from_the_right(v: &[char]) -> String {
    let words = v.chunk_by(|a, b| is_rtl_char(*a) && is_rtl_char(*b));
    let mut out = String::new();
    for w in words.rev() {
        if w.iter().any(|c| is_rtl_char(*c) && !is_digit(*c)) {
            // egui turns the whole word around, but a number reads from the left.
            for part in w.chunk_by(|a, b| is_digit(*a) == is_digit(*b)) {
                if is_digit(part[0]) { out.extend(part.iter().rev()) } else { out.extend(part) }
            }
        } else {
            out.extend(w.iter().map(|c| mirror(*c)));
        }
    }
    out
}

/// The digits written with Arabic.
fn is_digit(c: char) -> bool {
    matches!(c, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}')
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        c => c,
    }
}

fn is_rtl_char(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_map_to_ui_languages() {
        assert_eq!(from_locale("pt-BR"), "pt");
        assert_eq!(from_locale("zh-Hant-TW"), "zh-TW");
        assert_eq!(from_locale("zh-CN"), "zh");
        assert_eq!(from_locale("iw-IL"), "he");
        assert_eq!(from_locale("xx"), "en");
    }

    #[test]
    fn every_table_parses() {
        for c in &CODES[2..] {
            let j = table_json(c).unwrap();
            let t: HashMap<String, String> = serde_json::from_str(j).unwrap();
            assert!(!t.is_empty(), "{c}");
        }
    }

    #[test]
    fn hebrew_reads_right_to_left() {
        // The words turn around, their letters don't: egui turns those.
        assert_eq!(visual_line("שלום עולם, abc", false), "abc ,עולם שלום");
        assert_eq!(visual("abc"), "abc");
        // A Latin word inside stays in reading order.
        assert_eq!(visual_line("של hasty app (כן).", false), ".(כן) hasty app של");
        // A line that starts with Latin reads from the left, unless the panel doesn't.
        assert_eq!(visual_line("I said שלום עולם, twice", false), "I said עולם שלום, twice");
        assert_eq!(visual_line("hasty של", true), "של hasty");
        // Numbers read from the left.
        assert_eq!(visual_line("سنة ١٢٣", false), "١٢٣ سنة");
        assert_eq!(visual_line("و١٢٣", false), "و٣٢١");
    }
}
