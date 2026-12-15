//! [nvfix] A picture of the player's shown in place of one of the title's textures.
//!
//! The title's menus name their pictures (`TiledTextureId`), and a name is the 64-bit hash the
//! title's streaming finds the texture by ([`key`]). [`set`] gives a picture for a name; when
//! the levels of that texture are detiled for their upload (`crate::mips`), [`Picture::paint`]
//! writes the picture over them in the upload memory, scaled to each level and in the texture's
//! own format. The texture, its views and its release stay the title's: there is nothing to put
//! back. A texture of a format not written here keeps the title's picture (said once).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use windows::Win32::Graphics::Direct3D12::D3D12_PLACED_SUBRESOURCE_FOOTPRINT;

/// The name the title's streaming knows a texture by: the low half of MurmurHash3 x64 128,
/// seed 0, of the name in lower case.
pub fn key(name: &str) -> u64 {
    const C1: u64 = 0x87C3_7B91_1142_53D5;
    const C2: u64 = 0x4CF5_AD43_2745_937F;
    let k1 = |k: u64| k.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    let k2 = |k: u64| k.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    let word = |b: &[u8]| b.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b));
    let last = |mut k: u64| {
        k = (k ^ k >> 33).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        k = (k ^ k >> 33).wrapping_mul(0xC4CE_B9FE_1A85_EC53);
        k ^ k >> 33
    };
    let name = name.to_ascii_lowercase();
    let (mut h1, mut h2) = (0u64, 0u64);
    let blocks = name.as_bytes().chunks_exact(16);
    let tail = blocks.remainder();
    for b in blocks {
        h1 = (h1 ^ k1(word(&b[..8]))).rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52DC_E729);
        h2 = (h2 ^ k2(word(&b[8..]))).rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5AB5);
    }
    h2 ^= k2(word(tail.get(8..).unwrap_or(&[])));
    h1 ^= k1(word(&tail[..tail.len().min(8)]));
    let len = name.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    last(h1).wrapping_add(last(h2))
}

/// A level as it goes to the card: the rows' bytes and how many bytes a row has.
type Level = Arc<(Vec<u8>, usize)>;

/// A picture: straight alpha, rows of red, green, blue, alpha from the top.
pub struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    /// Width by height of the box the title draws the texture in: the picture is put whole in
    /// the middle of that, whatever the texture's own sides are.
    shape: f64,
    /// The levels made so far, by width, height and format: a screen opened again finds them.
    made: Mutex<HashMap<(u32, u32, i32), Level>>,
}

static PICTURES: RwLock<Vec<(u64, Arc<Picture>)>> = RwLock::new(Vec::new());

/// The texture called `name`, which the title draws in a box `shape` times as wide as high,
/// shows this picture from its next load on. False for a picture that is not `rgba`'s size.
pub fn set(name: &str, width: u32, height: u32, rgba: Vec<u8>, shape: f64) -> bool {
    if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 || shape <= 0.0 {
        return false;
    }
    let p = Picture { width, height, rgba, shape, made: Mutex::default() };
    PICTURES.write().unwrap_or_else(|e| e.into_inner()).push((key(name), Arc::new(p)));
    true
}

/// The picture for the texture of this name hash.
pub(crate) fn of(hash: u64) -> Option<Arc<Picture>> {
    let all = PICTURES.read().unwrap_or_else(|e| e.into_inner());
    all.iter().find(|(k, _)| *k == hash).map(|(_, p)| p.clone())
}

/// How a format's texels are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coding {
    Rgba,
    Bgra,
    Bc3,
    Bc7,
}

/// By DXGI format number, each with its typeless and sRGB forms: the bytes are the same, as the
/// picture's values are display values either way.
fn coding(format: i32) -> Option<Coding> {
    match format {
        27..=29 => Some(Coding::Rgba),
        87 | 90 | 91 => Some(Coding::Bgra),
        76..=78 => Some(Coding::Bc3),
        97..=99 => Some(Coding::Bc7),
        _ => None,
    }
}

impl Picture {
    /// Writes the picture over the detiled levels of a texture: `levels` their footprints, with
    /// offsets from `data`.
    ///
    /// # Safety
    /// `data` is writable upload memory that holds every footprint.
    pub(crate) unsafe fn paint<'a>(&self, data: *mut u8, levels: impl Iterator<Item = &'a D3D12_PLACED_SUBRESOURCE_FOOTPRINT>) {
        for f in levels {
            let (w, h, format) = (f.Footprint.Width, f.Footprint.Height, f.Footprint.Format.0);
            let Some(level) = self.level(w, h, format) else {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::warn!(w, h, format, "picture: a format it is not written in; the title's own stays"));
                return;
            };
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::info!(w, h, format, "picture: put over the title's texture"));
            let (bytes, row) = &*level;
            let pitch = f.Footprint.RowPitch as usize;
            for (y, line) in bytes.chunks_exact(*row).enumerate() {
                // SAFETY: the caller's: the footprint's rows, `pitch` apart, each at least `row` long.
                unsafe { std::ptr::copy_nonoverlapping(line.as_ptr(), data.add(f.Offset as usize + y * pitch), (*row).min(pitch)) };
            }
        }
    }

    /// The picture as a level of `w` by `h` texels in DXGI format `format`.
    fn level(&self, w: u32, h: u32, format: i32) -> Option<Level> {
        let coding = coding(format)?;
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = made.get(&(w, h, format)) {
            return Some(l.clone());
        }
        let texels = self.scaled(w as usize, h as usize);
        let level = Arc::new(match coding {
            Coding::Rgba | Coding::Bgra => {
                let order = if coding == Coding::Rgba { [0, 1, 2, 3] } else { [2, 1, 0, 3] };
                (texels.iter().flat_map(|t| order.map(|c| byte(t[c]))).collect(), w as usize * 4)
            }
            Coding::Bc3 | Coding::Bc7 => {
                let code = if coding == Coding::Bc3 { bc3 } else { bc7 };
                (blocks(&texels, w as usize, h as usize, code), w.div_ceil(4) as usize * 16)
            }
        });
        made.insert((w, h, format), level.clone());
        Some(level)
    }

    /// The picture in the middle of `w` by `h` texels, straight alpha, 0 to 255.
    fn scaled(&self, w: usize, h: usize) -> Vec<[f32; 4]> {
        let (pw, ph) = (f64::from(self.width), f64::from(self.height));
        // The part of the box it takes: all of one side, the other by its own shape.
        let ratio = pw / ph / self.shape;
        let (across, down) = if ratio < 1.0 { (ratio, 1.0) } else { (1.0, 1.0 / ratio) };
        let columns = weights(w, self.width as usize, across);
        let rows = weights(h, self.height as usize, down);
        // Sideways first, with the colours times their alpha: clear texels have no say in them.
        let mut lines = vec![[0f32; 4]; w * self.height as usize];
        for (y, line) in lines.chunks_exact_mut(w).enumerate() {
            let from = &self.rgba[y * self.width as usize * 4..][..self.width as usize * 4];
            for (out, (first, part)) in line.iter_mut().zip(&columns) {
                for (i, k) in part.iter().enumerate() {
                    let t = &from[(first + i) * 4..][..4];
                    let a = f32::from(t[3]) / 255.0;
                    for c in 0..3 {
                        out[c] += k * a * f32::from(t[c]);
                    }
                    out[3] += k * f32::from(t[3]);
                }
            }
        }
        let mut out = vec![[0f32; 4]; w * h];
        for (line, (first, part)) in out.chunks_exact_mut(w).zip(&rows) {
            for (i, k) in part.iter().enumerate() {
                for (o, t) in line.iter_mut().zip(&lines[(first + i) * w..][..w]) {
                    for c in 0..4 {
                        o[c] += k * t[c];
                    }
                }
            }
        }
        for t in &mut out {
            if t[3] > 0.0 {
                let a = t[3] / 255.0;
                for c in 0..3 {
                    t[c] = (t[c] / a).clamp(0.0, 255.0);
                }
            }
        }
        out
    }
}

/// For each of `to` places along a side, of which the picture's `from` texels take the middle
/// `part`: the first texel in it and the share of each from there (none outside the picture).
fn weights(to: usize, from: usize, part: f64) -> Vec<(usize, Vec<f32>)> {
    let step = from as f64 / (to as f64 * part);
    let reach = step.max(1.0);
    let start = to as f64 * (1.0 - part) / 2.0;
    (0..to)
        .map(|i| {
            let middle = (i as f64 + 0.5 - start) * step;
            let first = (middle - reach).floor();
            let all = (0..=(2.0 * reach).ceil() as i64 + 1).map(|n| {
                let at = first as i64 + n;
                (at, (1.0 - (at as f64 + 0.5 - middle).abs() / reach).max(0.0))
            });
            let sum: f64 = all.clone().map(|(_, k)| k).sum();
            let inside: Vec<(i64, f64)> = all.filter(|&(at, k)| k > 0.0 && (0..from as i64).contains(&at)).collect();
            let first = inside.first().map_or(0, |p| p.0 as usize);
            (first, inside.iter().map(|p| (p.1 / sum) as f32).collect())
        })
        .collect()
}

fn byte(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

type Block = [[f32; 4]; 16];

/// `texels` in blocks of four by four, the last ones filled up with their edge.
fn blocks(texels: &[[f32; 4]], w: usize, h: usize, code: fn(&Block) -> [u8; 16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(w.div_ceil(4) * h.div_ceil(4) * 16);
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            let mut b: Block = std::array::from_fn(|i| texels[(y + i / 4).min(h - 1) * w + (x + i % 4).min(w - 1)]);
            // Clear texels take the colour of the others, so that the edge of the drawing is not
            // blended with a colour nobody sees.
            let a: f32 = b.iter().map(|t| t[3]).sum();
            let mean: [f32; 3] = std::array::from_fn(|c| if a > 0.0 { b.iter().map(|t| t[c] * t[3]).sum::<f32>() / a } else { 0.0 });
            for t in &mut b {
                if t[3] < 0.5 {
                    *t = [mean[0], mean[1], mean[2], 0.0];
                }
            }
            out.extend(code(&b));
        }
    }
    out
}

/// The two ends of the line the texels lie along best, in their first `N` values.
fn line<const N: usize>(b: &Block) -> [[f32; N]; 2] {
    let mean: [f32; N] = std::array::from_fn(|c| b.iter().map(|t| t[c]).sum::<f32>() / 16.0);
    // The direction they vary in most, by repeated multiplication with their covariance.
    let spread: [[f32; N]; N] =
        std::array::from_fn(|i| std::array::from_fn(|j| b.iter().map(|t| (t[i] - mean[i]) * (t[j] - mean[j])).sum()));
    let mut d: [f32; N] = std::array::from_fn(|i| spread[i][i].sqrt());
    // (The sides of a direction that falls in one value as it rises in another.)
    if let Some(most) = (0..N).max_by(|&i, &j| spread[i][i].total_cmp(&spread[j][j])) {
        for i in 0..N {
            if spread[most][i] < 0.0 {
                d[i] = -d[i];
            }
        }
    }
    for _ in 0..8 {
        let n: [f32; N] = std::array::from_fn(|i| (0..N).map(|j| spread[i][j] * d[j]).sum());
        let long = n.iter().map(|v| v * v).sum::<f32>().sqrt();
        if long < 1e-3 {
            return [mean, mean];
        }
        d = n.map(|v| v / long);
    }
    let along = b.iter().map(|t| (0..N).map(|c| (t[c] - mean[c]) * d[c]).sum::<f32>());
    let (low, high) = along.fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)));
    [low, high].map(|k| std::array::from_fn(|c| (mean[c] + k * d[c]).clamp(0.0, 255.0)))
}

/// The share of the second end in each of BC7's sixteen steps, in 64ths.
const STEPS: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

/// A BC7 block of mode 6: one line through all sixteen texels, sixteen steps along it.
fn bc7(b: &Block) -> [u8; 16] {
    let ends = line::<4>(b);
    // Each end is seven bits a value and one lowest bit for all four: the bit that fits best.
    let mut q = ends.map(|e| {
        let with = |low: f32| {
            let v = e.map(|v| ((v - low) / 2.0).round().clamp(0.0, 127.0) as u32 * 2 + low as u32);
            let off: f32 = (0..4).map(|c| (v[c] as f32 - e[c]).powi(2)).sum();
            (v, off)
        };
        let (zero, one) = (with(0.0), with(1.0));
        if one.1 < zero.1 { one.0 } else { zero.0 }
    });
    let nearest = |q: &[[u32; 4]; 2]| -> [u32; 16] {
        let steps: [[f32; 4]; 16] =
            STEPS.map(|s| std::array::from_fn(|c| ((q[0][c] * (64 - s) + q[1][c] * s + 32) >> 6) as f32));
        std::array::from_fn(|i| {
            let off = |s: &[f32; 4]| (0..4).map(|c| (s[c] - b[i][c]).powi(2)).sum::<f32>();
            (0..16).min_by(|&x, &y| off(&steps[x]).total_cmp(&off(&steps[y]))).unwrap_or(0) as u32
        })
    };
    let mut index = nearest(&q);
    // The first texel's index is three bits: its highest must be 0.
    if index[0] > 7 {
        q.swap(0, 1);
        index = index.map(|i| 15 - i);
    }
    let (mut bits, mut at) = (0u128, 0);
    let mut put = |v: u32, n: u32| {
        bits |= u128::from(v) << at;
        at += n;
    };
    put(1 << 6, 7);
    for c in 0..4 {
        put(q[0][c] >> 1, 7);
        put(q[1][c] >> 1, 7);
    }
    put(q[0][0] & 1, 1);
    put(q[1][0] & 1, 1);
    for (i, v) in index.into_iter().enumerate() {
        put(v, if i == 0 { 3 } else { 4 });
    }
    bits.to_le_bytes()
}

/// A BC3 block: the alpha in eight steps, then the colour in four.
fn bc3(b: &Block) -> [u8; 16] {
    let (low, high) = b.iter().fold((255u8, 0u8), |(l, h), t| (l.min(byte(t[3])), h.max(byte(t[3]))));
    let mut bits = u128::from(high) | u128::from(low) << 8;
    if high > low {
        // Step 0 the first (highest), 1 the second, 2 to 7 those between from the first on.
        for (i, t) in b.iter().enumerate() {
            let part = ((f32::from(high) - t[3]) / f32::from(high - low) * 7.0).round().clamp(0.0, 7.0) as u128;
            let step = match part {
                0 => 0,
                7 => 1,
                n => n + 1,
            };
            bits |= step << (16 + 3 * i);
        }
    }
    let small = |e: [f32; 3]| {
        let part = |v: f32, most: f32| (v / 255.0 * most).round() as u16;
        part(e[0], 31.0) << 11 | part(e[1], 63.0) << 5 | part(e[2], 31.0)
    };
    let wide = |v: u16| [f32::from(v >> 11) / 31.0, f32::from(v >> 5 & 63) / 63.0, f32::from(v & 31) / 31.0].map(|v| v * 255.0);
    let [one, two] = line::<3>(b).map(small);
    let (first, second) = (one.max(two), one.min(two));
    bits |= u128::from(first) << 64 | u128::from(second) << 80;
    if first != second {
        let (f, s) = (wide(first), wide(second));
        let steps: [[f32; 3]; 4] = [0.0, 1.0, 1.0 / 3.0, 2.0 / 3.0].map(|k| std::array::from_fn(|c| f[c] + (s[c] - f[c]) * k));
        for (i, t) in b.iter().enumerate() {
            let off = |s: &[f32; 3]| (0..3).map(|c| (s[c] - t[c]).powi(2)).sum::<f32>();
            let step = (0..4).min_by(|&x, &y| off(&steps[x]).total_cmp(&off(&steps[y]))).unwrap_or(0) as u128;
            bits |= step << (96 + 2 * i);
        }
    }
    bits.to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::D3D12_SUBRESOURCE_FOOTPRINT;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    #[test]
    fn a_name_gives_the_key_the_title_has_for_it() {
        assert_eq!(key("CONTROLLER"), 0xA55E_8BE9_366F_B118);
        assert_eq!(key("loading_screen_01"), 0x4139_DEC4_67B6_636B);
        assert_eq!(key("comet7"), 0xF061_C096_18DF_81F2);
        assert_eq!(key("audio_mix_the_vault"), 0x718D_C4E9_1203_7335);
    }

    /// A BC7 mode 6 block read back, by the format's own rules.
    fn read_bc7(block: &[u8]) -> Vec<[u8; 4]> {
        let bits = u128::from_le_bytes(block.try_into().unwrap());
        assert_eq!(bits & 0x7F, 1 << 6);
        let get = |at: u32, n: u32| (bits >> at) as u32 & ((1 << n) - 1);
        let end = |e: u32| -> [u32; 4] { std::array::from_fn(|c| get(7 + 14 * c as u32 + 7 * e, 7) << 1 | get(63 + e, 1)) };
        let (a, b) = (end(0), end(1));
        (0..16)
            .map(|i| {
                let s = STEPS[if i == 0 { get(65, 3) } else { get(64 + 4 * i, 4) } as usize];
                std::array::from_fn(|c| ((a[c] * (64 - s) + b[c] * s + 32) >> 6) as u8)
            })
            .collect()
    }

    fn read_bc3(block: &[u8]) -> Vec<[u8; 4]> {
        let bits = u128::from_le_bytes(block.try_into().unwrap());
        let (a0, a1) = (block[0] as u32, block[1] as u32);
        let wide = |v: u32| [(v >> 11) * 255 / 31, (v >> 5 & 63) * 255 / 63, (v & 31) * 255 / 31];
        let (c0, c1) = (wide((bits >> 64) as u32 & 0xFFFF), wide((bits >> 80) as u32 & 0xFFFF));
        (0..16)
            .map(|i| {
                let a = match (bits >> (16 + 3 * i)) as u32 & 7 {
                    0 => a0,
                    1 => a1,
                    n => ((8 - n) * a0 + (n - 1) * a1) / 7,
                };
                let k = [0, 3, 1, 2][(bits >> (96 + 2 * i)) as usize & 3];
                let c = |n: usize| ((c0[n] * (3 - k) + c1[n] * k) / 3) as u8;
                [c(0), c(1), c(2), a as u8]
            })
            .collect()
    }

    /// Blocks as a drawing has them: one colour, a slope, an outline against clear, colours
    /// that go against each other.
    fn samples() -> Vec<Block> {
        let at = |f: &dyn Fn(f32, f32) -> [f32; 4]| -> Block { std::array::from_fn(|i| f((i % 4) as f32, (i / 4) as f32)) };
        vec![
            at(&|_, _| [38.0, 38.0, 38.0, 255.0]),
            at(&|_, _| [0.0; 4]),
            at(&|x, y| [200.0 + x * 8.0, 190.0 + y * 4.0 + x * 8.0, 220.0 + x * 6.0, 255.0]),
            at(&|x, _| [10.0, 10.0, 12.0, (x * 85.0).min(255.0)]),
            at(&|x, _| [x * 80.0, 100.0, 240.0 - x * 80.0, 255.0]),
        ]
    }

    #[test]
    fn blocks_read_back_as_what_they_were_made_of() {
        for (n, b) in samples().iter().enumerate() {
            for (what, read, most) in [("bc7", read_bc7(&bc7(b)), 6), ("bc3", read_bc3(&bc3(b)), 20)] {
                for (got, want) in read.iter().zip(b) {
                    for c in 0..4 {
                        let off = (i32::from(got[c]) - want[c].round() as i32).abs();
                        assert!(off <= most, "{what} sample {n}: {got:?} for {want:?}");
                    }
                }
            }
        }
    }

    /// A disc on clear ground, 60 by 40.
    fn disc() -> Picture {
        let rgba = (0..40 * 60)
            .flat_map(|i| {
                let (x, y) = ((i % 60) as f32 - 29.5, (i / 60) as f32 - 19.5);
                if x * x + y * y < 18.0 * 18.0 { [250, 120, 40, 255] } else { [0, 0, 0, 0] }
            })
            .collect();
        Picture { width: 60, height: 40, rgba, shape: 1.5, made: Mutex::default() }
    }

    #[test]
    fn a_picture_keeps_its_shape_and_its_edges_their_colour() {
        // Twice as wide as the box is: all of the width, the middle half of the height.
        let p = Picture { width: 4, height: 2, rgba: vec![255; 32], shape: 1.0, made: Mutex::default() };
        let out = p.scaled(16, 16);
        let alpha = |x: usize, y: usize| out[y * 16 + x][3];
        assert!(alpha(8, 1) < 1.0 && alpha(8, 14) < 1.0 && alpha(8, 8) > 254.0 && alpha(2, 8) > 254.0);
        // No dark rim: what is half clear at the disc's edge has the disc's colour.
        for (w, h) in [(30, 20), (90, 60), (7, 5), (1, 1)] {
            let out = disc().scaled(w, h);
            assert!(out.iter().filter(|t| t[3] > 2.0).all(|t| (t[0] - 250.0).abs() < 1.0 && (t[2] - 40.0).abs() < 1.0), "{w}x{h}");
        }
    }

    #[test]
    fn levels_are_written_row_by_row_within_their_footprints() {
        let p = disc();
        for (format, row, rows) in [(28, 48 * 4, 32), (91, 48 * 4, 32), (98, 12 * 16, 8), (77, 12 * 16, 8)] {
            let pitch = 256;
            let place = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 512,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT(format), Width: 48, Height: 32, Depth: 1, RowPitch: pitch },
            };
            let mut data = vec![0xEEu8; 512 + pitch as usize * rows + 64];
            // SAFETY: the memory holds the footprint.
            unsafe { p.paint(data.as_mut_ptr(), [place].iter()) };
            assert!(data[..512].iter().all(|&b| b == 0xEE));
            assert!(data[512 + pitch as usize * rows..].iter().all(|&b| b == 0xEE));
            for y in 0..rows {
                let line = &data[512 + y * pitch as usize..][..pitch as usize];
                assert!(line[row..].iter().all(|&b| b == 0xEE) && line[..row].iter().any(|&b| b != 0xEE), "{format}: row {y}");
            }
        }
        // One it is not written in leaves the memory as it is.
        assert!(p.level(48, 32, 71).is_none() && coding(80).is_none());
    }

    #[test]
    fn a_picture_is_found_by_its_name_only() {
        assert!(!set("larp_test_picture", 2, 2, vec![0; 15], 1.5));
        assert!(of(key("larp_test_picture")).is_none());
        assert!(set("larp_test_picture", 2, 2, vec![0; 16], 1.5));
        assert!(of(key("LARP_TEST_PICTURE")).is_some() && of(1).is_none());
    }
}
