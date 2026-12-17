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

/// Replaces the text of the entry stamped `time`.
pub fn set_text(time: &str, text: &str) {
    let mut e = entries();
    if let Some(x) = e.iter_mut().find(|(t, _)| t == time) {
        x.1 = text.to_string();
        write(&e);
    }
}

/// Transcribes a .wav with the current settings in a child `hasty transcribe`,
/// so the settings panel never loads a model itself.
pub fn transcribe_file(wav: &std::path::Path) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("transcribe").arg(wav);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().last().unwrap_or("transcription failed").to_string())
    }
}

fn starred_path() -> PathBuf {
    Config::dir().join("starred.txt")
}

/// Times of the starred entries, which are never pruned.
pub fn starred() -> std::collections::HashSet<String> {
    std::fs::read_to_string(starred_path()).unwrap_or_default().lines().map(str::to_string).collect()
}

pub fn set_starred(time: &str, on: bool) {
    let mut s = starred();
    if on {
        s.insert(time.to_string());
    } else {
        s.remove(time);
    }
    let mut v: Vec<String> = s.into_iter().collect();
    v.sort();
    let _ = std::fs::write(starred_path(), v.iter().map(|t| format!("{t}\n")).collect::<String>());
}

pub fn delete(time: &str) {
    let mut e = entries();
    e.retain(|(t, _)| t != time);
    write(&e);
    set_starred(time, false);
    if let Some(f) = recording(time) {
        let _ = std::fs::remove_file(f);
    }
}

pub fn clear() {
    write(&[]);
    let _ = std::fs::remove_file(starred_path());
    let _ = std::fs::remove_dir_all(recordings_dir());
}

pub fn push(h: &History, text: &str, pcm: &[f32]) {
    if h.limit == 0 {
        return;
    }
    let time = crate::util::now_string();
    let e = keep(time.clone(), text, entries(), h.limit, &starred());
    write(&e);
    if h.keep_recordings != "never" {
        save_wav(&time, pcm);
    }
    prune(h, &e);
}

/// Adds a transcript with no recording, such as one from a transcribed file.
pub fn push_text(h: &History, text: &str) {
    if h.limit == 0 {
        return;
    }
    let e = keep(crate::util::now_string(), text, entries(), h.limit, &starred());
    write(&e);
    prune(h, &e);
}

/// The new entry first, then older ones up to `limit`; starred ones always stay.
fn keep(time: String, text: &str, old: Vec<(String, String)>, limit: usize, starred: &std::collections::HashSet<String>) -> Vec<(String, String)> {
    let mut e = vec![(time, text.to_string())];
    let mut plain = 1;
    for x in old {
        if starred.contains(&x.0) {
            e.push(x);
        } else if plain < limit {
            plain += 1;
            e.push(x);
        }
    }
    e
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
    let wav = |t: &str| format!("{}.wav", t.replace([':', ' '], "-"));
    let keep: Vec<String> = kept.iter().map(|(t, _)| wav(t)).collect();
    let stars: Vec<String> = starred().iter().map(|t| wav(t)).collect();
    for f in std::fs::read_dir(recordings_dir()).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if stars.contains(&name) {
            continue;
        }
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

#[cfg(test)]
mod tests {
    #[test]
    fn starred_entries_survive_the_limit() {
        let old: Vec<(String, String)> = (0..5).map(|i| (format!("t{i}"), format!("x{i}"))).collect();
        let stars = ["t4".to_string()].into_iter().collect();
        let e = super::keep("new".into(), "n", old, 3, &stars);
        let times: Vec<&str> = e.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(times, ["new", "t0", "t1", "t4"]);
    }
}
