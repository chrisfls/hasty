//! What the pill looks like: one layout for every system, as plain shapes in
//! points. overlay/win.rs and overlay/unix.rs only draw them. After Handy's:
//! a row with the dot, the level and the time, or the work and what it is;
//! the live words open a card on the side away from the screen's edge.

use std::cell::RefCell;

use super::State;

/// Bars in the level meter.
pub const BARS: usize = 12;

const ROW: f32 = 40.0;
const REST_W: f32 = 208.0;
const OPEN_W: f32 = 392.0;
const PAD: f32 = 14.0;
const TEXT: f32 = 15.0;
const TEXT_LINE: f32 = 20.0;
/// Live words shown at once; older lines scroll away.
const TEXT_LINES: usize = 3;
const ADVICE: f32 = 12.5;
const ADVICE_LINE: f32 = 17.0;

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Anchor {
    Left,
    Center,
    Right,
}

#[derive(Debug)]
pub enum Shape {
    Disc { x: f32, y: f32, r: f32, c: Rgb },
    /// A rectangle with round corners.
    Bar { x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb },
    /// A line with round ends.
    Line { a: (f32, f32), b: (f32, f32), w: f32, c: Rgb },
    /// One line of text; `y` is its middle.
    Text { x: f32, y: f32, size: f32, strong: bool, c: Rgb, anchor: Anchor, s: String },
}

/// What to show.
pub struct View<'a> {
    pub state: State,
    /// The live words, kept while they are worked on.
    pub text: &'a str,
    /// The work, or the notice's title.
    pub label: &'a str,
    /// What to do about the notice.
    pub advice: &'a str,
    pub levels: &'a [f32; BARS],
    /// Seconds recorded; None while the microphone is not ready.
    pub secs: Option<u32>,
    /// Seconds since the pill appeared, for what moves.
    pub clock: f32,
    pub dark: bool,
    pub bottom: bool,
    pub rtl: bool,
    /// Whether the pointer is on the pill; None when it takes no clicks.
    pub pointer: Option<Option<(f32, f32)>>,
}

pub struct Frame {
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub back: Rgb,
    pub edge: Rgb,
    pub shapes: Vec<Shape>,
    /// The cancel button: its middle and radius.
    pub close: Option<(f32, f32, f32)>,
}

impl Frame {
    pub fn on_close(&self, x: f32, y: f32) -> bool {
        self.close.is_some_and(|(cx, cy, r)| (x - cx).powi(2) + (y - cy).powi(2) <= (r + 3.0).powi(2))
    }
}

struct Look {
    back: Rgb,
    edge: Rgb,
    text: Rgb,
    muted: Rgb,
    wash: Rgb,
    accent: Rgb,
    warn: Rgb,
}

const DARK: Look = Look {
    back: [28, 27, 31],
    edge: [62, 60, 68],
    text: [236, 234, 239],
    muted: [168, 165, 176],
    wash: [52, 50, 58],
    accent: [0xe0, 0x62, 0x9e],
    warn: [0xf0, 0xb0, 0x40],
};

const LIGHT: Look = Look {
    back: [252, 251, 253],
    edge: [212, 208, 218],
    text: [30, 28, 34],
    muted: [100, 96, 108],
    wash: [235, 232, 239],
    accent: [0xc2, 0x42, 0x7f],
    warn: [0xb4, 0x53, 0x09],
};

/// `measure(text, size, strong)` gives a width.
pub type Measure<'a> = &'a dyn Fn(&str, f32, bool) -> f32;

pub fn frame(v: &View, measure: Measure) -> Frame {
    let look = if v.dark { DARK } else { LIGHT };
    let mut f = Frame { w: REST_W, h: ROW, radius: ROW / 2.0, back: look.back, edge: look.edge, shapes: Vec::new(), close: None };
    if v.state == State::Notice {
        notice(v, &look, measure, &mut f);
    } else {
        session(v, &look, measure, &mut f);
    }
    if v.rtl {
        mirror(&mut f);
    }
    f
}

fn session(v: &View, look: &Look, measure: Measure, f: &mut Frame) {
    let recording = v.state == State::Recording;
    if !recording {
        f.w = (measure(v.label, 13.0, false) + 92.0).max(REST_W);
    }
    let mut lines = Vec::new();
    if !v.text.trim().is_empty() {
        f.w = f.w.max(OPEN_W);
        f.radius = 16.0;
        lines = wrap(v.text, TEXT, f.w - 2.0 * PAD, measure);
        lines.drain(..lines.len().saturating_sub(TEXT_LINES));
        f.h = ROW + 12.0 + TEXT_LINE * lines.len() as f32;
    }
    // The row stays at the edge of the screen; the words grow away from it.
    let (cy, top) = if v.bottom { (f.h - ROW / 2.0, 12.0) } else { (ROW / 2.0, ROW) };
    for (i, s) in lines.into_iter().enumerate() {
        f.shapes.push(Shape::Text { x: PAD, y: top + TEXT_LINE * (i as f32 + 0.5), size: TEXT, strong: false, c: look.text, anchor: Anchor::Left, s });
    }
    if recording {
        // Grey while the microphone sends nothing yet, or nothing at all.
        let hears = v.secs.is_some() && v.levels.iter().any(|l| *l > 0.0);
        if hears {
            let pulse = 0.5 + 0.5 * (v.clock * 3.3).cos();
            f.shapes.push(Shape::Disc { x: 18.0, y: cy, r: 6.5, c: mix(look.back, look.accent, 0.12 + 0.18 * pulse) });
        }
        f.shapes.push(Shape::Disc { x: 18.0, y: cy, r: 3.5, c: if hears { look.accent } else { look.muted } });
        let left = f.w / 2.0 - 8.0 - (BARS as f32 * 7.0 - 3.0) / 2.0;
        for (i, l) in v.levels.iter().enumerate() {
            let h = match v.secs {
                Some(_) => 3.0 + (l.sqrt() * 2.2).min(1.0) * 17.0,
                // A pulse from the middle says that the shortcut was heard.
                None => {
                    let out = (i as f32 - (BARS as f32 - 1.0) / 2.0).abs();
                    4.5 + 1.5 * ((v.clock / 0.9 - out * 0.08) * std::f32::consts::TAU).sin()
                }
            };
            f.shapes.push(Shape::Bar { x: left + i as f32 * 7.0, y: cy - h / 2.0, w: 4.0, h, r: 2.0, c: if hears { look.accent } else { look.muted } });
        }
        if let Some(secs) = v.secs {
            let s = format!("{}:{:02}", secs / 60, secs % 60);
            let x = if v.pointer.is_some() { f.w - 39.0 } else { f.w - 18.0 };
            f.shapes.push(Shape::Text { x, y: cy, size: 12.0, strong: false, c: look.muted, anchor: Anchor::Right, s });
        }
    } else {
        // A ring of dots, the newest the brightest.
        let at = (v.clock * 11.0) as usize;
        for i in 0..8 {
            let turn = i as f32 / 8.0 * std::f32::consts::TAU;
            let age = (at + 8 - i) % 8;
            let c = mix(look.back, look.accent, 1.0 - age as f32 * 0.115);
            f.shapes.push(Shape::Disc { x: 21.0 + 6.0 * turn.sin(), y: cy - 6.0 * turn.cos(), r: 1.5, c });
        }
        f.shapes.push(Shape::Text { x: f.w / 2.0, y: cy, size: 13.0, strong: false, c: look.text, anchor: Anchor::Center, s: v.label.into() });
    }
    if let Some(at) = v.pointer {
        let (x, r) = (f.w - 20.0, 11.0);
        f.close = Some((x, cy, r));
        let at = at.map(|(px, py)| (if v.rtl { f.w - px } else { px }, py));
        let over = at.is_some_and(|(px, py)| f.on_close(px, py));
        f.shapes.push(Shape::Disc { x, y: cy, r, c: if over { mix(look.back, look.accent, 0.35) } else { look.wash } });
        let c = if over { look.text } else { look.muted };
        f.shapes.push(Shape::Line { a: (x - 3.5, cy - 3.5), b: (x + 3.5, cy + 3.5), w: 1.5, c });
        f.shapes.push(Shape::Line { a: (x + 3.5, cy - 3.5), b: (x - 3.5, cy + 3.5), w: 1.5, c });
    }
}

fn notice(v: &View, look: &Look, measure: Measure, f: &mut Frame) {
    const LEFT: f32 = 40.0;
    let widest = OPEN_W - LEFT - PAD;
    let title = measure(v.label, 14.0, true);
    let advice = wrap(v.advice, ADVICE, widest, measure);
    let text = advice.iter().map(|l| measure(l, ADVICE, false)).fold(title, f32::max);
    f.w = (LEFT + text + PAD + 4.0).ceil().clamp(120.0, OPEN_W);
    if !advice.is_empty() {
        f.h = ROW + 6.0 + ADVICE_LINE * advice.len() as f32;
        f.radius = 16.0;
    }
    f.shapes.push(Shape::Disc { x: 21.0, y: 20.0, r: 8.0, c: look.warn });
    f.shapes.push(Shape::Line { a: (21.0, 16.2), b: (21.0, 20.4), w: 1.8, c: look.back });
    f.shapes.push(Shape::Disc { x: 21.0, y: 23.7, r: 1.1, c: look.back });
    f.shapes.push(Shape::Text { x: LEFT, y: 20.0, size: 14.0, strong: true, c: look.text, anchor: Anchor::Left, s: v.label.into() });
    for (i, s) in advice.into_iter().enumerate() {
        f.shapes.push(Shape::Text { x: LEFT, y: 32.0 + ADVICE_LINE * (i as f32 + 0.5), size: ADVICE, strong: false, c: look.muted, anchor: Anchor::Left, s });
    }
}

fn mirror(f: &mut Frame) {
    let w = f.w;
    for s in &mut f.shapes {
        match s {
            Shape::Disc { x, .. } => *x = w - *x,
            Shape::Bar { x, w: own, .. } => *x = w - *x - *own,
            Shape::Line { a, b, .. } => (a.0, b.0) = (w - a.0, w - b.0),
            Shape::Text { x, anchor, .. } => {
                *x = w - *x;
                *anchor = match anchor {
                    Anchor::Left => Anchor::Right,
                    Anchor::Right => Anchor::Left,
                    Anchor::Center => Anchor::Center,
                };
            }
        }
    }
    if let Some((x, ..)) = &mut f.close {
        *x = w - *x;
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0.0, 1.0)) as u8)
}

/// Whether a line may break before `c` with no space there.
fn breaks_anywhere(c: char) -> bool {
    matches!(c, '\u{0E00}'..='\u{0E7F}' | '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

/// `text` in lines no wider than `max`. It always breaks from the start, so
/// that words added at the end leave the lines before them alone.
fn wrap(text: &str, size: f32, max: f32, measure: Measure) -> Vec<String> {
    type Last = (String, [f32; 3], Vec<String>);
    // The same words are as wide as this on one screen, and not on another.
    let key = [size, max, measure("Handgloves", size, false)];
    thread_local!(static LAST: RefCell<Option<Last>> = const { RefCell::new(None) });
    let hit = LAST.with_borrow(|l| l.as_ref().filter(|(t, k, _)| t == text && *k == key).map(|(.., lines)| lines.clone()));
    if let Some(lines) = hit {
        return lines;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut add = |piece: &str| {
        let longer = format!("{line}{piece}");
        if line.is_empty() || measure(longer.trim_end(), size, false) <= max {
            line = longer;
        } else {
            lines.push(line.trim_end().to_string());
            line = piece.trim_start().to_string();
        }
        // A piece wider than a line breaks where it has to.
        while measure(line.trim_end(), size, false) > max {
            let mut n = line.chars().count();
            let cut = |n: usize| line.chars().take(n).collect::<String>();
            while n > 1 && measure(&cut(n), size, false) > max {
                n -= 1;
            }
            let head = cut(n);
            let rest = line[head.len()..].to_string();
            if rest.is_empty() {
                break;
            }
            lines.push(head);
            line = rest;
        }
    };
    let mut piece = String::new();
    for c in text.chars() {
        let after_space = piece.ends_with(char::is_whitespace) && !c.is_whitespace();
        if !piece.is_empty() && (after_space || breaks_anywhere(c)) {
            add(&std::mem::take(&mut piece));
        }
        piece.push(if c.is_whitespace() { ' ' } else { c });
    }
    if !piece.is_empty() {
        add(&piece);
    }
    if !line.trim().is_empty() {
        lines.push(line.trim_end().to_string());
    }
    LAST.set(Some((text.to_string(), key, lines.clone())));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seven(s: &str, _: f32, _: bool) -> f32 {
        s.chars().count() as f32 * 7.0
    }

    fn view(state: State) -> View<'static> {
        View { state, text: "", label: "", advice: "", levels: &[0.1; BARS], secs: Some(65), clock: 1.0, dark: true, bottom: true, rtl: false, pointer: Some(None) }
    }

    #[test]
    fn wraps_without_moving_earlier_lines() {
        let max = 70.0;
        assert_eq!(wrap("one two three four", 15.0, max, &seven), ["one two", "three four"]);
        assert_eq!(wrap("one two three four five", 15.0, max, &seven), ["one two", "three four", "five"]);
        assert_eq!(wrap("abcdefghijklmnop", 15.0, max, &seven), ["abcdefghij", "klmnop"]);
        assert_eq!(wrap("今天天气很好我们去公园吧", 15.0, max, &seven).concat(), "今天天气很好我们去公园吧");
        assert!(wrap(" ", 15.0, max, &seven).is_empty());
    }

    #[test]
    fn words_grow_away_from_the_edge() {
        let row = |f: &Frame| f.close.unwrap().1;
        let words = "word ".repeat(60);
        let mut v = view(State::Recording);
        let small = frame(&v, &seven);
        assert_eq!((small.w, small.h), (REST_W, ROW));
        v.text = &words;
        let up = frame(&v, &seven);
        assert_eq!(up.h, ROW + 12.0 + 3.0 * TEXT_LINE);
        assert_eq!(row(&up), up.h - ROW / 2.0);
        v.bottom = false;
        assert_eq!(row(&frame(&v, &seven)), ROW / 2.0);
    }

    #[test]
    fn says_when_the_microphone_is_ready() {
        let accent = |v: &View| frame(v, &seven).shapes.iter().any(|s| matches!(s, Shape::Bar { c, .. } if *c == DARK.accent));
        let mut v = view(State::Recording);
        assert!(accent(&v));
        v.secs = None;
        assert!(!accent(&v));
    }

    #[test]
    fn everything_stays_inside() {
        let words = "word ".repeat(60);
        for state in [State::Recording, State::Transcribing, State::Notice] {
            for (text, advice, rtl) in [("", "", false), (words.as_str(), words.as_str(), false), (words.as_str(), "", true)] {
                let v = View { text, advice, rtl, label: "Something to say", ..view(state) };
                let f = frame(&v, &seven);
                for s in &f.shapes {
                    let (l, r, t, b) = match s {
                        Shape::Disc { x, y, r, .. } => (x - r, x + r, y - r, y + r),
                        Shape::Bar { x, y, w, h, .. } => (*x, x + w, *y, y + h),
                        Shape::Line { a, b, .. } => (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1)),
                        Shape::Text { x, y, size, strong, anchor, s, .. } => {
                            let w = seven(s, *size, *strong);
                            let l = match anchor {
                                Anchor::Left => *x,
                                Anchor::Center => x - w / 2.0,
                                Anchor::Right => x - w,
                            };
                            (l, l + w, y - size / 2.0, y + size / 2.0)
                        }
                    };
                    assert!(l >= 0.0 && r <= f.w && t >= 0.0 && b <= f.h, "{state:?} {s:?} in {}x{}", f.w, f.h);
                }
            }
        }
    }
}
