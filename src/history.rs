//! Transcripts in <config dir>/history.txt, newest first, and their
//! recordings in <config dir>/recordings.
//! One entry per line: "<local time>\t<escaped text>", then for some entries
//! "\t<JSON>" saying it was post-processed, translated or came from a file.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::config::{Config, History};
use crate::hotkey::Action;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// "YYYY-MM-DD HH:MM:SS", local; also names the entry.
    pub time: String,
    /// Empty when the transcription failed; the recording can be retried.
    pub text: String,
    /// The transcript before post-processing changed it.
    pub raw: Option<String>,
    /// Dictated with the post-processing shortcut, so a retry runs it again.
    pub post: bool,
    /// Dictated with the translate shortcut, so a retry translates again.
    pub translate: bool,
    /// Name of the audio file it was transcribed from.
    pub file: Option<String>,
    /// A dictation still being transcribed.
    pub pending: bool,
}

fn path() -> PathBuf {
    Config::dir().join("history.txt")
}

pub fn recordings_dir() -> PathBuf {
    Config::dir().join("recordings")
}

/// The WAV saved for the entry stamped `time`, if any.
pub fn recording(time: &str) -> Option<PathBuf> {
    Some(wav_path(time)).filter(|f| f.exists())
}

fn wav_path(time: &str) -> PathBuf {
    recordings_dir().join(format!("{}.wav", time.replace([':', ' '], "-")))
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "")
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

impl Entry {
    fn parse(line: &str) -> Option<Entry> {
        let (time, rest) = line.split_once('\t')?;
        let (text, meta) = match rest.rsplit_once('\t') {
            Some((x, m)) if m.starts_with('{') => match serde_json::from_str::<serde_json::Value>(m) {
                Ok(v) => (x, v),
                Err(_) => (rest, serde_json::Value::Null),
            },
            _ => (rest, serde_json::Value::Null),
        };
        Some(Entry {
            time: time.to_string(),
            text: unescape(text),
            raw: meta["raw"].as_str().map(String::from),
            post: meta["post"].as_bool().unwrap_or(false),
            translate: meta["translate"].as_bool().unwrap_or(false),
            file: meta["file"].as_str().map(String::from),
            pending: meta["pending"].as_bool().unwrap_or(false),
        })
    }

    fn line(&self) -> String {
        let mut meta = serde_json::Map::new();
        if let Some(r) = &self.raw {
            meta.insert("raw".into(), r.as_str().into());
        }
        if self.post {
            meta.insert("post".into(), true.into());
        }
        if self.translate {
            meta.insert("translate".into(), true.into());
        }
        if let Some(f) = &self.file {
            meta.insert("file".into(), f.as_str().into());
        }
        if self.pending {
            meta.insert("pending".into(), true.into());
        }
        let meta = if meta.is_empty() { String::new() } else { format!("\t{}", serde_json::Value::Object(meta)) };
        format!("{}\t{}{meta}\n", self.time, escape(&self.text))
    }
}

fn read() -> std::io::Result<Vec<Entry>> {
    match std::fs::read_to_string(path()) {
        Ok(s) => Ok(s.lines().filter_map(Entry::parse).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

pub fn entries() -> Vec<Entry> {
    read().unwrap_or_default()
}

/// Applies `f` to the entries on disk. Leaves the file alone when it cannot
/// be read, so a passing error never empties the history.
fn edit(f: impl FnOnce(&mut Vec<Entry>)) {
    // The settings panel and the command line edit it too.
    let _lock = lock();
    let r = read().and_then(|mut e| {
        f(&mut e);
        crate::util::write_whole(&path(), &e.iter().map(Entry::line).collect::<String>())
    });
    if let Err(e) = r {
        crate::log!("cannot update the history: {e}");
    }
}

/// Holds other hasty processes off the history until dropped.
fn lock() -> Option<std::fs::File> {
    crate::util::lock_file(&path().with_extension("lock"))
}

/// Starts each progress line of `hasty history retry --progress`.
pub const PROGRESS: &str = "progress ";

/// Gives the entry stamped `time` a new text, and the transcript it was made
/// from when post-processing changed it.
pub fn set_text(time: &str, text: &str, raw: Option<String>) {
    edit(|e| {
        if let Some(x) = e.iter_mut().find(|x| x.time == time) {
            x.text = text.to_string();
            x.raw = raw;
            x.pending = false;
        }
    });
}

/// Transcribes the saved recording of `e` again, and translates or
/// post-processes it when the dictation was. Returns the text and, when
/// post-processing changed it, the transcript. `on` gets the percent done.
pub fn retry(cfg: &Config, e: &Entry, on: &mut dyn FnMut(u8)) -> Result<(String, Option<String>), String> {
    let wav = recording(&e.time).ok_or("that entry has no saved recording (history.keep_recordings)")?;
    let mut take = if e.translate { cfg.translating() } else { cfg.clone() };
    // Always split at pauses, as the setting says.
    take.transcription.chunk_long_audio = true;
    if take.engine.model.is_empty() || !take.model_path().exists() {
        return Err("no model selected, or its file is gone".into());
    }
    let pcm = crate::decode::read(&wav)?;
    let mut engine = crate::remote::Remote::new(take.model_path());
    engine.begin(&take, false)?;
    engine.feed(pcm.clone());
    let out = engine.finish(&take, &pcm, &|| false, &mut |ev| {
        if let crate::remote::Event::Decoded(n) = ev {
            on((n * 100 / pcm.len().max(1)).min(99) as u8);
        }
    });
    let text = out.map_err(|e| e.to_string())?.text;
    if text.trim().is_empty() {
        return Err("no speech found in the recording".into());
    }
    if e.file.is_some() && cfg.history.keep_recordings == "never" {
        remove_wav(&e.time);
    }
    if e.post && cfg.post_process.enabled {
        // A provider that fails leaves the transcript, as after a dictation.
        if let Ok(p) = crate::postprocess::run(cfg, &text) {
            let raw = (p != text).then_some(text);
            return Ok((p, raw));
        }
    }
    Ok((text, None))
}

fn starred_path() -> PathBuf {
    Config::dir().join("starred.txt")
}

/// Times of the starred entries, which are never pruned.
pub fn starred() -> std::collections::HashSet<String> {
    std::fs::read_to_string(starred_path()).unwrap_or_default().lines().map(str::to_string).collect()
}

pub fn set_starred(time: &str, on: bool) {
    let _lock = lock();
    let mut s = starred();
    if on {
        s.insert(time.to_string());
    } else {
        s.remove(time);
    }
    let mut v: Vec<String> = s.into_iter().collect();
    v.sort();
    let _ = crate::util::write_whole(&starred_path(), &v.iter().map(|t| format!("{t}\n")).collect::<String>());
}

pub fn delete(time: &str) {
    edit(|e| e.retain(|x| x.time != time));
    set_starred(time, false);
    remove_wav(time);
}

/// Deletes every entry except the starred ones.
pub fn clear() {
    let stars = starred();
    edit(|e| {
        e.retain(|x| {
            let keep = stars.contains(&x.time);
            if !keep {
                remove_wav(&x.time);
            }
            keep
        })
    });
}

fn remove_wav(time: &str) {
    if let Some(f) = recording(time) {
        let _ = std::fs::remove_file(f);
    }
}

/// Adds a recorded dictation before its transcript is known, when recordings
/// are kept, and returns the time that names it. `finish` gives it its text
/// and `give_up` leaves it without one, to be retried; only then do older
/// entries make room for it, as the take may still be cancelled.
pub fn begin(h: &History, pcm: &[f32], action: Action) -> Option<String> {
    if off(h) || h.keep_recordings == "never" || pcm.is_empty() {
        return None;
    }
    let time = free_time();
    save_wav(&time, pcm);
    edit(|e| e.insert(0, Entry { pending: true, ..dictation(&time, "", None, action) }));
    Some(time)
}

/// Leaves the dictation begun as `time` without a text.
pub fn give_up(h: &History, time: &str) {
    end(h, time, |_| {});
}

/// Changes the dictation begun as `time` with `f` and makes room for it.
fn end(h: &History, time: &str, f: impl FnOnce(&mut Entry)) {
    edit(|e| {
        if let Some(x) = e.iter_mut().find(|x| x.time == time) {
            f(x);
            x.pending = false;
        }
        make_room(h, e, time);
    });
}

/// Marks what a crash left pending as not transcribed.
pub fn settle() {
    if entries().iter().any(|e| e.pending) {
        edit(|e| e.iter_mut().for_each(|x| x.pending = false));
    }
}

/// The time names an entry, so no two may share a second.
fn free_time() -> String {
    let taken = entries().into_iter().next().map(|e| e.time);
    loop {
        let time = crate::util::now_string();
        if taken.as_ref() != Some(&time) {
            return time;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Gives the dictation begun as `time` its text, and the transcript it was
/// made from when post-processing changed it. Adds one when none was begun.
pub fn finish(h: &History, time: Option<&str>, text: &str, raw: Option<&String>, action: Action) {
    match time {
        Some(time) => end(h, time, |x| {
            x.text = text.to_string();
            x.raw = raw.cloned();
        }),
        None if !off(h) => add(h, dictation(&crate::util::now_string(), text, raw, action)),
        None => {}
    }
}

fn dictation(time: &str, text: &str, raw: Option<&String>, action: Action) -> Entry {
    Entry {
        time: time.to_string(),
        text: text.to_string(),
        raw: raw.cloned(),
        post: action == Action::PostProcess,
        translate: action == Action::Translate,
        ..Default::default()
    }
}

/// Adds an audio file to transcribe, with a copy of its audio, and returns
/// the time that names it. `retry` gives it its text. Only you delete it.
pub fn begin_file(h: &History, pcm: &[f32], name: &str) -> String {
    let time = free_time();
    save_wav(&time, pcm);
    add(h, Entry { time: time.clone(), file: Some(name.to_string()), ..Default::default() });
    time
}

/// Adds the dictations of another program, each with whether it is starred
/// and its recording, and says how many. One from a time that has an entry is
/// that entry: it came along before.
pub fn import(new: Vec<(Entry, bool, PathBuf)>) -> Result<usize, String> {
    let _ = std::fs::create_dir_all(recordings_dir());
    let mut taken: HashSet<String> = read().map_err(|e| e.to_string())?.into_iter().map(|e| e.time).collect();
    let mut added = Vec::new();
    for (e, star, wav) in new {
        if !taken.insert(e.time.clone()) {
            continue;
        }
        if wav.is_file() {
            std::fs::copy(&wav, wav_path(&e.time)).map_err(|err| format!("{}: {err}", wav.display()))?;
        }
        if star {
            set_starred(&e.time, true);
        }
        added.push(e);
    }
    let n = added.len();
    if n > 0 {
        edit(|all| {
            all.extend(added);
            all.sort_by(|a, b| b.time.cmp(&a.time));
        });
    }
    Ok(n)
}

fn off(h: &History) -> bool {
    limit(h) == Some(0)
}

fn add(h: &History, new: Entry) {
    let now = new.time.clone();
    edit(|e| {
        e.insert(0, new);
        make_room(h, e, &now);
    });
}

fn make_room(h: &History, e: &mut Vec<Entry>, now: &str) {
    for x in prune(h, e, &starred(), now) {
        remove_wav(&x.time);
    }
}

/// How many dictations to keep: `history.limit`, except when recordings go
/// by age or are kept forever, as in Handy.
fn limit(h: &History) -> Option<usize> {
    matches!(h.keep_recordings.as_str(), "never" | "preserve_limit").then_some(h.limit)
}

/// Takes out the entries past the limit or the retention period. Starred
/// entries and transcribed files always stay.
fn prune(h: &History, entries: &mut Vec<Entry>, stars: &HashSet<String>, now: &str) -> Vec<Entry> {
    let max_age = match h.keep_recordings.as_str() {
        "3d" => Some(3 * 86400),
        "2w" => Some(14 * 86400),
        "3m" => Some(90 * 86400),
        _ => None,
    };
    let (limit, now) = (limit(h), seconds(now));
    let mut plain = 0;
    let (kept, gone) = std::mem::take(entries).into_iter().partition(|x| {
        if stars.contains(&x.time) || x.file.is_some() {
            return true;
        }
        plain += 1;
        let old = match (max_age, now, seconds(&x.time)) {
            (Some(a), Some(n), Some(t)) => n - t > a,
            _ => false,
        };
        !old && limit.is_none_or(|l| plain <= l)
    });
    *entries = kept;
    gone
}

/// "YYYY-MM-DD HH:MM:SS" as seconds, to compare two local times.
fn seconds(t: &str) -> Option<i64> {
    let n: Vec<i64> = t.split(['-', ' ', ':']).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let [y, m, d, hh, mm, ss] = n[..] else { return None };
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss)
}

fn save_wav(time: &str, pcm: &[f32]) {
    let _ = std::fs::create_dir_all(recordings_dir());
    let f = wav_path(time);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: crate::engine::SAMPLE_RATE as u32,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    if let Ok(mut w) = hound::WavWriter::create(&f, spec) {
        for s in pcm {
            let _ = w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
        let _ = w.finalize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time: &str) -> Entry {
        Entry { time: time.into(), text: "x".into(), ..Default::default() }
    }

    fn history(limit: usize, keep: &str) -> History {
        History { limit, keep_recordings: keep.into() }
    }

    fn times(e: &[Entry]) -> Vec<&str> {
        e.iter().map(|x| x.time.as_str()).collect()
    }

    #[test]
    fn starred_and_file_entries_survive_the_limit() {
        let mut e: Vec<Entry> = (0..5).map(|i| entry(&format!("t{i}"))).collect();
        e[1].file = Some("a.wav".into());
        let stars = ["t4".to_string()].into_iter().collect();
        let gone = prune(&history(2, "preserve_limit"), &mut e, &stars, "");
        assert_eq!(times(&e), ["t0", "t1", "t2", "t4"]);
        assert_eq!(times(&gone), ["t3"]);
    }

    #[test]
    fn age_and_forever_ignore_the_limit() {
        let all = ["2026-03-01 10:00:00", "2026-02-27 10:00:00", "2026-02-26 09:59:59", "2025-01-01 00:00:00"];
        let list = || all.iter().map(|t| entry(t)).collect::<Vec<_>>();
        let mut e = list();
        prune(&history(1, "3d"), &mut e, &HashSet::new(), all[0]);
        assert_eq!(times(&e), all[..2]);
        let mut e = list();
        prune(&history(1, "forever"), &mut e, &HashSet::new(), all[0]);
        assert_eq!(e.len(), 4);
    }

    #[test]
    fn lines_round_trip() {
        let e = Entry { time: "t".into(), text: "a\tb\n\\c {}".into(), raw: Some("a\tb".into()), post: true, translate: true, file: Some("x \"y\".m4a".into()), pending: true };
        assert_eq!(Entry::parse(e.line().trim_end_matches('\n')), Some(e));
        // Written by 0.2.0, which kept tabs as they were.
        assert_eq!(Entry::parse("t\ta\tb").unwrap().text, "a\tb");
        assert_eq!(Entry::parse("t\thi"), Some(Entry { time: "t".into(), text: "hi".into(), ..Default::default() }));
    }
}
