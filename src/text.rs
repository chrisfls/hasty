//! Transcript cleanup: custom words, filler words, stutters, spacing. The same
//! steps, in the same order, as Handy's audio_toolkit/text.rs.

use crate::config::Config;

/// Not a word in any language the models output, so always safe to drop.
const FILLERS: &[&str] = &[
    "uh", "uhm", "umm", "uhh", "uhhh", "ehh", "ehm", "ahm", "hmm", "hm", "mmm", "хм", "ммм",
];

/// Fillers that are words elsewhere ("um" is "a" in Portuguese), dropped only
/// from text known to be in `language`.
fn fillers_of(language: &str) -> &'static [&'static str] {
    match crate::langdetect::base(language) {
        "en" => &["um", "ah", "eh"],
        "de" => &["äh", "ähm"],
        "fr" => &["euh"],
        _ => &[],
    }
}

/// Cleans a transcript written in `language`, when known. `prompted` says the
/// model already got the custom words, so they need no fuzzy correction.
pub fn clean(text: &str, cfg: &Config, language: Option<&str>, prompted: bool) -> String {
    let mut s = text.trim().to_string();
    let t = &cfg.transcription;
    if !t.custom_words.is_empty() && !prompted {
        s = crate::custom_words::apply_custom_words(&s, &t.custom_words, t.word_correction_threshold);
    }
    if t.remove_filler_words {
        let gated = language.map(fillers_of).unwrap_or_default();
        let words = FILLERS.iter().chain(gated).copied().chain(t.custom_filler_words.iter().map(String::as_str));
        s = remove_fillers(&s, words);
    }
    s = collapse_stutters(&s);
    // Short clips with no speech often come back as "." or "?".
    if s.chars().any(char::is_alphanumeric) {
        s
    } else {
        String::new()
    }
}

/// A word without the punctuation around it.
fn core(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric())
}

/// Drops each filler, a word or a phrase, with the comma or period after it.
/// The word that takes the place of a filler that opened a sentence gets its
/// capital.
fn remove_fillers<'a>(text: &str, fillers: impl Iterator<Item = &'a str>) -> String {
    let fillers: Vec<Vec<String>> = fillers
        .map(|f| f.to_lowercase().split_whitespace().map(str::to_string).collect())
        .filter(|f: &Vec<String>| !f.is_empty())
        .collect();
    let words: Vec<&str> = text.split_whitespace().collect();
    let cores: Vec<String> = words.iter().map(|w| core(w).to_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut capital_owed = false;
    let mut i = 0;
    while i < words.len() {
        let hit = fillers.iter().filter(|f| cores[i..].starts_with(f)).map(Vec::len).max();
        if let Some(n) = hit {
            let opens = out.last().is_none_or(|p| p.ends_with(['.', '!', '?', '…']));
            capital_owed |= opens && core(words[i]).starts_with(char::is_uppercase);
            // A question or exclamation mark belongs to the sentence.
            let last = words[i + n - 1];
            if let (Some(p), Some(mark)) = (out.last_mut(), last.chars().rev().find(|c| matches!(c, '!' | '?'))) {
                if !p.ends_with(['.', '!', '?', '…']) {
                    p.truncate(p.trim_end_matches(',').len());
                    p.push(mark);
                }
            }
            i += n;
            continue;
        }
        let mut word = words[i].to_string();
        if capital_owed {
            if let Some((at, first)) = word.char_indices().find(|(_, c)| c.is_alphanumeric()) {
                word.replace_range(at..at + first.len_utf8(), &first.to_uppercase().to_string());
                capital_owed = false;
            }
        }
        out.push(word);
        i += 1;
    }
    out.join(" ")
}

/// Keeps one of a word said three or more times in a row ("I I I I" -> "I"),
/// and one space between words.
fn collapse_stutters(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let lower = words[i].to_lowercase();
        let n = words[i..].iter().take_while(|w| w.to_lowercase() == lower).count();
        out.push(words[i]);
        i += if n >= 3 && lower.chars().all(char::is_alphabetic) { n } else { 1 };
    }
    out.join(" ")
}

/// Whether `text` is the custom words read back instead of a transcript: a
/// model prompted with them may answer a clip without speech with the list.
pub fn echoes_vocabulary(text: &str, vocabulary: &[String]) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
    };
    let said = words(text);
    let (mut at, mut found, mut covered) = (0, 0, 0);
    for term in vocabulary.iter().map(|t| words(t)).filter(|t| !t.is_empty()) {
        if let Some(offset) = said[at..].windows(term.len()).position(|w| w == term) {
            at += offset + term.len();
            found += 1;
            covered += term.len();
        }
    }
    // A sentence that uses a few custom words is speech. Three or more in the
    // list's order, with next to nothing else, is the list.
    found >= 3 && covered * 4 >= said.len() * 3
}

/// Whether `c` belongs to a script written without spaces between words.
fn unspaced(c: char) -> bool {
    matches!(c as u32,
        0x0E00..=0x0EFF      // Thai, Lao
        | 0x1000..=0x109F    // Myanmar
        | 0x1780..=0x17FF    // Khmer
        | 0x2E80..=0x31FF    // CJK radicals and punctuation, kana, Bopomofo
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF // Han
        | 0xFF00..=0xFFEF)   // full-width forms
}

/// Adds the transcript of the next piece of a long take.
pub fn join(text: &mut String, piece: &str) {
    let piece = piece.trim();
    let (Some(first), last) = (piece.chars().next(), text.chars().last()) else { return };
    if last.is_some_and(|l| !unspaced(l) && !unspaced(first)) {
        text.push(' ');
    }
    text.push_str(piece);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(edit: impl FnOnce(&mut Config)) -> Config {
        let mut c = Config::default();
        edit(&mut c);
        c
    }

    fn cleaned(text: &str, language: Option<&str>) -> String {
        clean(text, &Config::default(), language, false)
    }

    #[test]
    fn drops_fillers_with_their_comma_or_period() {
        assert_eq!(cleaned("Uhm, so I think", None), "So I think");
        assert_eq!(cleaned("Well, uhm, I think, uh. that's right", None), "Well, I think, that's right");
        assert_eq!(cleaned("is that it, hmm?", None), "is that it?");
    }

    #[test]
    fn drops_words_that_are_fillers_only_in_the_spoken_language() {
        assert_eq!(cleaned("Um, so I think", Some("en")), "So I think");
        assert_eq!(cleaned("Um carro na rua", Some("pt")), "Um carro na rua");
        assert_eq!(cleaned("Um carro na rua", None), "Um carro na rua");
        assert_eq!(cleaned("Das ist ähm gut", Some("de-AT")), "Das ist gut");
    }

    #[test]
    fn custom_fillers_may_be_phrases() {
        let c = cfg(|c| c.transcription.custom_filler_words = vec!["né".into(), "you know".into()]);
        assert_eq!(clean("it is, you know, fine né", &c, None, false), "it is, fine");
    }

    #[test]
    fn keeps_fillers_but_not_stutters_when_removal_is_off() {
        let c = cfg(|c| c.transcription.remove_filler_words = false);
        assert_eq!(clean("uh I I I I  went", &c, None, false), "uh I went");
        assert_eq!(cleaned("no, no, no, stop", None), "no, no, no, stop");
    }

    #[test]
    fn text_without_words_is_empty() {
        assert_eq!(cleaned(" . ", None), "");
        assert_eq!(cleaned("7.", None), "7.");
    }

    #[test]
    fn corrects_custom_words_only_when_the_model_did_not_get_them() {
        let c = cfg(|c| c.transcription.custom_words = vec!["Hasty".into()]);
        assert_eq!(clean("open hastey now", &c, None, false), "open Hasty now");
        assert_eq!(clean("open hastey now", &c, None, true), "open hastey now");
    }

    #[test]
    fn spots_the_custom_words_read_back() {
        let list: Vec<String> = ["Hasty", "transcribe.cpp", "Canary", "Whisper"].map(String::from).to_vec();
        assert!(echoes_vocabulary("Hasty, transcribe.cpp, Canary, Whisper.", &list));
        assert!(!echoes_vocabulary("I moved Hasty from Canary to Whisper because it hears Portuguese", &list));
    }

    #[test]
    fn joins_pieces_with_a_space_only_where_the_script_uses_one() {
        let joined = |a: &str, b: &str| {
            let mut s = a.to_string();
            join(&mut s, b);
            s
        };
        assert_eq!(joined("one two", " three "), "one two three");
        assert_eq!(joined("你好", "世界"), "你好世界");
        assert_eq!(joined("", "a"), "a");
        assert_eq!(joined("a", " "), "a");
    }
}
