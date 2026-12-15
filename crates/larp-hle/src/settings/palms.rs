//! [nvfix] Palm trees behind the runner's menu, as the title's own settings have them: dark
//! shapes at the right of the foot. They are drawn here, frond by frond, and are not the
//! title's picture (no file of the title is in this project).

use std::sync::{Arc, Mutex};

/// The trees, in the menu's 1920 x 1080: where the crown is, how far its fronds reach, where
/// the trunk meets the foot, and what its fronds' small differences start from.
struct Tree {
    crown: (f32, f32),
    reach: f32,
    foot: f32,
    seed: u32,
}

const TREES: [Tree; 4] = [
    Tree { crown: (1404.0, 716.0), reach: 232.0, foot: 1418.0, seed: 11 },
    Tree { crown: (1776.0, 826.0), reach: 196.0, foot: 1790.0, seed: 5 },
    Tree { crown: (1102.0, 918.0), reach: 136.0, foot: 1110.0, seed: 23 },
    Tree { crown: (1606.0, 968.0), reach: 112.0, foot: 1600.0, seed: 37 },
];

/// How much of each pixel the palms cover (0..=255), for a picture `w` x `h`: kept, as the
/// menu is painted again at every press.
pub(super) fn mask(w: u32, h: u32) -> Arc<Vec<u8>> {
    static LAST: Mutex<Option<(u32, u32, Arc<Vec<u8>>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((lw, lh, m)) = last.as_ref()
        && (*lw, *lh) == (w, h)
    {
        return m.clone();
    }
    let m = Arc::new(draw(w, h));
    *last = Some((w, h, m.clone()));
    m
}

struct Ink {
    w: i32,
    h: i32,
    /// Reference pixels to one of the picture, and where the reference begins: its right and
    /// foot are the picture's.
    k: f32,
    ox: f32,
    oy: f32,
    px: Vec<u8>,
}

impl Ink {
    /// A stroke from `a` to `b`, its half-width going from `ra` to `rb`.
    fn stroke(&mut self, a: (f32, f32), b: (f32, f32), ra: f32, rb: f32) {
        let at = |p: (f32, f32)| (self.ox + p.0 * self.k, self.oy + p.1 * self.k);
        let ((ax, ay), (bx, by), ra, rb) = (at(a), at(b), ra * self.k, rb * self.k);
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let edge = ra.max(rb) + 1.0;
        for y in ((ay.min(by) - edge).floor() as i32).max(0)..((ay.max(by) + edge).ceil() as i32).min(self.h) {
            for x in ((ax.min(bx) - edge).floor() as i32).max(0)..((ax.max(bx) + edge).ceil() as i32).min(self.w) {
                let (px, py) = (x as f32 + 0.5 - ax, y as f32 + 0.5 - ay);
                let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
                let away = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt();
                // A tip finer than a pixel covers only that much of one.
                let r = ra + (rb - ra) * t;
                let cover = (r - away + 0.5).clamp(0.0, (2.0 * r).min(1.0));
                let p = &mut self.px[(y * self.w + x) as usize];
                *p = (*p).max((cover * 255.0) as u8);
            }
        }
    }

    /// A blade from `from` towards `angle`, `len` long, its tip drawn down by `fall`.
    fn blade(&mut self, from: (f32, f32), angle: f32, len: f32, fall: f32, half: f32) -> (f32, f32) {
        const STEPS: usize = 6;
        let at = |t: f32| (from.0 + angle.cos() * len * t, from.1 + angle.sin() * len * t + fall * t * t);
        // Widest a third of the way, then to a point.
        let wide = |t: f32| half * if t < 0.35 { 0.55 + t / 0.35 * 0.45 } else { (1.0 - t) / 0.65 };
        for i in 0..STEPS {
            let (t0, t1) = (i as f32 / STEPS as f32, (i + 1) as f32 / STEPS as f32);
            self.stroke(at(t0), at(t1), wide(t0), wide(t1));
        }
        at(1.0)
    }
}

/// Numbers in -1..1 that differ from one to the next but are the same in every run.
struct Vary(u32);

impl Vary {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 % 2001) as f32 / 1000.0 - 1.0
    }
}

fn draw(w: u32, h: u32) -> Vec<u8> {
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    let (ox, oy) = (w as f32 - 1920.0 * k, h as f32 - 1080.0 * k);
    let mut ink = Ink { w: w as i32, h: h as i32, k, ox, oy, px: vec![0; w as usize * h as usize] };
    for tree in &TREES {
        tree_of(&mut ink, tree);
    }
    ink.px
}

/// A fan palm: the trunk, the old fronds hanging against it, and the crown of fans.
fn tree_of(ink: &mut Ink, tree: &Tree) {
    let (cx, cy) = tree.crown;
    let r = tree.reach;
    let mut vary = Vary(tree.seed);
    // The trunk, a little bent, wider at the foot.
    let mut last = (cx, cy);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        let next = (cx + (tree.foot - cx) * t * t, cy + (1100.0 - cy) * t);
        ink.stroke(last, next, r * (0.085 + 0.02 * (t - 0.125)), r * (0.085 + 0.02 * t));
        last = next;
    }
    for i in 0..22 {
        let side = i as f32 / 21.0 * 2.0 - 1.0;
        let from = (cx + side * r * 0.09, cy + r * (0.06 + 0.12 * (vary.next() + 1.0)));
        let angle = std::f32::consts::FRAC_PI_2 - side * 0.42 + vary.next() * 0.08;
        ink.blade(from, angle, r * (0.46 + 0.14 * vary.next()), r * 0.1, r * 0.022);
    }
    // The leaves, each a fan on a stem of its own length, so that the sky shows between them:
    // three layers, from the ones hanging at the sides to the short ones on top.
    for (count, from, to, stem, size) in
        [(8, -205.0f32, 25.0f32, 0.46, 0.52), (7, -190.0, 10.0, 0.30, 0.50), (4, -140.0, -40.0, 0.12, 0.46)]
    {
        for i in 0..count {
            let turn = i as f32 / (count - 1) as f32;
            let angle = (from + (to - from) * turn + 9.0 * vary.next()).to_radians();
            // 0 for a leaf pointing up, 1 for one held level or lower.
            let low = (angle.sin() + 1.0).clamp(0.0, 1.2);
            let hub = ink.blade((cx, cy), angle, r * (stem + 0.09 * vary.next()), r * 0.10 * low, r * 0.02);
            ink.stroke((cx, cy), hub, r * 0.014, r * 0.010);
            fan(ink, hub, angle + 0.35 * low * angle.cos().signum(), r * (size + 0.07 * vary.next()), low, &mut vary);
        }
    }
}

/// One leaf: narrow blades from `hub`, joined where they begin and apart at their tips, the
/// middle ones longest, all hanging the more the lower the leaf is.
fn fan(ink: &mut Ink, hub: (f32, f32), angle: f32, size: f32, low: f32, vary: &mut Vary) {
    const BLADES: usize = 13;
    for b in 0..BLADES {
        let side = b as f32 / (BLADES - 1) as f32 * 2.0 - 1.0;
        let toward = angle + side * 0.95 + vary.next() * 0.04;
        let len = size * (1.0 - 0.34 * side * side + 0.10 * vary.next());
        let fall = size * (0.10 + 0.34 * low + 0.10 * vary.next());
        ink.blade(hub, toward, len, fall, size * 0.036);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palms_stand_at_the_foot_s_right_and_leave_the_list_free() {
        for (w, h) in [(1280u32, 720u32), (1920, 1080), (1720, 720)] {
            let m = mask(w, h);
            assert_eq!(m.len(), (w * h) as usize);
            let right = (w - h * 16 / 9) as usize;
            let k = h as f32 / 1080.0;
            // The list ends at 985: none of them behind it, above its counter.
            for y in 0..(850.0 * k) as usize {
                let row = &m[y * w as usize..][..right + (985.0 * k) as usize - 1];
                assert!(row.iter().all(|&c| c == 0), "{w}x{h} line {y}");
            }
            // A trunk is solid at the foot.
            let foot = &m[(h as usize - 2) * w as usize..][..w as usize];
            assert!(foot.iter().filter(|&&c| c == 255).count() > 20);
        }
        // The same picture is given again.
        assert!(Arc::ptr_eq(&mask(64, 36), &mask(64, 36)));
    }
}
