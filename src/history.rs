//! Last N transcripts in %APPDATA%\lesto\history.txt, newest first.
//! One entry per line: "<local time>\t<text with \n and \\ escaped>".

use crate::config::Config;

fn path() -> std::path::PathBuf {
    Config::dir().join("history.txt")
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

pub fn push(limit: usize, text: &str) {
    if limit == 0 {
        return;
    }
    let mut lines = vec![format!("{}\t{}", crate::util::now_string(), escape(text))];
    lines.extend(
        std::fs::read_to_string(path())
            .unwrap_or_default()
            .lines()
            .take(limit - 1)
            .map(String::from),
    );
    let _ = std::fs::write(path(), lines.join("\n") + "\n");
}
