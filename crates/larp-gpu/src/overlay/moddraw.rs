//! [nvfix] What a mod draws over the game (ViceHook's `drawRect` and `drawText`, which Refuel's
//! fuel gauge uses): a list of rectangles and texts in the window's 0..1 coordinates, rastered
//! into one picture around them (text in the overlay's own anti-aliased cells, see
//! [`super::font::rasterize_smooth`]) and blended over the frame in a place of its own. ViceHook's
//! rules (after VISE 1.2.1's compat layer, MIT): colours 0xRRGGBBAA, a text's size times the
//! window's height is its size in pixels, its `y` its top and its `x` its left end, middle or
//! right end (align 0, 1, 2).
//!
//! Over that list goes a picture the Luau scripts' HUD painted ([`show_layer`], `vise.ui`), in
//! the same place.

use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicU64, Ordering};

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

type Placed = (u32, u32, Vec<[u8; 4]>, u32, u32);

/// A text's cell for a size of `px` pixels: width and height (the font is 0.88 of the cell's
/// height, its advance about half of it).
fn cell(px: f32) -> (u32, u32) {
    let h = (px.max(6.0) / 0.88).round().min(512.0) as u32;
    ((h / 2).max(1), h)
}

/// ViceHook's `getTextWidth`: `text`'s width at `size`, as a fraction of the window's width.
pub fn text_width(text: &str, size: f32) -> f32 {
    if text.is_empty() || !size.is_finite() || size <= 0.0 || size > 1.0e6 {
        return 0.0;
    }
    let (w, h) = output();
    (cell(size * h).0 as usize * text.chars().count()) as f32 / w
}

/// Where `draw` lands on an output of `w` x `h`, in pixels: left, top, right, bottom.
fn bounds(draw: &Draw, (w, h): (f32, f32)) -> Option<[f32; 4]> {
    let b = match draw {
        Draw::Rect { x, y, w: dw, h: dh, .. } => [x * w, y * h, (x + dw) * w, (y + dh) * h],
        Draw::Text { text, x, y, size, align, .. } => {
            let (cw, ch) = cell(size * h);
            let width = (cw as usize * text.chars().count()) as f32;
            let left = x * w - match align {
                1 => width / 2.0,
                2 => width,
                _ => 0.0,
            };
            let (left, top) = (left.round(), (y * h).round());
            [left, top, left + width, top + ch as f32]
        }
    };
    b.iter().all(|v| v.is_finite()).then_some(b)
}

/// `colour` with `alpha` (0 to 255) laid over the pixel (straight RGBA).
fn over(pixel: &mut [u8; 4], [r, g, b]: [u8; 3], alpha: u32) {
    if alpha == 0 {
        return;
    }
    let under = u32::from(pixel[3]);
    let out = alpha + under * (255 - alpha) / 255;
    if out == 0 {
        return;
    }
    for (i, c) in [r, g, b].into_iter().enumerate() {
        let mixed = (u32::from(c) * alpha + u32::from(pixel[i]) * under * (255 - alpha) / 255) / out;
        pixel[i] = mixed.min(255) as u8;
    }
    pixel[3] = out.min(255) as u8;
}

/// The list rastered for an output of `size`: its width, height, straight RGBA pixels, and where
/// its top left goes.
fn picture(draws: &[Draw], (width, height): (u32, u32)) -> Option<(u32, u32, Vec<[u8; 4]>, u32, u32)> {
    let out = (width as f32, height as f32);
    let boxes: Vec<[f32; 4]> = draws.iter().filter_map(|d| bounds(d, out)).collect();
    let left = boxes.iter().map(|b| b[0]).fold(f32::MAX, f32::min).max(0.0).floor();
    let top = boxes.iter().map(|b| b[1]).fold(f32::MAX, f32::min).max(0.0).floor();
    let right = boxes.iter().map(|b| b[2]).fold(f32::MIN, f32::max).min(out.0).ceil();
    let bottom = boxes.iter().map(|b| b[3]).fold(f32::MIN, f32::max).min(out.1).ceil();
    if !(right > left && bottom > top) {
        return None;
    }
    let (pw, ph) = ((right - left) as usize, (bottom - top) as usize);
    let mut rgba = vec![[0u8; 4]; pw * ph];
    // Covers the pixels of the box `[x0, y0, x1, y1]` (output pixels) by `alpha(x, y)`.
    let mut paint = |b: [f32; 4], colour: [u8; 3], alpha: &dyn Fn(usize, usize) -> u32| {
        // The box's corners in the picture, which may be outside it (a draw off the window).
        let [bx, by, bx1, by1] = [b[0] - left, b[1] - top, b[2] - left, b[3] - top].map(|v| v.round() as i64);
        for y in by.max(0)..by1.min(ph as i64) {
            for x in bx.max(0)..bx1.min(pw as i64) {
                let a = alpha((x - bx) as usize, (y - by) as usize);
                over(&mut rgba[y as usize * pw + x as usize], colour, a);
            }
        }
    };
    for (d, b) in draws.iter().filter_map(|d| Some((d, bounds(d, out)?))) {
        match d {
            Draw::Rect { rgba: c, .. } => {
                let [r, g, bl, a] = c.to_be_bytes();
                paint(b, [r, g, bl], &|_, _| u32::from(a));
            }
            Draw::Text { text, size, rgba: c, .. } => {
                let [r, g, bl, a] = c.to_be_bytes();
                let (cw, ch) = cell(size * out.1);
                let masks: Vec<Option<Vec<u8>>> =
                    text.chars().map(|ch_| (ch_ != ' ').then(|| super::font::rasterize_smooth(ch_, cw, ch, true)).flatten()).collect();
                let cw = cw as usize;
                paint(b, [r, g, bl], &|x, y| {
                    let Some(Some(mask)) = masks.get(x / cw) else { return 0 };
                    let cover = mask.get(y * cw + x % cw).copied().unwrap_or(0);
                    u32::from(cover) * u32::from(a) / 255
                });
            }
        }
    }
    Some((pw as u32, ph as u32, rgba, left as u32, top as u32))
}

/// `layer` laid over `under` (a picture placed at its `x, y`), in one picture around both.
fn with_layer(under: Option<Placed>, layer: &Layer, (width, height): (u32, u32)) -> Option<Placed> {
    // A layer painted for another size waits for its script to paint it again.
    if layer.output != (width, height) || layer.rgba.len() != layer.width as usize * layer.height as usize {
        return under;
    }
    let (lx, ly) = (layer.x.min(width), layer.y.min(height));
    let (lr, lb) = ((layer.x + layer.width).min(width), (layer.y + layer.height).min(height));
    let (left, top, right, bottom) = match &under {
        Some((w, h, _, x, y)) => (lx.min(*x), ly.min(*y), lr.max(x + w), lb.max(y + h)),
        None => (lx, ly, lr, lb),
    };
    if right <= left || bottom <= top {
        return under;
    }
    let (w, h) = (right - left, bottom - top);
    let mut rgba = vec![[0u8; 4]; (w * h) as usize];
    if let Some((uw, uh, pixels, x, y)) = &under {
        for row in 0..*uh {
            let from = (row * uw) as usize;
            let to = ((y + row - top) * w + (x - left)) as usize;
            rgba[to..to + *uw as usize].copy_from_slice(&pixels[from..from + *uw as usize]);
        }
    }
    for row in ly..lb {
        for col in lx..lr {
            let s = layer.rgba[((row - layer.y) * layer.width + (col - layer.x)) as usize];
            if s[3] == 0 {
                continue;
            }
            let a = u32::from(s[3]);
            let straight = |c: u8| ((u32::from(c) * 255 + a / 2) / a).min(255) as u8;
            over(&mut rgba[((row - top) * w + (col - left)) as usize], [straight(s[0]), straight(s[1]), straight(s[2])], a);
        }
    }
    Some((w, h, rgba, left, top))
}

/// Shows what is shown ([`SHOWN`]) from the next present on, or nothing.
fn refresh() {
    let (draws, layer) = SHOWN.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if draws.is_none() && layer.is_none() {
        super::hide_placed();
        return;
    }
    super::show_placed(Arc::new(move |width, height| {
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
        let (w, h, p, x, y) = picture(&draws, (1000, 400)).unwrap();
        assert_eq!((x, y, w, h), (500, 100, 100, 40));
        assert_eq!(p[0], [255, 0, 0, 255]);
    }

    #[test]
    fn a_half_seen_rect_covers_by_its_alpha_and_nothing_is_none() {
        let draws = [Draw::Rect { x: 0.0, y: 0.0, w: 0.5, h: 0.5, rgba: 0x0000_FF80 }];
        let (_, _, p, ..) = picture(&draws, (100, 100)).unwrap();
        assert_eq!(p[0], [0, 0, 255, 0x80]);
        assert!(picture(&[], (100, 100)).is_none());
    }

    #[test]
    fn text_is_aligned_by_its_x() {
        let at = |align| bounds(&Draw::Text { text: "12.5 L".into(), x: 0.5, y: 0.5, size: 0.03, rgba: !0, align }, (1000.0, 1000.0)).unwrap();
        let (left, middle, right) = (at(0), at(1), at(2));
        assert_eq!(left[0], 500.0);
        assert!((middle[0] + middle[2] - 1000.0).abs() <= 1.0, "centred");
        assert!((right[2] - 500.0).abs() <= 1.0, "right end");
        assert!(text_width("12.5 L", 0.03) > 0.0);
    }

    #[test]
    fn a_rect_over_another_mixes_by_alpha() {
        let mut p = [0, 0, 0, 255];
        over(&mut p, [255, 255, 255], 128);
        assert!((127..=129).contains(&p[0]) && p[3] == 255);
    }

    #[test]
    fn a_layer_goes_over_the_list_in_one_picture() {
        let draws = [Draw::Rect { x: 0.0, y: 0.0, w: 0.1, h: 0.1, rgba: 0xFF00_00FF }];
        let under = picture(&draws, (100, 100));
        let layer = Layer { output: (100, 100), x: 50, y: 50, width: 2, height: 1, rgba: vec![[0, 128, 0, 128], [0, 0, 0, 0]] };
        let (w, h, p, x, y) = with_layer(under, &layer, (100, 100)).unwrap();
        assert_eq!((x, y, w, h), (0, 0, 52, 51));
        assert_eq!(p[0], [255, 0, 0, 255]);
        assert_eq!(p[(50 * 52 + 50) as usize], [0, 255, 0, 128]);
        assert!(with_layer(None, &Layer { output: (1, 1), ..layer.clone() }, (100, 100)).is_none(), "another size waits");
    }
}
