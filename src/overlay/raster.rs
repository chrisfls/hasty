//! Shapes to pixels with soft edges, by their distance to each pixel: the tray
//! icon on every system, and the pill on Windows.

use super::view::{Rgb, Shape};

/// RGBA, not premultiplied, `scale` pixels a point.
pub struct Canvas {
    pub px: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub scale: f32,
}

impl Canvas {
    pub fn new(w: usize, h: usize, scale: f32) -> Canvas {
        Canvas { px: vec![0; w * h * 4], w, h, scale }
    }

    /// Draws a shape; text is up to the caller.
    pub fn draw(&mut self, s: &Shape) {
        let k = self.scale;
        match *s {
            Shape::Disc { x, y, r, c } => {
                let (x, y, r) = (x * k, y * k, r * k);
                self.fill([x - r, y - r, x + r, y + r], c, |px, py| (px - x).hypot(py - y) - r);
            }
            Shape::Bar { x, y, w, h, r, c } => {
                let b = [x * k, y * k, (x + w) * k, (y + h) * k];
                self.fill(b, c, |px, py| round_rect(px, py, b, r * k));
            }
            Shape::Line { a, b, w, c } => {
                let (ax, ay, bx, by, r) = (a.0 * k, a.1 * k, b.0 * k, b.1 * k, w * k / 2.0);
                let len = ((bx - ax).powi(2) + (by - ay).powi(2)).max(1e-6);
                self.fill([ax.min(bx) - r, ay.min(by) - r, ax.max(bx) + r, ay.max(by) + r], c, |px, py| {
                    let t = (((px - ax) * (bx - ax) + (py - ay) * (by - ay)) / len).clamp(0.0, 1.0);
                    (px - ax - t * (bx - ax)).hypot(py - ay - t * (by - ay)) - r
                });
            }
            Shape::Text { .. } => {}
        }
    }

    fn fill(&mut self, b: [f32; 4], c: Rgb, away: impl Fn(f32, f32) -> f32) {
        let (x0, y0) = ((b[0] - 1.0).max(0.0) as usize, (b[1] - 1.0).max(0.0) as usize);
        let (x1, y1) = (((b[2] + 2.0).max(0.0) as usize).min(self.w), ((b[3] + 2.0).max(0.0) as usize).min(self.h));
        for y in y0..y1 {
            for x in x0..x1 {
                let a = (0.5 - away(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if a > 0.0 {
                    let p = &mut self.px[(y * self.w + x) * 4..][..4];
                    let under = p[3] as f32 / 255.0;
                    let all = a + under * (1.0 - a);
                    for i in 0..3 {
                        p[i] = ((c[i] as f32 * a + p[i] as f32 * under * (1.0 - a)) / all).round() as u8;
                    }
                    p[3] = (all * 255.0).round() as u8;
                }
            }
        }
    }
}

/// The distance from a point to a rectangle with round corners; negative inside.
pub fn round_rect(px: f32, py: f32, b: [f32; 4], r: f32) -> f32 {
    let r = r.min((b[2] - b[0]) / 2.0).min((b[3] - b[1]) / 2.0);
    let dx = (px - (b[0] + b[2]) / 2.0).abs() - (b[2] - b[0]) / 2.0 + r;
    let dy = (py - (b[1] + b[3]) / 2.0).abs() - (b[3] - b[1]) / 2.0 + r;
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}
