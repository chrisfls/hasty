//! Simplified / Traditional script for Chinese output (transcription.
//! chinese_script), ported from Handy's chinese_script.rs (MIT).
//!
//! Whether to convert is decided from the text: models tag a whole run with
//! one language, and mixed Mandarin/English is often tagged English. OpenCC
//! only rewrites Han characters. Japanese and Korean are never converted.

use std::sync::OnceLock;

use ferrous_opencc::{config::BuiltinConfig, OpenCC};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variety {
    Mandarin,
    Cantonese,
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3134F}')
}

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FA}' | '\u{30FC}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}')
}

fn variety(text: &str, language: Option<&str>) -> Option<Variety> {
    let base = language.map(|l| crate::langdetect::base(l).to_ascii_lowercase());
    if matches!(base.as_deref(), Some("ja" | "ko")) || !text.chars().any(is_han) || text.chars().any(is_kana) {
        return None;
    }
    Some(if base.as_deref() == Some("yue") { Variety::Cantonese } else { Variety::Mandarin })
}

fn converter(cfg: BuiltinConfig) -> Option<&'static OpenCC> {
    static C: [OnceLock<Option<OpenCC>>; 4] = [OnceLock::new(), OnceLock::new(), OnceLock::new(), OnceLock::new()];
    let i = match cfg {
        BuiltinConfig::Tw2sp => 0,
        BuiltinConfig::Hk2s => 1,
        BuiltinConfig::S2tw => 2,
        _ => 3,
    };
    C[i]
        .get_or_init(|| OpenCC::from_config(cfg).map_err(|e| crate::log!("OpenCC: {e}")).ok())
        .as_ref()
}

/// Mandarin or Cantonese, by language code.
pub fn is_chinese(code: &str) -> bool {
    matches!(code.split('-').next(), Some("zh" | "yue"))
}

/// The script a locale names, as Handy guesses it for onboarding
/// ("zh-Hant-US" → traditional_tw), if the locale is Chinese.
pub fn script_for_locale(locale: &str) -> Option<&'static str> {
    let l = locale.to_lowercase().replace('_', "-");
    let tags: Vec<&str> = l.split('-').collect();
    let has = |t: &str| tags.contains(&t);
    let hk = has("hk") || has("mo");
    Some(match tags.first().copied() {
        Some("zh") if has("hans") => "simplified",
        Some("zh") if hk => "traditional_hk",
        Some("zh") if has("hant") || has("tw") => "traditional_tw",
        Some("zh") => "simplified",
        Some("yue") if has("hans") => "simplified",
        Some("yue") if has("tw") => "traditional_tw",
        Some("yue") => "traditional_hk",
        _ => return None,
    })
}

/// Rewrites `text` in `script` (simplified | traditional_tw |
/// traditional_hk); `language` is the run's language, when known.
pub fn convert(text: &str, script: &str, language: Option<&str>) -> String {
    let Some(v) = variety(text, language) else { return text.to_string() };
    let cfg = match (v, script) {
        (Variety::Mandarin, "simplified") => BuiltinConfig::Tw2sp,
        (Variety::Cantonese, "simplified") => BuiltinConfig::Hk2s,
        (_, "traditional_tw") => BuiltinConfig::S2tw,
        (_, "traditional_hk") => BuiltinConfig::S2hk,
        _ => return text.to_string(),
    };
    match converter(cfg) {
        Some(c) => c.convert(text),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{convert, script_for_locale};

    #[test]
    fn script_from_locale() {
        assert_eq!(script_for_locale("zh-Hant-US"), Some("traditional_tw"));
        assert_eq!(script_for_locale("zh_HK"), Some("traditional_hk"));
        assert_eq!(script_for_locale("zh-CN"), Some("simplified"));
        assert_eq!(script_for_locale("yue"), Some("traditional_hk"));
        assert_eq!(script_for_locale("pt-BR"), None);
    }

    #[test]
    fn converts_han_only() {
        assert_eq!(convert("汉语 hello", "traditional_tw", Some("en")), "漢語 hello");
        assert_eq!(convert("漢語", "simplified", None), "汉语");
        assert_eq!(convert("漢語", "as_transcribed", None), "漢語");
        assert_eq!(convert("日本語です", "simplified", None), "日本語です");
        assert_eq!(convert("漢語", "simplified", Some("ja")), "漢語");
    }
}
