//! Transcript cleanup: filler words, stutters, spacing. Ported from Handy's
//! audio_toolkit/text.rs, without the language-gated lists (the transcript
//! language is unknown here, so only fillers that are no word anywhere go).

use crate::config::Config;

/// Not a word in any language the models output, so always safe to drop.
const FILLERS: &[&str] = &[
    "uh", "uhm", "umm", "uhh", "uhhh", "ehh", "ehm", "ahm", "hmm", "hm", "mmm", "хм", "ммм",
];

pub fn clean(text: &str, cfg: &Config) -> String {
    let mut s = text.trim().to_string();
    let t = &cfg.transcription;
    if !t.custom_words.is_empty() {
        s = crate::custom_words::apply_custom_words(&s, &t.custom_words, t.word_correction_threshold);
    }
    if t.remove_filler_words {
        s = remove_fillers(&s, &t.custom_filler_words);
    }
    if cfg.transcription.append_trailing_space && !s.is_empty() {
        s.push(' ');
    }
    s
}

fn core(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric())
}

fn remove_fillers(text: &str, extra: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut capital_owed = false;
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let c = core(w);
        let lc = c.to_lowercase();
        if !c.is_empty() && (FILLERS.iter().any(|f| lc == *f) || extra.iter().any(|f| f.to_lowercase() == lc)) {
            let opens = out.last().map_or(true, |p| p.ends_with(['.', '!', '?', '…']));
            capital_owed |= opens && c.starts_with(char::is_uppercase);
            // Keep sentence-ending punctuation the filler carried.
            let tail: String = w.chars().rev().take_while(|c| matches!(c, '.' | '!' | '?')).collect();
            if !tail.is_empty() {
                if let Some(p) = out.last_mut() {
                    p.push_str(&tail.chars().rev().collect::<String>());
                }
            }
            i += 1;
            continue;
        }
        // Collapse 3+ repeats of the same word ("I I I I" -> "I").
        let lower = w.to_lowercase();
        let mut n = 1;
        while i + n < words.len() && words[i + n].to_lowercase() == lower {
            n += 1;
        }
        let mut word = w.to_string();
        if capital_owed {
            let mut ch = word.chars();
            if let Some(f) = ch.next() {
                word = f.to_uppercase().chain(ch).collect();
            }
            capital_owed = false;
        }
        out.push(word);
        i += if n >= 3 && c.chars().all(char::is_alphabetic) { n } else { 1 };
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::remove_fillers;

    #[test]
    fn drops_fillers_and_restores_capital() {
        assert_eq!(remove_fillers("Uhm, so I think", &[]), "So I think");
        assert_eq!(remove_fillers("isso é um teste hmm.", &[]), "isso é um teste.");
        assert_eq!(remove_fillers("I I I I went", &["né".into()]), "I went");
    }
}
