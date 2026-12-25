//! Which language a take is transcribed as. A port of Handy's
//! language_detection policy (MIT): with language = "auto", a model that
//! cannot detect languages gets one from the user's spoken languages, picked
//! per take by the small VoxLingua107 detector when there are several.

use crate::log;

/// A tag's primary subtag (`en-US` → `en`, `zh-Hant` → `zh`).
pub fn base(language: &str) -> &str {
    language.split(['-', '_']).next().unwrap_or(language)
}

/// The catalog's language identity, for matching only (`no`→`nb`,
/// `tl`→`fil`, `iw`→`he`, `jw`→`jv`).
pub fn canonical(language: &str) -> &str {
    match base(language) {
        "no" => "nb",
        "tl" => "fil",
        "iw" => "he",
        "jw" => "jv",
        b => b,
    }
}

/// The model's own code for `language`, if it hears it. Exact base first,
/// then aliases: with both `no` and `nb` listed, `nb` must pick `nb`.
pub fn supported_code<'a>(language: &str, supported: &'a [String]) -> Option<&'a String> {
    supported
        .iter()
        .find(|c| base(c) == base(language))
        .or_else(|| supported.iter().find(|c| canonical(c) == canonical(language)))
}

/// The language of `text`, one of `supported`, when there is no doubt: a wrong
/// one would delete real words as fillers, such as the Portuguese "um".
pub fn written_in(text: &str, supported: &[String]) -> Option<&'static str> {
    use whatlang::{Detector, Lang::*};
    // Those where it matters, and those they could be taken for.
    const LANGS: [(&str, whatlang::Lang); 43] = [
        ("en", Eng), ("de", Deu), ("fr", Fra), ("zh", Cmn), ("pt", Por), ("es", Spa), ("it", Ita), ("nl", Nld), ("pl", Pol), ("ro", Ron), ("cs", Ces),
        ("sk", Slk), ("sl", Slv), ("hr", Hrv), ("sr", Srp), ("hu", Hun), ("fi", Fin), ("et", Est), ("lv", Lav), ("lt", Lit), ("sv", Swe), ("da", Dan),
        ("nb", Nob), ("tr", Tur), ("vi", Vie), ("id", Ind), ("fil", Tgl), ("ca", Cat), ("la", Lat), ("af", Afr), ("ru", Rus), ("uk", Ukr), ("bg", Bul),
        ("be", Bel), ("mk", Mkd), ("el", Ell), ("ar", Ara), ("fa", Pes), ("he", Heb), ("hi", Hin), ("ja", Jpn), ("ko", Kor), ("th", Tha),
    ];
    let can: Vec<_> = LANGS.iter().filter(|(c, _)| supported.is_empty() || supported.iter().any(|s| canonical(s) == *c)).collect();
    let info = if can.is_empty() { None } else { Detector::with_allowlist(can.iter().map(|l| l.1).collect()).detect(text) }?;
    let sure = info.is_reliable() && info.confidence() >= 0.9;
    can.iter().find(|l| sure && l.1 == info.lang()).map(|l| l.0)
}

fn recognition(language: &str) -> &str {
    match language {
        "zh-Hans" | "zh-Hant" => "zh",
        o => o,
    }
}

/// The language to hand the engine for `intent`: never "auto" unless the
/// model detects languages itself.
pub fn effective(intent: &str, preferred: &[String], supported: &[String], detects: bool) -> String {
    if supported.is_empty() {
        return intent.to_string();
    }
    if intent != "auto" {
        if let Some(c) = supported_code(intent, supported) {
            return c.clone();
        }
    }
    if detects {
        return "auto".into();
    }
    if let [only] = preferred {
        if let Some(c) = supported_code(only, supported) {
            return c.clone();
        }
    }
    if let Some(en) = supported.iter().find(|l| base(l) == "en") {
        return en.clone();
    }
    recognition(&supported[0]).to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Selected,
    Model,
    Detected,
    Fallback,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Selected => "selected",
            Source::Model => "model",
            Source::Detected => "detected",
            Source::Fallback => "fallback",
        }
    }
}

pub struct ModelLanguages<'a> {
    pub languages: &'a [String],
    pub detects: bool,
    pub streaming: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    FirstLanguage,
    Native,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    Fixed { language: String, source: Source },
    Native,
    Detect { languages: Vec<String>, allowed: Vec<String>, fallback: Fallback },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Auto {
    Native,
    Single(String),
    Detect { languages: Vec<String>, allowed: Vec<String> },
    Undetectable { compatible: Vec<String>, undetectable: Vec<String> },
    NoMatch,
}

/// The detector's label for `language`, matched by identity.
pub fn detector_label(labels: &[String], language: &str) -> Option<String> {
    let id = canonical(&language.to_ascii_lowercase()).to_string();
    labels.iter().find(|l| canonical(&l.to_ascii_lowercase()) == id).cloned()
}

fn compatible(languages: &[String], preferred: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in preferred {
        if let Some(code) = supported_code(p, languages) {
            if !out.iter().any(|c| canonical(c) == canonical(code)) {
                out.push(code.clone());
            }
        }
    }
    out
}

pub fn is_multilingual(languages: &[String]) -> bool {
    languages.iter().skip(1).any(|l| canonical(l) != canonical(&languages[0]))
}

pub fn auto_language(m: &ModelLanguages, preferred: &[String], labels: &[String]) -> Auto {
    if m.detects {
        return Auto::Native;
    }
    if !is_multilingual(m.languages) {
        return Auto::Single(effective("auto", preferred, m.languages, false));
    }
    let compat = compatible(m.languages, preferred);
    let allowed: Vec<Option<String>> = compat.iter().map(|l| detector_label(labels, l)).collect();
    match compat.len() {
        0 => Auto::NoMatch,
        1 => Auto::Single(compat[0].clone()),
        _ if allowed.iter().any(Option::is_none) => Auto::Undetectable {
            undetectable: compat.iter().zip(&allowed).filter(|(_, l)| l.is_none()).map(|(c, _)| c.clone()).collect(),
            compatible: compat,
        },
        _ => Auto::Detect { languages: compat, allowed: allowed.into_iter().flatten().collect() },
    }
}

/// `always`: detect even for models that detect themselves (Handy's
/// LanguageDetectionMode::Always), except streaming ones.
pub fn plan(intent: &str, preferred: &[String], m: &ModelLanguages, always: bool, labels: &[String]) -> Plan {
    if m.languages.is_empty() {
        return match intent {
            "auto" => Plan::Native,
            l => Plan::Fixed { language: l.to_string(), source: Source::Selected },
        };
    }
    if intent != "auto" {
        if let Some(c) = supported_code(intent, m.languages) {
            return Plan::Fixed { language: c.clone(), source: Source::Selected };
        }
    }
    match auto_language(m, preferred, labels) {
        Auto::Native => {
            if always && !m.streaming {
                let unrestricted = ModelLanguages { detects: false, ..*m };
                match auto_language(&unrestricted, preferred, labels) {
                    Auto::Detect { languages, allowed } => {
                        return Plan::Detect { languages, allowed, fallback: Fallback::Native }
                    }
                    Auto::Single(language) => return Plan::Fixed { language, source: Source::Selected },
                    _ => {}
                }
            }
            Plan::Native
        }
        Auto::Single(language) => Plan::Fixed {
            source: if is_multilingual(m.languages) { Source::Selected } else { Source::Model },
            language,
        },
        Auto::Detect { languages, allowed } => Plan::Detect { languages, allowed, fallback: Fallback::FirstLanguage },
        Auto::Undetectable { compatible, .. } => Plan::Fixed { language: compatible[0].clone(), source: Source::Fallback },
        Auto::NoMatch => Plan::Fixed {
            language: effective("auto", preferred, m.languages, false),
            source: Source::Fallback,
        },
    }
}

/// What the settings panel says about "auto" for the selected model.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Selected(String),
    Auto,
    DetectorMissing { fallback: String },
    OneLanguage(String),
    Undetectable { language: String, languages: Vec<String> },
    NoMatch(String),
}

pub fn status(intent: &str, preferred: &[String], m: &ModelLanguages, always: bool, labels: &[String], detector_ready: bool) -> Status {
    let explicit = intent != "auto" && (m.languages.is_empty() || supported_code(intent, m.languages).is_some());
    match plan(intent, preferred, m, always, labels) {
        Plan::Native => Status::Auto,
        Plan::Detect { languages, fallback: Fallback::FirstLanguage, .. } if !detector_ready => {
            Status::DetectorMissing { fallback: languages[0].clone() }
        }
        Plan::Detect { .. } => Status::Auto,
        Plan::Fixed { language, .. } if explicit => Status::Selected(language),
        Plan::Fixed { language, .. } => match auto_language(m, preferred, labels) {
            Auto::Undetectable { undetectable, .. } => Status::Undetectable { language, languages: undetectable },
            Auto::NoMatch => Status::NoMatch(language),
            _ => Status::OneLanguage(language),
        },
    }
}

const MIN_SPEECH_SAMPLES: usize = 16_000 / 2;
const UNSURE_RATIO: f32 = 1.5;
/// The chance, among all the languages the detector knows, from which its pick
/// is no guess.
const SURE: f32 = 0.5;

/// The language of a take the detector only guessed, from its guess and what
/// the model heard. Both take short or unclear speech for English, and speech
/// transcribed as a wrong language comes out translated into it, so English
/// needs both. A language the user doesn't speak never wins.
pub fn settle(guess: &str, heard: Option<&str>, languages: &[String]) -> String {
    let Some(heard) = heard.filter(|h| base(h) != "en") else { return guess.to_string() };
    let mut others = languages.iter().filter(|l| base(l) != "en");
    match (supported_code(heard, languages), others.next(), others.next()) {
        (Some(h), ..) => h.clone(),
        // Not English for the model either, which leaves the only other one.
        (None, Some(only), None) => only.clone(),
        _ => guess.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    /// None: let the model detect.
    pub language: Option<String>,
    pub source: Source,
    /// The detector heard mostly some other language, so `language` is a guess.
    pub guess: bool,
}

pub enum IdentifyError {
    Missing,
    Failed(String),
}

impl Plan {
    pub fn detects(&self) -> bool {
        matches!(self, Plan::Detect { .. })
    }

    /// Runs the detector on `speech` when the plan asks for it.
    /// `identify` returns (label, p) ranked, and the allowed mass.
    pub fn decide(
        &self,
        speech: Option<&[f32]>,
        identify: impl FnOnce(&[f32], &[String]) -> Result<(Vec<(String, f32)>, f32), IdentifyError>,
    ) -> Decision {
        let (languages, allowed, fallback) = match self {
            Plan::Fixed { language, source } => return Decision { language: Some(language.clone()), source: *source, guess: false },
            Plan::Native => return Decision { language: None, source: Source::Model, guess: false },
            Plan::Detect { languages, allowed, fallback } => (languages, allowed, *fallback),
        };
        let fb = Decision {
            language: match fallback {
                Fallback::FirstLanguage => languages.first().cloned(),
                Fallback::Native => None,
            },
            source: Source::Fallback,
            guess: false,
        };
        let as_what = match &fb.language {
            Some(l) => format!("transcribing as {l}, the first preferred language"),
            None => "using the model's own detection".into(),
        };
        let Some(speech) = speech else {
            log!("language detection: the detector isn't downloaded; {as_what}");
            return fb;
        };
        let secs = speech.len() as f32 / 16_000.0;
        if speech.len() < MIN_SPEECH_SAMPLES {
            log!("language detection: skipped, {secs:.2} s of speech is under the 0.5 s minimum; {as_what}");
            return fb;
        }
        let t = std::time::Instant::now();
        let (cands, mass) = match identify(speech, allowed) {
            Ok(r) => r,
            Err(IdentifyError::Missing) => {
                log!("language detection: the detector isn't downloaded; {as_what}");
                return fb;
            }
            Err(IdentifyError::Failed(e)) => {
                log!("language detection failed: {e}; {as_what}");
                return fb;
            }
        };
        let top = cands.first();
        let language = top
            .filter(|(_, p)| p.is_finite())
            .and_then(|(label, _)| allowed.iter().position(|a| a == label))
            .and_then(|i| languages.get(i))
            .cloned();
        let scores = cands.iter().map(|(l, p)| format!("{l} {:.1}%", p * 100.0)).collect::<Vec<_>>().join(", ");
        let unsure = match (top, cands.get(1)) {
            (Some((_, a)), Some((_, b))) if *a < UNSURE_RATIO * b => ", uncertain",
            _ => "",
        };
        log!(
            "language detection: {} ({scores}; {secs:.2} s of speech, allowed mass {:.1}%{unsure}, {} ms)",
            language.as_deref().unwrap_or("none"),
            mass * 100.0,
            t.elapsed().as_millis()
        );
        let guess = !top.is_some_and(|(_, p)| p * mass >= SURE);
        match language {
            Some(l) => Decision { language: Some(l), source: Source::Detected, guess },
            None => {
                log!("language detection returned no usable language; {as_what}");
                fb
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }
    const LABELS: &str = "de en es fr iw ja zh";

    fn plan_on(langs: &str, detects: bool, streaming: bool, intent: &str, spoken: &str, always: bool) -> Plan {
        let l = codes(langs);
        let m = ModelLanguages { languages: &l, detects, streaming };
        plan(intent, &codes(spoken), &m, always, &codes(LABELS))
    }

    #[test]
    fn the_text_tells_the_language() {
        let all = ["en", "pt", "es", "de"].map(String::from);
        assert_eq!(written_in("eu vi um carro na rua ontem de manhã quando fui ao mercado", &all), Some("pt"));
        assert_eq!(written_in("um so I think that we should go there tomorrow morning and see what they have", &all), Some("en"));
        assert_eq!(written_in("um", &all), None);
        assert_eq!(written_in("", &[]), None);
    }

    #[test]
    fn explicit_language_wins() {
        assert_eq!(plan_on("en de", false, false, "de", "en", false), Plan::Fixed { language: "de".into(), source: Source::Selected });
    }

    #[test]
    fn detecting_model_is_native() {
        assert_eq!(plan_on("en de", true, false, "auto", "en de", false), Plan::Native);
    }

    #[test]
    fn always_detects_on_batch_models() {
        assert_eq!(
            plan_on("en de", true, false, "auto", "en de", true),
            Plan::Detect { languages: codes("en de"), allowed: codes("en de"), fallback: Fallback::Native }
        );
        assert_eq!(plan_on("en de", true, true, "auto", "en de", true), Plan::Native);
    }

    #[test]
    fn two_spoken_languages_detect_with_aliases() {
        assert_eq!(
            plan_on("en he fr", false, false, "auto", "he en", false),
            Plan::Detect { languages: codes("he en"), allowed: codes("iw en"), fallback: Fallback::FirstLanguage }
        );
    }

    #[test]
    fn single_and_fallbacks() {
        assert_eq!(plan_on("en", false, false, "auto", "", false), Plan::Fixed { language: "en".into(), source: Source::Model });
        assert_eq!(plan_on("en fr", false, false, "auto", "fr", false), Plan::Fixed { language: "fr".into(), source: Source::Selected });
        assert_eq!(plan_on("en fr", false, false, "auto", "pt", false), Plan::Fixed { language: "en".into(), source: Source::Fallback });
        // pt has no detector label in LABELS.
        assert_eq!(plan_on("pt fr", false, false, "auto", "pt fr", false), Plan::Fixed { language: "pt".into(), source: Source::Fallback });
    }

    #[test]
    fn decide_maps_labels_and_falls_back() {
        let p = Plan::Detect { languages: codes("he en"), allowed: codes("iw en"), fallback: Fallback::FirstLanguage };
        let speech = vec![0.0f32; 16_000];
        let d = p.decide(Some(&speech), |_, _| Ok((vec![("iw".into(), 0.9), ("en".into(), 0.1)], 0.8)));
        assert_eq!(d, Decision { language: Some("he".into()), source: Source::Detected, guess: false });
        let d = p.decide(Some(&speech[..100]), |_, _| unreachable!());
        assert_eq!(d, Decision { language: Some("he".into()), source: Source::Fallback, guess: false });
        let d = p.decide(None, |_, _| unreachable!());
        assert_eq!(d.source, Source::Fallback);
    }

    #[test]
    fn english_needs_the_detector_and_the_model() {
        let p = Plan::Detect { languages: codes("en pt"), allowed: codes("en pt"), fallback: Fallback::Native };
        let speech = vec![0.0f32; 16_000];
        let guess = |en: f32, mass: f32| p.decide(Some(&speech), |_, _| Ok((vec![("en".into(), en), ("pt".into(), 1.0 - en)], mass))).guess;
        // Portuguese that came out in English, then real English.
        assert!(guess(0.985, 0.05));
        assert!(guess(0.833, 0.514));
        assert!(!guess(0.844, 0.91));
        let l = codes("en pt es");
        assert_eq!(settle("en", Some("pt"), &l), "pt");
        assert_eq!(settle("en", Some("en"), &l), "en");
        assert_eq!(settle("pt", Some("en"), &l), "pt");
        assert_eq!(settle("pt", Some("es"), &l), "es");
        assert_eq!(settle("pt", Some("gl"), &l), "pt");
        assert_eq!(settle("en", None, &l), "en");
        assert_eq!(settle("en", Some("gl"), &l), "en");
        assert_eq!(settle("en", Some("gl"), &codes("en pt")), "pt");
    }
}
