//! The browser's pictures put together: the page between the bars, the bars (or what they open)
//! over the rest, and the pointer.

use super::{HEIGHT, SCALE, WIDTH};

/// Rows of blue, green, red, alpha from the top.
#[derive(Default)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub bgra: Vec<u8>,
}

/// GDI+ for as long as it lives.
pub struct Decoder(usize);

impl Decoder {
    pub fn new() -> Option<Decoder> {
        use windows_sys::Win32::Graphics::GdiPlus::{GdiplusStartup, GdiplusStartupInput};
        let mut token = 0usize;
        // SAFETY: plain start with its version set.
        unsafe {
            let input = GdiplusStartupInput { GdiplusVersion: 1, ..std::mem::zeroed() };
            (GdiplusStartup(&mut token, &input, std::ptr::null_mut()) == 0).then_some(Decoder(token))
        }
    }

    /// A JPEG or PNG picture, into `into` (its memory used again). False: not read.
    pub fn read(&self, file: &[u8], into: &mut Image) -> bool {
        use windows::core::Interface;
        use windows_sys::Win32::Graphics::GdiPlus::*;
        /// `PixelFormat32bppARGB`.
        const ARGB: i32 = 0x0026_200A;
        /// `ImageLockModeRead` and `ImageLockModeUserInputBuf`.
        const READ_INTO_OURS: u32 = 1 | 4;
        // SAFETY: a stream over a copy of `file`; the bitmap is let go before it, and the lock
        // writes rows of `stride` bytes into memory of that size.
        unsafe {
            let Some(stream) = windows::Win32::UI::Shell::SHCreateMemStream(Some(file)) else { return false };
            let mut image: *mut GpBitmap = std::ptr::null_mut();
            let (mut w, mut h) = (0u32, 0u32);
            let mut ok = false;
            if GdipCreateBitmapFromStream(stream.as_raw().cast(), &mut image) == 0
                && GdipGetImageWidth(image.cast(), &mut w) == 0
                && GdipGetImageHeight(image.cast(), &mut h) == 0
                && (1..=8192).contains(&w)
                && (1..=8192).contains(&h)
            {
                into.bgra.resize(w as usize * h as usize * 4, 0);
                let mut data: BitmapData = std::mem::zeroed();
                (data.Width, data.Height, data.PixelFormat) = (w, h, ARGB);
                (data.Stride, data.Scan0) = (w as i32 * 4, into.bgra.as_mut_ptr().cast());
                let all = Rect { X: 0, Y: 0, Width: w as i32, Height: h as i32 };
                if GdipBitmapLockBits(image, &all, READ_INTO_OURS, ARGB, &mut data) == 0 {
                    GdipBitmapUnlockBits(image, &mut data);
                    (into.width, into.height) = (w as usize, h as usize);
                    ok = true;
                }
            }
            if !image.is_null() {
                GdipDisposeImage(image.cast());
            }
            ok
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the token of the start; every bitmap is gone.
        unsafe { windows_sys::Win32::Graphics::GdiPlus::GdiplusShutdown(self.0) };
    }
}

/// Puts `image` at row `at` of `out` ([`WIDTH`] by [`HEIGHT`]), its rows `rows` only.
fn put(out: &mut [u8], image: &Image, at: usize, rows: std::ops::Range<usize>) {
    let row = image.width.min(WIDTH) * 4;
    for y in rows.start.max(at)..rows.end.min(at + image.height).min(HEIGHT) {
        let from = (y - at) * image.width * 4;
        out[y * WIDTH * 4..][..row].copy_from_slice(&image.bgra[from..from + row]);
    }
}

/// The whole picture: `bars` everywhere but in the rows `page_rows`, where `page` is (its first
/// row at `page_at`); then the pointer.
pub fn together(out: &mut Vec<u8>, bars: &Image, page: &Image, page_at: usize, page_rows: std::ops::Range<usize>, pointer: Option<(f32, f32)>) {
    out.resize(WIDTH * HEIGHT * 4, 0xFF);
    put(out, bars, 0, 0..HEIGHT);
    if !page_rows.is_empty() {
        // (White until the page has a picture, as an empty page is.)
        if page.bgra.is_empty() {
            out[page_rows.start * WIDTH * 4..page_rows.end.min(HEIGHT) * WIDTH * 4].fill(0xFF);
        }
        put(out, page, page_at, page_rows);
    }
    if let Some((x, y)) = pointer {
        arrow(out, x, y);
    }
}

/// The pointer's outline from its tip, in the pages' own pixels.
const ARROW: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 17.0), (4.0, 13.2), (6.9, 19.6), (9.8, 18.3), (7.0, 12.1), (12.4, 12.1)];

/// White with a black rim, its edges smooth.
fn arrow(out: &mut [u8], x: f32, y: f32) {
    let scale = SCALE as f32;
    // How far a point is inside the arrow (below 0: outside), in pages' pixels.
    let inside = |px: f32, py: f32| {
        let (mut nearest, mut within) = (f32::MAX, false);
        for i in 0..ARROW.len() {
            let ((ax, ay), (bx, by)) = (ARROW[i], ARROW[(i + 1) % ARROW.len()]);
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            nearest = nearest.min((px - ax - t * dx).hypot(py - ay - t * dy));
            if (ay > py) != (by > py) && px < (bx - ax) * (py - ay) / (by - ay) + ax {
                within = !within;
            }
        }
        if within { nearest } else { -nearest }
    };
    const RIM: f32 = 1.3;
    let (left, top) = ((x * scale) as i32 - 4, (y * scale) as i32 - 4);
    for py in top..top + (21.0 * scale) as i32 + 8 {
        for px in left..left + (14.0 * scale) as i32 + 8 {
            if px < 0 || py < 0 || px >= WIDTH as i32 || py >= HEIGHT as i32 {
                continue;
            }
            let d = inside((px as f32 + 0.5) / scale - x, (py as f32 + 0.5) / scale - y) * scale;
            let cover = (d + RIM * scale + 0.5).clamp(0.0, 1.0);
            if cover == 0.0 {
                continue;
            }
            let white = (d + 0.5).clamp(0.0, 1.0) * 255.0;
            for c in &mut out[(py as usize * WIDTH + px as usize) * 4..][..3] {
                *c = (f32::from(*c) * (1.0 - cover) + white * cover) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(width: usize, height: usize, value: u8) -> Image {
        Image { width, height, bgra: vec![value; width * height * 4] }
    }

    #[test]
    fn the_page_is_between_the_bars_and_the_pointer_over_it() {
        let mut out = Vec::new();
        together(&mut out, &plain(WIDTH, HEIGHT, 10), &plain(WIDTH, 1200, 200), 112, 112..1312, None);
        let at = |out: &[u8], x: usize, y: usize| out[(y * WIDTH + x) * 4];
        assert_eq!((at(&out, 5, 111), at(&out, 5, 112), at(&out, 5, 1311), at(&out, 5, 1312)), (10, 200, 200, 10));
        together(&mut out, &plain(WIDTH, HEIGHT, 10), &plain(WIDTH, 1200, 200), 112, 112..1312, Some((100.0, 300.0)));
        let s = SCALE as usize;
        assert_eq!(at(&out, 103 * s, 308 * s), 255);
        assert!(at(&out, 100 * s - 1, 305 * s) < 60);
        assert_eq!(at(&out, 90 * s, 305 * s), 200);
        // Off every edge, and with pictures of other sizes: nothing written outside.
        for p in [(-9.0, -9.0), (431.0, 767.0)] {
            together(&mut out, &plain(3, 2, 0), &Image::default(), 112, 112..1312, Some(p));
        }
        assert_eq!(out.len(), WIDTH * HEIGHT * 4);
    }

    #[test]
    fn a_picture_file_is_read() {
        // 2 by 1, red and blue, as PNG.
        let file = super::super::json::base64(
            "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAIAAAB7QOjdAAAAD0lEQVR4nGP4z8DAwPAfAAcAAf9+CLHQAAAAAElFTkSuQmCC",
        )
        .unwrap();
        let d = Decoder::new().unwrap();
        let mut image = Image::default();
        assert!(d.read(&file, &mut image));
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.bgra, [0, 0, 255, 255, 255, 0, 0, 255]);
        assert!(!d.read(b"not a picture", &mut image));
    }
}
