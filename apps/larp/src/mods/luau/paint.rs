//! [nvfix] What scripts draw with `vise.ui` in their HUD callbacks, rastered on the CPU into one
//! picture around it: rectangles (rounded, outlined, with a gradient), lines, text in a TrueType
//! font, pictures and canvases, under clip rectangles. Pixels of the output, channels 0..1, as
//! VISE 1.2.1 gives them to its ImGui draw list (MIT, letilav0); edges are anti-aliased.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use ab_glyph::{Font as _, FontVec, GlyphId, PxScale, ScaleFont as _, point};

/// A font at a size.
pub(crate) struct Font {
    font: FontVec,
    px: f32,
    /// Glyphs rastered at a whole pixel: left, top (from the baseline), width, height, coverage.
    glyphs: Mutex<HashMap<GlyphId, Option<Glyph>>>,
}

#[derive(Clone)]
struct Glyph {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    cover: Arc<[u8]>,
}

impl Font {
    pub(crate) fn from_bytes(bytes: Vec<u8>, px: f32) -> Option<Font> {
        let font = FontVec::try_from_vec(bytes).ok()?;
        Some(Font { font, px: px.clamp(1.0, 512.0), glyphs: Mutex::new(HashMap::new()) })
    }

    pub(crate) fn from_file(path: &Path, px: f32) -> Option<Font> {
        let bytes = std::fs::read(path).ok().filter(|b| b.len() <= 64 * 1024 * 1024)?;
        Font::from_bytes(bytes, px)
    }

    pub(crate) fn px(&self) -> f32 {
        self.px
    }

    fn scaled(&self) -> ab_glyph::PxScaleFont<&FontVec> {
        self.font.as_scaled(PxScale::from(self.px))
    }

    /// The height of a line (ImGui's: the font's size).
    fn line(&self) -> f32 {
        self.px
    }

    /// Each glyph of `text` with its pen position from the text's top left (lines by `\n`).
    fn layout(&self, text: &str) -> Vec<(GlyphId, f32, f32)> {
        let s = self.scaled();
        let mut out = Vec::with_capacity(text.len());
        let (mut x, mut y) = (0.0f32, s.ascent());
        let mut last: Option<GlyphId> = None;
        for c in text.chars() {
            if c == '\n' {
                x = 0.0;
                y += self.line();
                last = None;
                continue;
            }
            if c.is_control() {
                continue;
            }
            let id = s.glyph_id(c);
            if let Some(p) = last {
                x += s.kern(p, id);
            }
            out.push((id, x, y));
            x += s.h_advance(id);
            last = Some(id);
        }
        out
    }

    /// `text`'s width and height in pixels (height: its lines times the size).
    pub(crate) fn measure(&self, text: &str) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, 0.0);
        }
        let s = self.scaled();
        let (mut widest, mut x, mut lines) = (0.0f32, 0.0f32, 1u32);
        let mut last: Option<GlyphId> = None;
        for c in text.chars() {
            if c == '\n' {
                widest = widest.max(x);
                x = 0.0;
                lines += 1;
                last = None;
                continue;
            }
            if c.is_control() {
                continue;
            }
            let id = s.glyph_id(c);
            if let Some(p) = last {
                x += s.kern(p, id);
            }
            x += s.h_advance(id);
            last = Some(id);
        }
        (widest.max(x).ceil(), self.line() * lines as f32)
    }

    fn glyph(&self, id: GlyphId) -> Option<Glyph> {
        let mut cache = self.glyphs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(g) = cache.get(&id) {
            return g.clone();
        }
        let g = self.font.outline_glyph(id.with_scale_and_position(PxScale::from(self.px), point(0.0, 0.0))).and_then(|o| {
            let b = o.px_bounds();
            let (width, height) = (b.width() as u32, b.height() as u32);
            if width == 0 || height == 0 || width > 1024 || height > 1024 {
                return None;
            }
            let mut cover = vec![0u8; (width * height) as usize];
            o.draw(|x, y, c| {
                if let Some(p) = cover.get_mut((y * width + x) as usize) {
                    *p = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            });
            Some(Glyph { left: b.min.x as i32, top: b.min.y as i32, width, height, cover: cover.into() })
        });
        if cache.len() < 4096 {
            cache.insert(id, g.clone());
        }
        g
    }
}

/// A picture: straight RGBA from the top, as a file or a canvas gives it.
pub(crate) struct Image {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Premultiplied.
    pixels: Vec<[u8; 4]>,
}

impl Image {
    pub(crate) fn from_rgba(width: u32, height: u32, rgba: &[u8], stride: usize) -> Option<Image> {
        if width == 0 || height == 0 || stride < width as usize * 4 || rgba.len() < stride * (height as usize - 1) + width as usize * 4 {
            return None;
        }
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height as usize {
            for t in rgba[y * stride..y * stride + width as usize * 4].chunks_exact(4) {
                let a = u32::from(t[3]);
                let m = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
                pixels.push([m(t[0]), m(t[1]), m(t[2]), t[3]]);
            }
        }
        Some(Image { width, height, pixels })
    }

    /// Bilinear, premultiplied, at `u, v` in texels (centres at .5).
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (w, h) = (self.width as i32, self.height as i32);
        let (fx, fy) = (u - 0.5, v - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let at = |x: i32, y: i32| {
            let p = self.pixels[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
            p.map(f32::from)
        };
        let (x0, y0) = (x0 as i32, y0 as i32);
        let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * tx;
            let bottom = c[i] + (d[i] - c[i]) * tx;
            (top + (bottom - top) * ty) / 255.0
        })
    }
}

/// A shared font or picture, equal to another when it is the same one.
pub(crate) struct Shared<T>(pub(crate) Arc<T>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(Arc::clone(&self.0))
    }
}

impl<T> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> std::fmt::Debug for Shared<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Shared({:p})", Arc::as_ptr(&self.0))
    }
}

pub(crate) type Rgba = [f32; 4];

/// One thing drawn, in output pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Op {
    Rect { x: f32, y: f32, w: f32, h: f32, c: Rgba, round: f32 },
    Outline { x: f32, y: f32, w: f32, h: f32, c: Rgba, round: f32, thick: f32 },
    /// `vertical`: from the top (c0) to the bottom (c1); else left to right.
    Gradient { x: f32, y: f32, w: f32, h: f32, c0: Rgba, c1: Rgba, vertical: bool },
    Line { x1: f32, y1: f32, x2: f32, y2: f32, c: Rgba, thick: f32 },
    /// `x, y` the text's top left.
    Text { x: f32, y: f32, text: String, font: Shared<Font>, c: Rgba },
    Image { x: f32, y: f32, w: f32, h: f32, image: Shared<Image>, c: Rgba, uv: [f32; 4] },
    /// What is drawn after it is cut to `x, y, w, h` (none: the whole output).
    Clip(Option<[f32; 4]>),
}

/// What was painted: where its top left goes on the output, its size, premultiplied RGBA.
pub(crate) struct Painted {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<[u8; 4]>,
}

/// `[left, top, right, bottom]`, whole pixels.
type Bounds = [i32; 4];

fn meet(a: Bounds, b: Bounds) -> Bounds {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

fn empty(b: Bounds) -> bool {
    b[2] <= b[0] || b[3] <= b[1]
}

fn finite(v: &[f32]) -> bool {
    v.iter().all(|x| x.is_finite() && x.abs() < 1.0e7)
}

fn around(x: f32, y: f32, w: f32, h: f32, pad: f32) -> Bounds {
    [(x - pad).floor() as i32, (y - pad).floor() as i32, (x + w + pad).ceil() as i32, (y + h + pad).ceil() as i32]
}

/// Where `op` draws, before clipping.
fn reach(op: &Op) -> Option<Bounds> {
    let b = match op {
        Op::Rect { x, y, w, h, .. } | Op::Gradient { x, y, w, h, .. } | Op::Image { x, y, w, h, .. } => {
            finite(&[*x, *y, *w, *h]).then(|| around(*x, *y, *w, *h, 1.0))?
        }
        Op::Outline { x, y, w, h, thick, .. } => finite(&[*x, *y, *w, *h, *thick]).then(|| around(*x, *y, *w, *h, thick + 1.0))?,
        Op::Line { x1, y1, x2, y2, thick, .. } => {
            finite(&[*x1, *y1, *x2, *y2, *thick]).then(|| around(x1.min(*x2), y1.min(*y2), (x2 - x1).abs(), (y2 - y1).abs(), thick + 1.0))?
        }
        Op::Text { x, y, text, font, .. } => {
            let (w, h) = font.0.measure(text);
            finite(&[*x, *y]).then(|| around(*x, *y, w, h, font.0.px() * 0.5 + 2.0))?
        }
        Op::Clip(_) => return None,
    };
    (!empty(b)).then_some(b)
}

struct Target {
    bounds: Bounds,
    width: usize,
    rgba: Vec<[u8; 4]>,
}

impl Target {
    /// Lays `c` (straight, premultiplied by nothing) at `cover` over the pixel at output `x, y`.
    #[inline]
    fn over(&mut self, x: i32, y: i32, c: Rgba, cover: f32) {
        let a = c[3] * cover;
        if a <= 0.0 {
            return;
        }
        let i = (y - self.bounds[1]) as usize * self.width + (x - self.bounds[0]) as usize;
        let p = &mut self.rgba[i];
        let keep = 1.0 - a.min(1.0);
        for k in 0..3 {
            p[k] = (c[k] * a * 255.0 + f32::from(p[k]) * keep).round().clamp(0.0, 255.0) as u8;
        }
        p[3] = (a.min(1.0) * 255.0 + f32::from(p[3]) * keep).round().clamp(0.0, 255.0) as u8;
    }

    /// Lays a premultiplied colour over the pixel.
    #[inline]
    fn over_pre(&mut self, x: i32, y: i32, c: Rgba) {
        if c[3] <= 0.0 {
            return;
        }
        let i = (y - self.bounds[1]) as usize * self.width + (x - self.bounds[0]) as usize;
        let p = &mut self.rgba[i];
        let keep = 1.0 - c[3].min(1.0);
        for k in 0..4 {
            p[k] = (c[k] * 255.0 + f32::from(p[k]) * keep).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Signed distance from `p` to a box at `x, y, w, h` with corners of `r` (negative inside).
#[inline]
fn rounded_box(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (hw, hh) = (w * 0.5, h * 0.5);
    let r = r.clamp(0.0, hw.min(hh));
    let (qx, qy) = ((px - (x + hw)).abs() - hw + r, (py - (y + hh)).abs() - hh + r);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    outside + qx.max(qy).min(0.0) - r
}

#[inline]
fn cover_of(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn lerp(a: Rgba, b: Rgba, t: f32) -> Rgba {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Paints `ops` for an output of `size`: none when nothing shows.
pub(crate) fn paint(ops: &[Op], (out_w, out_h): (u32, u32)) -> Option<Painted> {
    let screen: Bounds = [0, 0, out_w as i32, out_h as i32];
    // Each op's reach, under its clip.
    let mut clip = screen;
    let mut placed: Vec<(usize, Bounds)> = Vec::with_capacity(ops.len());
    for (i, op) in ops.iter().enumerate() {
        if let Op::Clip(c) = op {
            clip = match c {
                Some([x, y, w, h]) if finite(&[*x, *y, *w, *h]) => meet(screen, [x.floor() as i32, y.floor() as i32, (x + w).ceil() as i32, (y + h).ceil() as i32]),
                Some(_) => [0, 0, 0, 0],
                None => screen,
            };
            continue;
        }
        if let Some(b) = reach(op) {
            let b = meet(b, clip);
            if !empty(b) {
                placed.push((i, b));
            }
        }
    }
    let all = placed.iter().map(|p| p.1).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
    let width = (all[2] - all[0]) as usize;
    let height = (all[3] - all[1]) as usize;
    let mut t = Target { bounds: all, width, rgba: vec![[0; 4]; width * height] };
    for (i, b) in placed {
        draw(&mut t, &ops[i], b);
    }
    Some(Painted { x: all[0] as u32, y: all[1] as u32, width: width as u32, height: height as u32, rgba: t.rgba })
}

fn draw(t: &mut Target, op: &Op, b: Bounds) {
    match op {
        Op::Rect { x, y, w, h, c, round } => {
            let (w, h) = (w.max(0.0), h.max(0.0));
            let inner = [(x + round + 1.0).ceil() as i32, (y + round + 1.0).ceil() as i32, (x + w - round - 1.0).floor() as i32, (y + h - round - 1.0).floor() as i32];
            for py in b[1]..b[3] {
                for px in b[0]..b[2] {
                    let cover = if px >= inner[0] && px < inner[2] && py >= inner[1] && py < inner[3] {
                        1.0
                    } else {
                        cover_of(rounded_box(px as f32 + 0.5, py as f32 + 0.5, *x, *y, w, h, *round))
                    };
                    t.over(px, py, *c, cover);
                }
            }
        }
        Op::Outline { x, y, w, h, c, round, thick } => {
            let thick = thick.max(0.5);
            for py in b[1]..b[3] {
                for px in b[0]..b[2] {
                    let d = rounded_box(px as f32 + 0.5, py as f32 + 0.5, x + 0.5, y + 0.5, w - 1.0, h - 1.0, *round);
                    let cover = cover_of(d.abs() - thick * 0.5);
                    t.over(px, py, *c, cover);
                }
            }
        }
        Op::Gradient { x, y, w, h, c0, c1, vertical } => {
            for py in b[1]..b[3] {
                for px in b[0]..b[2] {
                    let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                    let k = if *vertical { (fy - y) / h.max(1.0e-3) } else { (fx - x) / w.max(1.0e-3) };
                    let cover = cover_of(rounded_box(fx, fy, *x, *y, *w, *h, 0.0));
                    t.over(px, py, lerp(*c0, *c1, k.clamp(0.0, 1.0)), cover);
                }
            }
        }
        Op::Line { x1, y1, x2, y2, c, thick } => {
            let (dx, dy) = (x2 - x1, y2 - y1);
            let len2 = dx * dx + dy * dy;
            let half = thick.max(0.5) * 0.5;
            for py in b[1]..b[3] {
                for px in b[0]..b[2] {
                    let (fx, fy) = (px as f32 + 0.5 - x1, py as f32 + 0.5 - y1);
                    let k = if len2 > 0.0 { ((fx * dx + fy * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                    let d = (fx - dx * k).hypot(fy - dy * k) - half;
                    t.over(px, py, *c, cover_of(d));
                }
            }
        }
        Op::Text { x, y, text, font, c } => {
            let font = &font.0;
            for (id, gx, gy) in font.layout(text) {
                let Some(g) = font.glyph(id) else { continue };
                let left = (x + gx).round() as i32 + g.left;
                let top = (y + gy).round() as i32 + g.top;
                let gb = meet(b, [left, top, left + g.width as i32, top + g.height as i32]);
                for py in gb[1]..gb[3] {
                    let row = (py - top) as usize * g.width as usize;
                    for px in gb[0]..gb[2] {
                        let cover = g.cover[row + (px - left) as usize];
                        if cover > 0 {
                            t.over(px, py, *c, f32::from(cover) / 255.0);
                        }
                    }
                }
            }
        }
        Op::Image { x, y, w, h, image, c, uv } => {
            let img = &image.0;
            if *w <= 0.0 || *h <= 0.0 {
                return;
            }
            let (iw, ih) = (img.width as f32, img.height as f32);
            for py in b[1]..b[3] {
                for px in b[0]..b[2] {
                    let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                    let cover = cover_of(rounded_box(fx, fy, *x, *y, *w, *h, 0.0));
                    if cover <= 0.0 {
                        continue;
                    }
                    let (s, q) = ((fx - x) / w, (fy - y) / h);
                    let u = (uv[0] + (uv[2] - uv[0]) * s) * iw;
                    let v = (uv[1] + (uv[3] - uv[1]) * q) * ih;
                    let p = img.sample(u, v);
                    let k = c[3] * cover;
                    t.over_pre(px, py, [p[0] * c[0] * k, p[1] * c[1] * k, p[2] * c[2] * k, p[3] * k]);
                }
            }
        }
        Op::Clip(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system_font(px: f32) -> Option<Shared<Font>> {
        Font::from_file(Path::new("C:/Windows/Fonts/segoeui.ttf"), px).map(|f| Shared(Arc::new(f)))
    }

    #[test]
    fn a_rect_is_painted_where_it_is() {
        let ops = [Op::Rect { x: 10.0, y: 20.0, w: 30.0, h: 10.0, c: [1.0, 0.0, 0.0, 1.0], round: 0.0 }];
        let p = paint(&ops, (100, 100)).unwrap();
        assert!(p.x <= 10 && p.y <= 20 && p.x + p.width >= 40 && p.y + p.height >= 30);
        let at = |x: u32, y: u32| p.rgba[((y - p.y) * p.width + (x - p.x)) as usize];
        assert_eq!(at(20, 25), [255, 0, 0, 255]);
        assert_eq!(at(p.x, p.y)[3], 0, "outside the rect is clear");
    }

    #[test]
    fn half_alpha_is_premultiplied_and_clips_cut() {
        let ops = [
            Op::Clip(Some([0.0, 0.0, 5.0, 5.0])),
            Op::Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0, c: [0.0, 0.0, 1.0, 0.5], round: 0.0 },
        ];
        let p = paint(&ops, (100, 100)).unwrap();
        assert_eq!((p.width, p.height), (5, 5));
        assert_eq!(p.rgba[12], [0, 0, 128, 128]);
        assert!(paint(&[], (100, 100)).is_none());
        assert!(paint(&[Op::Rect { x: 200.0, y: 0.0, w: 5.0, h: 5.0, c: [1.0; 4], round: 0.0 }], (100, 100)).is_none());
    }

    #[test]
    fn rounded_corners_are_clear_and_lines_reach() {
        let ops = [Op::Rect { x: 0.0, y: 0.0, w: 40.0, h: 40.0, c: [1.0; 4], round: 12.0 }];
        let p = paint(&ops, (100, 100)).unwrap();
        assert_eq!(p.rgba[0][3], 0);
        assert_eq!(p.rgba[(20 * p.width + 20) as usize][3], 255);
        let line = [Op::Line { x1: 0.0, y1: 5.0, x2: 50.0, y2: 5.0, c: [1.0; 4], thick: 2.0 }];
        let p = paint(&line, (100, 100)).unwrap();
        assert!(p.width >= 50);
    }

    #[test]
    fn images_are_sampled_and_tinted() {
        let img = Image::from_rgba(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255], 8).unwrap();
        let ops = [Op::Image { x: 0.0, y: 0.0, w: 20.0, h: 10.0, image: Shared(Arc::new(img)), c: [1.0; 4], uv: [0.0, 0.0, 1.0, 1.0] }];
        let p = paint(&ops, (100, 100)).unwrap();
        let left = p.rgba[(5 * p.width + 1) as usize];
        let right = p.rgba[(5 * p.width + 18) as usize];
        assert!(left[0] > 200 && left[2] < 50, "{left:?}");
        assert!(right[2] > 200 && right[0] < 50, "{right:?}");
    }

    #[test]
    fn text_is_measured_and_painted() {
        let Some(font) = system_font(17.0) else { return };
        let (w, h) = font.0.measure("Vice Mobile");
        assert!(w > 40.0 && w < 200.0, "{w}");
        assert_eq!(h, 17.0);
        assert_eq!(font.0.measure("a\nb").1, 34.0);
        let ops = [Op::Text { x: 5.0, y: 5.0, text: "Hi".into(), font, c: [1.0; 4] }];
        let p = paint(&ops, (100, 100)).unwrap();
        let most = p.rgba.iter().map(|px| px[3]).max().unwrap_or(0);
        assert!(most > 160, "{most}");
    }
}
