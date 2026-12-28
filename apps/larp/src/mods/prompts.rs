//! [nvfix] DualSense icons in Homestead's prompts. Homestead draws its page with GDI+ and names
//! the pad's buttons as an Xbox pad's (its footer "D-pad   Browse      X   Tabs      A   Select",
//! its Back badge "B"). With a PlayStation pad the last one used, the runner's GDI+ in Homestead's
//! imports puts a gap in the place of each such word and draws the icon for it there, in the
//! text's own colour: the PNGs in `larp-prompts` beside `homestead.dll` (`Cross.png`,
//! `Circle.png`, ...; the user's own pack, not part of the runner). Without them the text is left
//! as Homestead writes it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// One icon's room in the text: an em space and a thin space (about a line's height wide).
const GAP: [u16; 2] = [0x2003, 0x2009];
/// Between two icons of one word ("LB / RB").
const BETWEEN: u16 = 0x2009;

/// The icons that stand for a word Homestead writes for the pad, if it is one. `tabs_on_r2`:
/// Homestead's page is up, where R2 is its tab button too (X stays Square elsewhere).
pub fn icons_for(word: &str, tabs_on_r2: bool) -> Option<&'static [&'static str]> {
    Some(match word {
        "A" => &["Cross"],
        "B" => &["Circle"],
        "X" if tabs_on_r2 => &["R2"],
        "X" => &["Square"],
        "Y" => &["Triangle"],
        "LB / RB" => &["L1", "R1"],
        "LT / RT" => &["L2", "R2"],
        "LB" => &["L1"],
        "RB" => &["R1"],
        "LT" => &["L2"],
        "RT" => &["R2"],
        "D-pad" | "Cruceta" => &["D-Pad"],
        "Menu" | "Start" => &["Options"],
        _ => return None,
    })
}

/// A line of Homestead's with the pad's words (alone, or set apart by three spaces or more) put
/// as gaps: the line, and each gap's first unit with its icon. `None`: no such word.
pub fn with_icons(text: &[u16], tabs_on_r2: bool) -> Option<(Vec<u16>, Vec<(usize, &'static str)>)> {
    let text = String::from_utf16(text).ok()?;
    let mut out: Vec<u16> = Vec::with_capacity(text.len() + 8);
    let mut icons = Vec::new();
    let mut rest = text.as_str();
    loop {
        // The next word ends at a run of three spaces or more.
        let (word, sep, next) = match rest.find("   ") {
            Some(at) => {
                let after = rest[at..].trim_start_matches(' ');
                let sep_len = rest.len() - at - after.len();
                (&rest[..at], &rest[at..at + sep_len], Some(after))
            }
            None => (rest, "", None),
        };
        match icons_for(word, tabs_on_r2) {
            Some(names) => {
                for (i, name) in names.iter().enumerate() {
                    if i > 0 {
                        out.push(BETWEEN);
                    }
                    icons.push((out.len(), *name));
                    out.extend(GAP);
                }
            }
            None => out.extend(word.encode_utf16()),
        }
        out.extend(sep.encode_utf16());
        match next {
            Some(n) => rest = n,
            None => break,
        }
    }
    (!icons.is_empty()).then_some((out, icons))
}

#[cfg(windows)]
pub use hooks::{draw_text, hook_for, icons_in};

#[cfg(windows)]
mod hooks {
    use super::*;
    use windows_sys::Win32::Graphics::GdiPlus::*;

    type DrawString = unsafe extern "system" fn(*mut GpGraphics, *const u16, i32, *const GpFont, *const RectF, *const GpStringFormat, *const GpBrush) -> Status;
    type MeasureString = unsafe extern "system" fn(*mut GpGraphics, *const u16, i32, *const GpFont, *const RectF, *const GpStringFormat, *mut RectF, *mut i32, *mut i32) -> Status;

    static REAL_DRAW: AtomicUsize = AtomicUsize::new(0);
    static REAL_MEASURE: AtomicUsize = AtomicUsize::new(0);
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    /// Loaded icons (GpImage) by name; 0: the file is missing or unreadable.
    static IMAGES: Mutex<Option<HashMap<&'static str, usize>>> = Mutex::new(None);

    /// The icons are in `dir`.
    pub fn icons_in(dir: PathBuf) {
        let _ = DIR.set(dir);
    }

    /// Text drawn as Homestead's is: the pad's words as icons where they stand for buttons. Before
    /// Homestead's own text was hooked, plain.
    ///
    /// # Safety
    /// As `GdipDrawString`: live GDI+ objects and `len` units at `s`.
    pub unsafe fn draw_text(
        g: *mut GpGraphics,
        s: *const u16,
        len: i32,
        font: *const GpFont,
        rect: *const RectF,
        format: *const GpStringFormat,
        brush: *const GpBrush,
    ) -> Status {
        // SAFETY: as the caller's.
        unsafe {
            if REAL_DRAW.load(Ordering::Relaxed) == 0 {
                GdipDrawString(g, s, len, font, rect, format, brush)
            } else {
                draw_string(g, s, len, font, rect, format, brush)
            }
        }
    }

    /// Ours, for a GDI+ import of that name, and where the real one is kept.
    pub fn hook_for(symbol: &[u8]) -> Option<(usize, &'static AtomicUsize)> {
        match symbol {
            b"GdipDrawString" => Some((draw_string as *const () as usize, &REAL_DRAW)),
            b"GdipMeasureString" => Some((measure_string as *const () as usize, &REAL_MEASURE)),
            _ => None,
        }
    }

    fn image(name: &'static str) -> usize {
        let mut images = IMAGES.lock().unwrap_or_else(|e| e.into_inner());
        let images = images.get_or_insert_with(HashMap::new);
        *images.entry(name).or_insert_with(|| {
            let Some(dir) = DIR.get() else { return 0 };
            let path: Vec<u16> = dir.join(format!("{name}.png")).as_os_str().encode_wide_z();
            let mut image = std::ptr::null_mut();
            // SAFETY: a terminated path; GDI+ is started (Homestead draws with it).
            if unsafe { GdipLoadImageFromFile(path.as_ptr(), &mut image) } != 0 || image.is_null() {
                tracing::warn!(icon = name, dir = %dir.display(), "homestead prompts: icon missing; its word stays text");
                return 0;
            }
            image as usize
        })
    }

    trait WideZ {
        fn encode_wide_z(&self) -> Vec<u16>;
    }
    impl WideZ for std::ffi::OsStr {
        fn encode_wide_z(&self) -> Vec<u16> {
            use std::os::windows::ffi::OsStrExt;
            self.encode_wide().chain([0]).collect()
        }
    }

    /// The line with its icons, when a PlayStation pad was used last and every icon it needs is there.
    fn transformed(s: *const u16, len: i32) -> Option<(Vec<u16>, Vec<(usize, usize)>)> {
        use larp_hle::modules::gameinput::{homestead, playstation_pad_last};
        if s.is_null() || !playstation_pad_last() || DIR.get().is_none() {
            return None;
        }
        let len = if len < 0 {
            // SAFETY: GDI+'s rule for -1: the string is terminated.
            (0..).take_while(|&i| unsafe { *s.add(i) } != 0).count()
        } else {
            len as usize
        };
        // SAFETY: the caller's string of that length.
        let text = unsafe { std::slice::from_raw_parts(s, len) };
        if len > 200 {
            return None;
        }
        // R2 is the tabs' only on rc25's own page; 0.4.0's X (its Waypoint) stays Square.
        let tabs_on_r2 = homestead::page_open() && !crate::mods::hs040::rc25_look();
        let (line, icons) = with_icons(text, tabs_on_r2)?;
        let icons: Vec<(usize, usize)> = icons.into_iter().map(|(at, name)| (at, image(name))).collect();
        icons.iter().all(|&(_, img)| img != 0).then_some((line, icons))
    }

    /// A copy of the caller's format that counts the gaps' spaces at the line's ends too.
    unsafe fn format_with_gaps(format: *const GpStringFormat) -> *mut GpStringFormat {
        let mut copy = std::ptr::null_mut();
        // SAFETY: the caller's format (or GDI+'s default), copied.
        unsafe {
            let ok = if format.is_null() {
                let mut default = std::ptr::null_mut();
                GdipStringFormatGetGenericDefault(&mut default) == 0 && GdipCloneStringFormat(default, &mut copy) == 0
            } else {
                GdipCloneStringFormat(format, &mut copy) == 0
            };
            if !ok {
                return std::ptr::null_mut();
            }
            let mut flags = 0;
            GdipGetStringFormatFlags(copy, &mut flags);
            GdipSetStringFormatFlags(copy, flags | StringFormatFlagsMeasureTrailingSpaces);
        }
        copy
    }

    unsafe extern "system" fn measure_string(
        g: *mut GpGraphics,
        s: *const u16,
        len: i32,
        font: *const GpFont,
        rect: *const RectF,
        format: *const GpStringFormat,
        bounds: *mut RectF,
        fitted: *mut i32,
        lines: *mut i32,
    ) -> Status {
        // SAFETY: Homestead's own import, kept before it was replaced.
        let real: MeasureString = unsafe { std::mem::transmute(REAL_MEASURE.load(Ordering::Relaxed)) };
        if let Some((line, _)) = transformed(s, len) {
            let f = unsafe { format_with_gaps(format) };
            if !f.is_null() {
                let st = unsafe { real(g, line.as_ptr(), line.len() as i32, font, rect, f, bounds, fitted, lines) };
                unsafe { GdipDeleteStringFormat(f) };
                return st;
            }
        }
        unsafe { real(g, s, len, font, rect, format, bounds, fitted, lines) }
    }

    unsafe extern "system" fn draw_string(
        g: *mut GpGraphics,
        s: *const u16,
        len: i32,
        font: *const GpFont,
        rect: *const RectF,
        format: *const GpStringFormat,
        brush: *const GpBrush,
    ) -> Status {
        // SAFETY: Homestead's own import, kept before it was replaced.
        let real: DrawString = unsafe { std::mem::transmute(REAL_DRAW.load(Ordering::Relaxed)) };
        let Some((line, icons)) = transformed(s, len) else {
            return unsafe { real(g, s, len, font, rect, format, brush) };
        };
        let f = unsafe { format_with_gaps(format) };
        if f.is_null() {
            return unsafe { real(g, s, len, font, rect, format, brush) };
        }
        let st = unsafe { real(g, line.as_ptr(), line.len() as i32, font, rect, f, brush) };
        unsafe {
            draw_icons(g, &line, font, rect, f, brush, &icons);
            GdipDeleteStringFormat(f);
        }
        st
    }

    /// Each icon in its gap, as tall as the line allows, in the brush's colour.
    unsafe fn draw_icons(
        g: *mut GpGraphics,
        line: &[u16],
        font: *const GpFont,
        rect: *const RectF,
        format: *mut GpStringFormat,
        brush: *const GpBrush,
        icons: &[(usize, usize)],
    ) {
        let icons = &icons[..icons.len().min(32)];
        let ranges: Vec<CharacterRange> = icons.iter().map(|&(at, _)| CharacterRange { First: at as i32, Length: GAP.len() as i32 }).collect();
        // SAFETY: GDI+ objects made and freed here; the caller's graphics, font, rect and brush.
        unsafe {
            if GdipSetStringFormatMeasurableCharacterRanges(format, ranges.len() as i32, ranges.as_ptr()) != 0 {
                return;
            }
            let mut regions: Vec<*mut GpRegion> = Vec::with_capacity(ranges.len());
            for _ in 0..ranges.len() {
                let mut r = std::ptr::null_mut();
                GdipCreateRegion(&mut r);
                regions.push(r);
            }
            let rect = if rect.is_null() { RectF { X: 0.0, Y: 0.0, Width: 0.0, Height: 0.0 } } else { *rect };
            let measured = !regions.iter().any(|r| r.is_null())
                && GdipMeasureCharacterRanges(g, line.as_ptr(), line.len() as i32, font, &rect, format, regions.len() as i32, regions.as_mut_ptr()) == 0;
            let attributes = tint(brush);
            if measured {
                for (&(_, img), &region) in icons.iter().zip(&regions) {
                    let mut b = RectF { X: 0.0, Y: 0.0, Width: 0.0, Height: 0.0 };
                    if GdipGetRegionBounds(region, g, &mut b) != 0 || b.Width <= 0.0 || b.Height <= 0.0 {
                        continue;
                    }
                    let side = b.Width.min(b.Height) * 0.95;
                    let (mut w, mut h) = (0u32, 0u32);
                    GdipGetImageWidth(img as *mut GpImage, &mut w);
                    GdipGetImageHeight(img as *mut GpImage, &mut h);
                    GdipDrawImageRectRect(
                        g,
                        img as *mut GpImage,
                        b.X + (b.Width - side) / 2.0,
                        b.Y + (b.Height - side) / 2.0,
                        side,
                        side,
                        0.0,
                        0.0,
                        w as f32,
                        h as f32,
                        UnitPixel,
                        attributes,
                        0,
                        std::ptr::null_mut(),
                    );
                }
            }
            if !attributes.is_null() {
                GdipDisposeImageAttributes(attributes);
            }
            for r in regions.into_iter().filter(|r| !r.is_null()) {
                GdipDeleteRegion(r);
            }
        }
    }

    /// White icons in a solid brush's colour (its alpha too); others as they are.
    unsafe fn tint(brush: *const GpBrush) -> *mut GpImageAttributes {
        // SAFETY: the caller's brush, read; attributes made here, freed by the caller.
        unsafe {
            let mut kind = -1;
            if brush.is_null() || GdipGetBrushType(brush as *mut GpBrush, &mut kind) != 0 || kind != BrushTypeSolidColor {
                return std::ptr::null_mut();
            }
            let mut argb = 0u32;
            if GdipGetSolidFillColor(brush as *mut GpSolidFill, &mut argb) != 0 {
                return std::ptr::null_mut();
            }
            let c = |shift: u32| ((argb >> shift) & 0xFF) as f32 / 255.0;
            let mut m = ColorMatrix { m: [0.0; 25] };
            m.m[0] = c(16);
            m.m[6] = c(8);
            m.m[12] = c(0);
            m.m[18] = c(24);
            m.m[24] = 1.0;
            let mut attributes = std::ptr::null_mut();
            if GdipCreateImageAttributes(&mut attributes) != 0 {
                return std::ptr::null_mut();
            }
            GdipSetImageAttributesColorMatrix(attributes, ColorAdjustTypeDefault, 1, &m, std::ptr::null(), ColorMatrixFlagsDefault);
            attributes
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn the_footers_pad_words_become_icons() {
        let (line, icons) = with_icons(&wide("D-pad   Browse      X   Tabs      A   Select"), true).unwrap();
        let names: Vec<&str> = icons.iter().map(|i| i.1).collect();
        assert_eq!(names, ["D-Pad", "R2", "Cross"]);
        let expect: Vec<u16> = [&GAP[..], &wide("   Browse      "), &GAP, &wide("   Tabs      "), &GAP, &wide("   Select")].concat();
        assert_eq!(line, expect);
        assert_eq!(icons[0].0, 0);
        assert_eq!(&line[icons[2].0..icons[2].0 + 2], &GAP);
        // Square for X away from the page's tabs.
        assert_eq!(with_icons(&wide("X   Tabs"), false).unwrap().1[0].1, "Square");
    }

    #[test]
    fn a_badge_alone_and_two_icons_of_one_word() {
        let (line, icons) = with_icons(&wide("B"), false).unwrap();
        assert_eq!((line, icons), (GAP.to_vec(), vec![(0, "Circle")]));
        let (line, icons) = with_icons(&wide("Navigate and adjust      LB / RB   Section"), false).unwrap();
        assert_eq!(icons.iter().map(|i| i.1).collect::<Vec<_>>(), ["L1", "R1"]);
        assert_eq!(line[icons[1].0 - 1], BETWEEN);
    }

    #[test]
    fn other_text_is_left_alone() {
        for s in ["Back", "Resume", "Buy here to own a home", "A home", "Esc", "R", "Tab   Switch tabs"] {
            assert!(with_icons(&wide(s), true).is_none(), "{s}");
        }
    }
}
