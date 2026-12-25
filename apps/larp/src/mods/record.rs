//! [nvfix] Homestead's drawing, recorded: with `larp-record-draws` in the mods folder, every GDI+
//! call Homestead makes into one of its pictures (shapes with their points, colours, pens, text
//! with its font, box and alignment, pictures and where they go, the transform and clip of each)
//! is written to `larp-draws\<run>\NNNN.txt` once the picture is done, with the picture itself as
//! `NNNN.png`, each different picture once. The record of a version's look, page by page.

use std::path::PathBuf;
use std::sync::OnceLock;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Recording on when the mods folder `mods` has `larp-record-draws`.
pub fn start(mods: &std::path::Path) {
    if !mods.join("larp-record-draws").exists() {
        return;
    }
    let run = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let dir = mods.join("larp-draws").join(run.to_string());
    if std::fs::create_dir_all(&dir).is_ok() {
        tracing::info!(dir = %dir.display(), "homestead: its drawing is recorded");
        let _ = DIR.set(dir);
    }
}

/// Whether drawing is recorded this run.
pub fn on() -> bool {
    DIR.get().is_some()
}

/// A path's points and kinds as `M x,y L x,y C x,y x,y x,y Z` (GDI+'s point types: 0 start,
/// 1 line, 3 Bézier, 0x80 closes the figure).
pub fn path_text(points: &[(f32, f32)], kinds: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < points.len().min(kinds.len()) {
        let (x, y) = points[i];
        let kind = kinds[i];
        match kind & 7 {
            0 => out.push_str(&format!("M{} {} ", n(x), n(y))),
            3 => {
                out.push_str("C");
                for j in i..(i + 3).min(points.len()) {
                    out.push_str(&format!("{} {} ", n(points[j].0), n(points[j].1)));
                }
                let last = kinds[(i + 2).min(kinds.len() - 1)];
                if last & 0x80 != 0 {
                    out.push_str("Z ");
                }
                i += 3;
                continue;
            }
            _ => out.push_str(&format!("L{} {} ", n(x), n(y))),
        }
        if kind & 0x80 != 0 {
            out.push_str("Z ");
        }
        i += 1;
    }
    out.trim_end().to_owned()
}

/// A number to a tenth, without a needless `.0`.
fn n(v: f32) -> String {
    let r = (v * 10.0).round() / 10.0;
    if r == r.trunc() { format!("{}", r as i64) } else { format!("{r:.1}") }
}

#[cfg(windows)]
pub use hooks::{hook_for, written};

/// The run's folder, while recording.
pub fn dir() -> Option<&'static std::path::Path> {
    DIR.get().map(|d| d.as_path())
}

#[cfg(windows)]
mod hooks {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::Graphics::GdiPlus::*;

    macro_rules! real {
        ($slot:ident: $ty:ty) => {{
            // Used inside `unsafe`: Homestead's own import (or the hook it went to before), kept before it was replaced.
            let f: $ty = std::mem::transmute($slot.load(Ordering::Relaxed));
            f
        }};
    }

    type Context = unsafe extern "system" fn(*mut GpImage, *mut *mut GpGraphics) -> Status;
    type DeleteGraphics = unsafe extern "system" fn(*mut GpGraphics) -> Status;
    type PathOp = unsafe extern "system" fn(*mut GpGraphics, *mut core::ffi::c_void, *mut GpPath) -> Status;
    type DrawString = unsafe extern "system" fn(*mut GpGraphics, *const u16, i32, *const GpFont, *const RectF, *const GpStringFormat, *const GpBrush) -> Status;
    type DrawImageRect = unsafe extern "system" fn(*mut GpGraphics, *mut GpImage, f32, f32, f32, f32) -> Status;
    type DrawImageRectRect = unsafe extern "system" fn(
        *mut GpGraphics, *mut GpImage, f32, f32, f32, f32, f32, f32, f32, f32, Unit, *const GpImageAttributes, isize, *mut core::ffi::c_void,
    ) -> Status;
    type DrawLine = unsafe extern "system" fn(*mut GpGraphics, *mut GpPen, f32, f32, f32, f32) -> Status;
    type LoadImage = unsafe extern "system" fn(*const u16, *mut *mut GpImage) -> Status;
    type FromScan0 = unsafe extern "system" fn(i32, i32, i32, i32, *const u8, *mut *mut GpBitmap) -> Status;

    static REAL_CONTEXT: AtomicUsize = AtomicUsize::new(0);
    static REAL_DELETE: AtomicUsize = AtomicUsize::new(0);
    static REAL_FILL: AtomicUsize = AtomicUsize::new(0);
    static REAL_DRAW_PATH: AtomicUsize = AtomicUsize::new(0);
    static REAL_STRING: AtomicUsize = AtomicUsize::new(0);
    static REAL_IMAGE: AtomicUsize = AtomicUsize::new(0);
    static REAL_IMAGE2: AtomicUsize = AtomicUsize::new(0);
    static REAL_LINE: AtomicUsize = AtomicUsize::new(0);
    static REAL_LOAD: AtomicUsize = AtomicUsize::new(0);
    static REAL_SCAN0: AtomicUsize = AtomicUsize::new(0);

    /// The most pictures written in a run.
    const MOST: usize = 600;

    #[derive(Default)]
    struct State {
        /// Each open graphics: its picture and the lines drawn so far.
        open: HashMap<usize, (usize, Vec<String>)>,
        /// Names of pictures: a file's name, or `bitmap WxH`.
        names: HashMap<usize, String>,
        seen: HashSet<u64>,
        written: usize,
        bitmaps: usize,
    }

    static STATE: Mutex<Option<State>> = Mutex::new(None);

    /// How many pictures were written so far.
    pub fn written() -> usize {
        with(|s| s.written)
    }

    fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
        let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
        f(s.get_or_insert_with(State::default))
    }

    /// Ours, for a GDI+ import of that name, and where the one it replaces is kept.
    pub fn hook_for(symbol: &[u8]) -> Option<(usize, &'static AtomicUsize)> {
        if !on() {
            return None;
        }
        Some(match symbol {
            b"GdipGetImageGraphicsContext" => (context as *const () as usize, &REAL_CONTEXT),
            b"GdipDeleteGraphics" => (delete_graphics as *const () as usize, &REAL_DELETE),
            b"GdipFillPath" => (fill_path as *const () as usize, &REAL_FILL),
            b"GdipDrawPath" => (draw_path as *const () as usize, &REAL_DRAW_PATH),
            b"GdipDrawString" => (draw_string as *const () as usize, &REAL_STRING),
            b"GdipDrawImageRect" => (draw_image as *const () as usize, &REAL_IMAGE),
            b"GdipDrawImageRectRect" => (draw_image2 as *const () as usize, &REAL_IMAGE2),
            b"GdipDrawLine" => (draw_line as *const () as usize, &REAL_LINE),
            b"GdipLoadImageFromFile" => (load_image as *const () as usize, &REAL_LOAD),
            b"GdipCreateBitmapFromScan0" => (from_scan0 as *const () as usize, &REAL_SCAN0),
            _ => return None,
        })
    }

    fn note(g: *mut GpGraphics, line: String) {
        let state = unsafe { scene(g) };
        with(|s| {
            if let Some((_, lines)) = s.open.get_mut(&(g as usize)) {
                lines.push(if state.is_empty() { line } else { format!("{line} {state}") });
            }
        });
    }

    /// The graphics' transform (where not plain) and clip (where any).
    unsafe fn scene(g: *mut GpGraphics) -> String {
        let mut out = String::new();
        unsafe {
            let mut m: *mut Matrix = std::ptr::null_mut();
            if GdipCreateMatrix(&mut m) == 0 {
                let mut e = [0f32; 6];
                if GdipGetWorldTransform(g, m) == 0 && GdipGetMatrixElements(m, e.as_mut_ptr()) == 0 && e != [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] {
                    out.push_str(&format!("T[{}]", e.iter().map(|v| n(*v)).collect::<Vec<_>>().join(" ")));
                }
                GdipDeleteMatrix(m);
            }
            let mut c = RectF { X: 0.0, Y: 0.0, Width: 0.0, Height: 0.0 };
            if GdipGetClipBounds(g, &mut c) == 0 && c.Width < 1.0e6 {
                out.push_str(&format!(" clip[{} {} {} {}]", n(c.X), n(c.Y), n(c.Width), n(c.Height)));
            }
        }
        out.trim().to_owned()
    }

    unsafe fn path(p: *mut GpPath) -> String {
        unsafe {
            let mut count = 0;
            if p.is_null() || GdipGetPointCount(p, &mut count) != 0 || count <= 0 || count > 20_000 {
                return "?".into();
            }
            let mut points = vec![PointF { X: 0.0, Y: 0.0 }; count as usize];
            let mut kinds = vec![0u8; count as usize];
            if GdipGetPathPoints(p, points.as_mut_ptr(), count) != 0 || GdipGetPathTypes(p, kinds.as_mut_ptr(), count) != 0 {
                return "?".into();
            }
            let mut fill = 0;
            GdipGetPathFillMode(p, &mut fill);
            let pts: Vec<(f32, f32)> = points.iter().map(|q| (q.X, q.Y)).collect();
            format!("{}{}", if fill == 1 { "winding " } else { "" }, path_text(&pts, &kinds))
        }
    }

    unsafe fn brush(b: *mut GpBrush) -> String {
        unsafe {
            let mut kind = 0;
            if b.is_null() || GdipGetBrushType(b, &mut kind) != 0 {
                return "brush?".into();
            }
            let mut argb = 0;
            if kind == BrushTypeSolidColor && GdipGetSolidFillColor(b as *mut GpSolidFill, &mut argb) == 0 {
                format!("#{argb:08X}")
            } else {
                format!("brush{kind}")
            }
        }
    }

    unsafe fn pen(p: *mut GpPen) -> String {
        unsafe {
            let (mut argb, mut w) = (0u32, 0f32);
            if p.is_null() {
                return "pen?".into();
            }
            GdipGetPenColor(p, &mut argb);
            GdipGetPenWidth(p, &mut w);
            format!("#{argb:08X} w{}", n(w))
        }
    }

    unsafe fn font(f: *const GpFont) -> String {
        unsafe {
            if f.is_null() {
                return "font?".into();
            }
            let f = f as *mut GpFont;
            let (mut size, mut style, mut unit) = (0f32, 0i32, 0);
            GdipGetFontSize(f, &mut size);
            GdipGetFontStyle(f, &mut style);
            GdipGetFontUnit(f, &mut unit);
            let mut family = std::ptr::null_mut();
            let mut name = [0u16; 64];
            if GdipGetFamily(f, &mut family) == 0 {
                GdipGetFamilyName(family, name.as_mut_ptr(), 0);
            }
            let len = name.iter().position(|&c| c == 0).unwrap_or(0);
            format!("\"{}\" {} style{} unit{}", String::from_utf16_lossy(&name[..len]), n(size), style, unit)
        }
    }

    unsafe fn format(f: *const GpStringFormat) -> String {
        if f.is_null() {
            return "fmt-default".into();
        }
        unsafe {
            let (mut a, mut l, mut t, mut flags) = (0, 0, 0, 0);
            GdipGetStringFormatAlign(f, &mut a);
            GdipGetStringFormatLineAlign(f, &mut l);
            GdipGetStringFormatTrimming(f, &mut t);
            GdipGetStringFormatFlags(f, &mut flags);
            format!("align{a} line{l} trim{t} flags{flags:#x}")
        }
    }

    fn image_name(i: *mut GpImage) -> String {
        with(|s| s.names.get(&(i as usize)).cloned()).unwrap_or_else(|| {
            let (mut w, mut h) = (0u32, 0u32);
            // SAFETY: Homestead's picture.
            unsafe {
                GdipGetImageWidth(i, &mut w);
                GdipGetImageHeight(i, &mut h);
            }
            format!("image {w}x{h}")
        })
    }

    unsafe extern "system" fn context(image: *mut GpImage, out: *mut *mut GpGraphics) -> Status {
        let st = unsafe { real!(REAL_CONTEXT: Context)(image, out) };
        if st == 0 && !out.is_null() {
            let g = unsafe { *out } as usize;
            let name = image_name(image);
            with(|s| {
                s.open.insert(g, (image as usize, vec![format!("picture {name}")]));
            });
        }
        st
    }

    unsafe extern "system" fn delete_graphics(g: *mut GpGraphics) -> Status {
        let done = with(|s| s.open.remove(&(g as usize)));
        let st = unsafe { real!(REAL_DELETE: DeleteGraphics)(g) };
        if let Some((image, lines)) = done
            && lines.len() > 1
        {
            write(image as *mut GpImage, &lines);
        }
        st
    }

    /// The picture's lines and the picture, where not written before.
    fn write(image: *mut GpImage, lines: &[String]) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let Some(dir) = DIR.get() else { return };
        let mut h = DefaultHasher::new();
        lines.hash(&mut h);
        let Some(number) = with(|s| (s.written < MOST && s.seen.insert(h.finish())).then(|| { s.written += 1; s.written })) else { return };
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let mut text = format!("# {stamp} ms\n");
        for l in lines {
            text.push_str(l);
            text.push('\n');
        }
        let _ = std::fs::write(dir.join(format!("{number:04}.txt")), text);
        // PNG's encoder.
        let png = windows_sys::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
        let file: Vec<u16> = dir.join(format!("{number:04}.png")).to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: Homestead's finished picture, saved to our file.
        unsafe { GdipSaveImageToFile(image, file.as_ptr(), &png, std::ptr::null()) };
    }

    unsafe extern "system" fn fill_path(g: *mut GpGraphics, b: *mut core::ffi::c_void, p: *mut GpPath) -> Status {
        let line = unsafe { format!("fill {} {}", brush(b.cast()), path(p)) };
        note(g, line);
        unsafe { real!(REAL_FILL: PathOp)(g, b, p) }
    }

    unsafe extern "system" fn draw_path(g: *mut GpGraphics, pn: *mut core::ffi::c_void, p: *mut GpPath) -> Status {
        let line = unsafe { format!("stroke {} {}", pen(pn.cast()), path(p)) };
        note(g, line);
        unsafe { real!(REAL_DRAW_PATH: PathOp)(g, pn, p) }
    }

    unsafe extern "system" fn draw_string(
        g: *mut GpGraphics,
        s: *const u16,
        len: i32,
        f: *const GpFont,
        rect: *const RectF,
        fmt: *const GpStringFormat,
        b: *const GpBrush,
    ) -> Status {
        if !s.is_null() && !rect.is_null() {
            let len = if len < 0 { (0..).take_while(|&i| unsafe { *s.add(i) } != 0).count() } else { len as usize };
            // SAFETY: the caller's string and box.
            let (text, r) = unsafe { (String::from_utf16_lossy(std::slice::from_raw_parts(s, len.min(4000))), &*rect) };
            let line = unsafe {
                format!(
                    "text [{} {} {} {}] {} {} {} {:?}",
                    n(r.X),
                    n(r.Y),
                    n(r.Width),
                    n(r.Height),
                    font(f),
                    brush(b as *mut GpBrush),
                    format(fmt),
                    text
                )
            };
            note(g, line);
        }
        unsafe { real!(REAL_STRING: DrawString)(g, s, len, f, rect, fmt, b) }
    }

    unsafe extern "system" fn draw_image(g: *mut GpGraphics, i: *mut GpImage, x: f32, y: f32, w: f32, h: f32) -> Status {
        note(g, format!("image {:?} [{} {} {} {}]", image_name(i), n(x), n(y), n(w), n(h)));
        unsafe { real!(REAL_IMAGE: DrawImageRect)(g, i, x, y, w, h) }
    }

    unsafe extern "system" fn draw_image2(
        g: *mut GpGraphics,
        i: *mut GpImage,
        dx: f32,
        dy: f32,
        dw: f32,
        dh: f32,
        sx: f32,
        sy: f32,
        sw: f32,
        sh: f32,
        unit: Unit,
        attrs: *const GpImageAttributes,
        cb: isize,
        data: *mut core::ffi::c_void,
    ) -> Status {
        note(
            g,
            format!(
                "image {:?} [{} {} {} {}] from [{} {} {} {}]{}",
                image_name(i),
                n(dx),
                n(dy),
                n(dw),
                n(dh),
                n(sx),
                n(sy),
                n(sw),
                n(sh),
                if attrs.is_null() { "" } else { " attrs" }
            ),
        );
        unsafe { real!(REAL_IMAGE2: DrawImageRectRect)(g, i, dx, dy, dw, dh, sx, sy, sw, sh, unit, attrs, cb, data) }
    }

    unsafe extern "system" fn draw_line(g: *mut GpGraphics, p: *mut GpPen, x1: f32, y1: f32, x2: f32, y2: f32) -> Status {
        let line = unsafe { format!("line {} {} {} {} {}", pen(p), n(x1), n(y1), n(x2), n(y2)) };
        note(g, line);
        unsafe { real!(REAL_LINE: DrawLine)(g, p, x1, y1, x2, y2) }
    }

    unsafe extern "system" fn load_image(file: *const u16, out: *mut *mut GpImage) -> Status {
        let st = unsafe { real!(REAL_LOAD: LoadImage)(file, out) };
        if st == 0 && !out.is_null() && !file.is_null() {
            let len = (0..).take_while(|&i| unsafe { *file.add(i) } != 0).count();
            // SAFETY: the caller's terminated name.
            let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(file, len) });
            let short = name.rsplit(['\\', '/']).next().unwrap_or(&name).to_owned();
            let image = unsafe { *out } as usize;
            with(|s| s.names.insert(image, short));
        }
        st
    }

    unsafe extern "system" fn from_scan0(w: i32, h: i32, stride: i32, fmt: i32, scan0: *const u8, out: *mut *mut GpBitmap) -> Status {
        let st = unsafe { real!(REAL_SCAN0: FromScan0)(w, h, stride, fmt, scan0, out) };
        if st == 0 && !out.is_null() {
            let image = unsafe { *out } as usize;
            with(|s| {
                s.bitmaps += 1;
                let name = format!("bitmap{} {w}x{h}{}", s.bitmaps, if scan0.is_null() { "" } else { " from pixels" });
                s.names.insert(image, name);
            });
        }
        st
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rounded_box_reads_as_lines_curves_and_close() {
        let pts = [(0.0, 0.0), (10.0, 0.0), (12.0, 0.0), (14.0, 2.0), (14.0, 4.5), (0.0, 4.5)];
        let kinds = [0, 1, 3, 3, 3, 0x81];
        assert_eq!(path_text(&pts, &kinds), "M0 0 L10 0 C12 0 14 2 14 4.5 L0 4.5 Z");
    }

    #[test]
    fn numbers_keep_a_tenth() {
        assert_eq!(n(1392.0), "1392");
        assert_eq!(n(75.25), "75.3");
        assert_eq!(n(-0.04), "0");
    }
}
