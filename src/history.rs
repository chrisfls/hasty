//! Last N transcripts in <config dir>/history.txt, newest first, and
//! optionally their recordings in <config dir>/recordings.
//! One entry per line: "<local time>\t<text with \n and \\ escaped>".

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::config::{Config, History};

fn path() -> PathBuf {
    Config::dir().join("history.txt")
}

pub fn recordings_dir() -> PathBuf {
    Config::dir().join("recordings")
}

/// The WAV saved for the entry stamped `time`, if any.
pub fn recording(time: &str) -> Option<PathBuf> {
    let f = recordings_dir().join(format!("{}.wav", time.replace([':', ' '], "-")));
    f.exists().then_some(f)
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "")
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn entries() -> Vec<(String, String)> {
    std::fs::read_to_string(path())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t').map(|(t, x)| (t.to_string(), unescape(x))))
        .collect()
}

fn write(entries: &[(String, String)]) {
    let s: String = entries.iter().map(|(t, x)| format!("{t}\t{}\n", escape(x))).collect();
    let _ = std::fs::write(path(), s);
}

pub fn delete(time: &str) {
    let mut e = entries();
    e.retain(|(t, _)| t != time);
    write(&e);
    if let Some(f) = recording(time) {
        let _ = std::fs::remove_file(f);
    }
}

pub fn clear() {
    write(&[]);
    let _ = std::fs::remove_dir_all(recordings_dir());
}

pub fn push(h: &History, text: &str, pcm: &[f32]) {
    if h.limit == 0 {
        return;
    }
    let time = crate::util::now_string();
    let mut e = vec![(time.clone(), text.to_string())];
    e.extend(entries().into_iter().take(h.limit - 1));
    write(&e);
    if h.keep_recordings != "never" {
        save_wav(&time, pcm);
    }
    prune(h, &e);
}

fn save_wav(time: &str, pcm: &[f32]) {
    let _ = std::fs::create_dir_all(recordings_dir());
    let f = recordings_dir().join(format!("{}.wav", time.replace([':', ' '], "-")));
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

/// Deletes recordings past the retention period, or of entries no longer kept.
fn prune(h: &History, kept: &[(String, String)]) {
    let max_age = match h.keep_recordings.as_str() {
        "3d" => Some(3 * 86400),
        "2w" => Some(14 * 86400),
        "3m" => Some(90 * 86400),
        _ => None,
    };
    let keep: Vec<String> = kept.iter().map(|(t, _)| format!("{}.wav", t.replace([':', ' '], "-"))).collect();
    for f in std::fs::read_dir(recordings_dir()).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let old = max_age.is_some_and(|a| {
            f.metadata()
                .and_then(|m| m.modified())
                .map(|m| SystemTime::now().duration_since(m).unwrap_or_default() > Duration::from_secs(a))
                .unwrap_or(false)
        });
        let gone = h.keep_recordings == "never" || (max_age.is_none() && !keep.contains(&name));
        if old || gone {
            let _ = std::fs::remove_file(f.path());
        }
    }
}
