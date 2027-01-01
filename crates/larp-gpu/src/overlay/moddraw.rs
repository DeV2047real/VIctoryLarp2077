//! [nvfix] What a mod draws over the game (ViceHook's `drawRect` and `drawText`, which Refuel's
//! fuel gauge uses): a list of rectangles and texts in the window's 0..1 coordinates, rastered
//! with the overlay's canvas into one picture around them, in a place of its own under the
//! runner's panels. ViceHook's rules (after VISE 1.2.1's compat layer, MIT): colours 0xRRGGBBAA,
//! a text's size times the window's height is its size in pixels, its `y` its top and its `x` its
//! left end, middle or right end (align 0, 1, 2).
//!
//! Over that list goes a picture the Luau scripts' HUD painted ([`show_layer`], `vise.ui`), in
//! the same place.

use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicU64, Ordering};

use larp_overlay::text::{Face, TextStyle};
use larp_overlay::{Canvas, Picture, Point, Rect, Rgb, Size};

/// One thing drawn.
#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    Rect { x: f32, y: f32, w: f32, h: f32, rgba: u32 },
    Text { text: String, x: f32, y: f32, size: f32, rgba: u32, align: i32 },
}

/// The output's size at the last drawing (width high, height low; 0 none yet).
static OUTPUT: AtomicU64 = AtomicU64::new(0);

fn output() -> (f32, f32) {
    let (w, h) = output_size();
    (w as f32, h as f32)
}

/// The output's size in pixels at the last drawing (1920 x 1080 before there was one).
pub fn output_size() -> (u32, u32) {
    let o = OUTPUT.load(Ordering::Relaxed);
    if o == 0 { (1920, 1080) } else { ((o >> 32) as u32, (o & 0xFFFF_FFFF) as u32) }
}

/// A picture painted for an output of `output`: where its top left goes, its size and its pixels
/// (RGBA from the top, premultiplied display values).
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub output: (u32, u32),
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<[u8; 4]>,
}

/// What is shown: the list, and the layer over it.
static SHOWN: Mutex<(Option<Arc<Vec<Draw>>>, Option<Arc<Layer>>)> = Mutex::new((None, None));

/// How far a text's baseline is below its top, of its size (the overlay's face's ascent).
const ASCENT: f32 = 0.8;
/// How tall a line of text is, of its size.
const LINE: f32 = 1.25;

fn style(px: f32) -> TextStyle {
    TextStyle::new(Face::SemiBold, px)
}

fn px(size: f32, height: f32) -> f32 {
    (size * height).max(6.0)
}

/// ViceHook's `getTextWidth`: `text`'s width at `size`, as a fraction of the window's width.
pub fn text_width(text: &str, size: f32) -> f32 {
    if text.is_empty() || !size.is_finite() || size <= 0.0 || size > 1.0e6 {
        return 0.0;
    }
    let (w, h) = output();
    larp_overlay::text::measure(text, style(px(size, h))) / w
}

/// Where `draw` lands on an output of `w` x `h`, in pixels: left, top, right, bottom.
fn bounds(draw: &Draw, (w, h): (f32, f32)) -> Option<[f32; 4]> {
    let b = match draw {
        Draw::Rect { x, y, w: dw, h: dh, .. } => [x * w, y * h, (x + dw) * w, (y + dh) * h],
        Draw::Text { text, x, y, size, align, .. } => {
            let px = px(*size, h);
            let width = larp_overlay::text::measure(text, style(px));
            let left = x * w - match align {
                1 => width / 2.0,
                2 => width,
                _ => 0.0,
            };
            [left, y * h, left + width, y * h + px * LINE]
        }
    };
    b.iter().all(|v| v.is_finite()).then_some(b)
}

fn colour(rgba: u32) -> (Rgb, u8) {
    let [r, g, b, a] = rgba.to_be_bytes();
    (Rgb([r, g, b]), a)
}

/// The list rastered for an output of `size`: its picture and where its top left goes.
fn picture(draws: &[Draw], (width, height): (u32, u32)) -> Option<(Picture, u32, u32)> {
    let out = (width as f32, height as f32);
    let boxes: Vec<[f32; 4]> = draws.iter().filter_map(|d| bounds(d, out)).collect();
    let left = boxes.iter().map(|b| b[0]).fold(f32::MAX, f32::min).max(0.0).floor();
    let top = boxes.iter().map(|b| b[1]).fold(f32::MAX, f32::min).max(0.0).floor();
    let right = boxes.iter().map(|b| b[2]).fold(f32::MIN, f32::max).min(out.0).ceil();
    let bottom = boxes.iter().map(|b| b[3]).fold(f32::MIN, f32::max).min(out.1).ceil();
    if !(right > left && bottom > top) {
        return None;
    }
    let mut canvas = Canvas::transparent(Size { width: right - left, height: bottom - top }, 1.0);
    for d in draws {
        match d {
            Draw::Rect { x, y, w, h, rgba } => {
                let (c, a) = colour(*rgba);
                let rect = Rect { x: x * out.0 - left, y: y * out.1 - top, width: w * out.0, height: h * out.1 };
                if a == 255 { canvas.fill(rect, c) } else if a > 0 { canvas.fill_alpha(rect, c, a) }
            }
            Draw::Text { text, rgba, .. } => {
                let (c, a) = colour(*rgba);
                let Some(b) = bounds(d, out) else { continue };
                if a > 0 {
                    let Draw::Text { size, .. } = d else { continue };
                    let px = px(*size, out.1);
                    canvas.text(Point { x: b[0] - left, y: b[1] - top + px * ASCENT }, text, style(px), c);
                }
            }
        }
    }
    let picture = canvas.finish(0.0);
    Some((picture, left as u32, top as u32))
}

/// `layer` laid over `under` (a picture placed at `at`), in one picture around both.
fn with_layer(under: Option<(Picture, u32, u32)>, layer: &Layer, (width, height): (u32, u32)) -> Option<(Picture, u32, u32)> {
    // A layer painted for another size waits for its script to paint it again.
    if layer.output != (width, height) || layer.rgba.len() != layer.width as usize * layer.height as usize {
        return under;
    }
    let (lx, ly) = (layer.x.min(width), layer.y.min(height));
    let (lr, lb) = ((layer.x + layer.width).min(width), (layer.y + layer.height).min(height));
    let (left, top, right, bottom) = match &under {
        Some((p, x, y)) => (lx.min(*x), ly.min(*y), lr.max(x + p.width), lb.max(y + p.height)),
        None => (lx, ly, lr, lb),
    };
    if right <= left || bottom <= top {
        return under;
    }
    let (w, h) = (right - left, bottom - top);
    let mut pixels = vec![[0u8; 3]; (w * h) as usize];
    let mut alpha = vec![0u8; (w * h) as usize];
    if let Some((p, x, y)) = &under {
        for row in 0..p.height {
            let from = (row * p.width) as usize;
            let to = ((y + row - top) * w + (x - left)) as usize;
            pixels[to..to + p.width as usize].copy_from_slice(&p.pixels[from..from + p.width as usize]);
            alpha[to..to + p.width as usize].copy_from_slice(&p.alpha[from..from + p.width as usize]);
        }
    }
    for row in ly..lb {
        for col in lx..lr {
            let s = layer.rgba[((row - layer.y) * layer.width + (col - layer.x)) as usize];
            if s[3] == 0 && s[..3] == [0, 0, 0] {
                continue;
            }
            let i = ((row - top) * w + (col - left)) as usize;
            let keep = 255 - u32::from(s[3]);
            let mix = |a: u8, b: u8| (u32::from(a) + (u32::from(b) * keep + 127) / 255).min(255) as u8;
            pixels[i] = [mix(s[0], pixels[i][0]), mix(s[1], pixels[i][1]), mix(s[2], pixels[i][2])];
            alpha[i] = mix(s[3], alpha[i]);
        }
    }
    Some((Picture { width: w, height: h, pixels, alpha, corner: 0 }, left, top))
}

/// Shows what is shown ([`SHOWN`]) from the next present on, or nothing.
fn refresh() {
    let (draws, layer) = SHOWN.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if draws.is_none() && layer.is_none() {
        super::places::hide_placed();
        return;
    }
    super::places::show_placed(Arc::new(move |width, height| {
        OUTPUT.store(u64::from(width) << 32 | u64::from(height), Ordering::Relaxed);
        let under = draws.as_ref().and_then(|d| picture(d, (width, height)));
        match &layer {
            Some(layer) => with_layer(under, layer, (width, height)),
            None => under,
        }
    }));
}

/// Shows `draws` over the game from the next present on; none hides what a mod drew.
pub fn show(draws: Vec<Draw>) {
    SHOWN.lock().unwrap_or_else(PoisonError::into_inner).0 = (!draws.is_empty()).then(|| Arc::new(draws));
    refresh();
}

/// Shows the scripts' HUD picture over the list from the next present on; none hides it.
pub fn show_layer(layer: Option<Layer>) {
    SHOWN.lock().unwrap_or_else(PoisonError::into_inner).1 = layer.map(Arc::new);
    refresh();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rect_is_placed_where_it_is_drawn_and_sized_to_its_window() {
        let draws = [Draw::Rect { x: 0.5, y: 0.25, w: 0.1, h: 0.1, rgba: 0xFF00_00FF }];
        let (p, x, y) = picture(&draws, (1000, 400)).unwrap();
        assert_eq!((x, y, p.width, p.height), (500, 100, 100, 40));
        assert_eq!((p.pixels[0], p.alpha[0]), ([255, 0, 0], 255));
    }

    #[test]
    fn a_half_seen_rect_covers_by_its_alpha_and_nothing_is_none() {
        let draws = [Draw::Rect { x: 0.0, y: 0.0, w: 0.5, h: 0.5, rgba: 0x0000_FF80 }];
        let (p, ..) = picture(&draws, (100, 100)).unwrap();
        assert_eq!(p.alpha[0], 0x80);
        assert!(picture(&[], (100, 100)).is_none());
    }

    #[test]
    fn text_is_aligned_by_its_x() {
        let at = |align| bounds(&Draw::Text { text: "12.5 L".into(), x: 0.5, y: 0.5, size: 0.03, rgba: !0, align }, (1000.0, 1000.0)).unwrap();
        let (left, middle, right) = (at(0), at(1), at(2));
        assert_eq!(left[0], 500.0);
        assert!((middle[0] + middle[2] - 1000.0).abs() < 0.01, "centred");
        assert!((right[2] - 500.0).abs() < 0.01, "right end");
        assert!(text_width("12.5 L", 0.03) > 0.0);
    }

    #[test]
    fn a_layer_goes_over_the_list_in_one_picture() {
        let draws = [Draw::Rect { x: 0.0, y: 0.0, w: 0.1, h: 0.1, rgba: 0xFF00_00FF }];
        let under = picture(&draws, (100, 100));
        let layer = Layer { output: (100, 100), x: 50, y: 50, width: 2, height: 1, rgba: vec![[0, 128, 0, 128], [0, 0, 0, 0]] };
        let (p, x, y) = with_layer(under, &layer, (100, 100)).unwrap();
        assert_eq!((x, y, p.width, p.height), (0, 0, 52, 51));
        assert_eq!(p.pixels[0], [255, 0, 0]);
        let at = (50 * 52 + 50) as usize;
        assert_eq!((p.pixels[at], p.alpha[at]), ([0, 128, 0], 128));
        assert!(with_layer(None, &Layer { output: (1, 1), ..layer.clone() }, (100, 100)).is_none(), "another size waits");
    }
}
