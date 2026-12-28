//! rc25's look, drawn for a page of 0.4.0's (`Page`): its sizes, colours and type taken from rc25's
//! own drawing, recorded at 2560 x 1440 (`record`), and scaled to the picture asked for. The page is
//! drawn with GDI+ straight into the picture's pixels (premultiplied BGRA, as 0.4.0's window takes).

use super::{is_grid, top_tab, Body, Cols, Page, Row, TABS};
use std::collections::HashMap;
use windows_sys::Win32::Graphics::GdiPlus::*;

/// GDI+'s 32-bit premultiplied ARGB pixels (`PixelFormat32bppPARGB`).
const PARGB: i32 = 0xE200B;
/// GDI+'s 32-bit ARGB pixels, not premultiplied (`PixelFormat32bppARGB`), as 0.4.0's photos.
const ARGB: i32 = 0x26200A;

/// The size rc25's layout was recorded at.
const W: f32 = 2560.0;
const H: f32 = 1440.0;

// rc25's colours.
const CREAM: u32 = 0xFFFF_F2D8;
const MUTED: u32 = 0xFFCB_BFD1;
const ACCENT: u32 = 0xFFFF_7882;
const GREEN: u32 = 0xFF84_E5C5;
const CARD: u32 = 0xFF23_182C;
const CARD_ON: u32 = 0xFF36_2337;
const SECTION_ON: u32 = 0xFF48_283E;
const BUTTON: u32 = 0x8721_1629;
const HAIR: u32 = 0x32FF_F2D8;
const SHADOW: u32 = 0x4413_051C;
const INK: u32 = 0xFF21_1629;
const TINT: u32 = 0xF221_1629;

const IMPACT: &str = "Impact";
const SEMI: &str = "Segoe UI Semibold";
const UI: &str = "Segoe UI";

/// Text alignment, as GDI+'s `StringAlignment`.
#[derive(Clone, Copy)]
enum Align {
    Left = 0,
    Centre = 1,
    Right = 2,
}

/// GDI+ drawing of one picture, in rc25's coordinates.
struct Canvas {
    g: *mut GpGraphics,
    fonts: HashMap<(&'static str, u32), *mut GpFont>,
    families: HashMap<&'static str, *mut GpFontFamily>,
    /// Pixels per rc25 unit, across and down (`new`'s world transform); 0 where pictures are drawn
    /// as they are (not through `SIZED`).
    scale: (f32, f32),
}

/// Pictures as drawn before, each at the size in pixels it took (its source, its box's width and
/// height in pixels, and its crop), oldest first: scaling a large picture with GDI+'s bicubic
/// filter takes tens of milliseconds, a copy of one already scaled very little.
static SIZED: std::sync::Mutex<Vec<(SizedKey, usize)>> = std::sync::Mutex::new(Vec::new());
type SizedKey = (usize, u32, u32, [u32; 4]);
/// How many pixels `SIZED` keeps at most (about 200 MB): the oldest go first.
const SIZED_PIXELS: usize = 50_000_000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

impl Canvas {
    /// # Safety
    /// `g` is a live graphics, drawn on this thread only.
    unsafe fn new(g: *mut GpGraphics, width: f32, height: f32) -> Self {
        // SAFETY: the caller's graphics.
        unsafe {
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipScaleWorldTransform(g, width / W, height / H, MatrixOrderPrepend);
        }
        Self { g, fonts: HashMap::new(), families: HashMap::new(), scale: (width / W, height / H) }
    }

    fn font(&mut self, family: &'static str, size: f32) -> *mut GpFont {
        let key = (family, size.to_bits());
        if let Some(f) = self.fonts.get(&key) {
            return *f;
        }
        let fam = *self.families.entry(family).or_insert_with(|| {
            let name = wide_z(family);
            let mut f = std::ptr::null_mut();
            // SAFETY: a terminated name; no collection (the system's fonts).
            unsafe { GdipCreateFontFamilyFromName(name.as_ptr(), std::ptr::null_mut(), &mut f) };
            f
        });
        let mut font = std::ptr::null_mut();
        if !fam.is_null() {
            // SAFETY: a live family; pixels, as rc25's (unit 2).
            unsafe { GdipCreateFont(fam, size, FontStyleRegular, UnitPixel, &mut font) };
        }
        self.fonts.insert(key, font);
        font
    }

    fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
        let mut path = std::ptr::null_mut();
        let d = (2.0 * r).min(w).min(h);
        // SAFETY: a new path, filled in here.
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            if d <= 0.0 {
                GdipAddPathRectangle(path, x, y, w, h);
            } else {
                GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
                GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
                GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
                GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            }
            GdipClosePathFigure(path);
        }
        path
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, argb: u32) {
        let path = Self::rounded(x, y, w, h, r);
        let mut brush = std::ptr::null_mut();
        // SAFETY: GDI+ objects made and freed here.
        unsafe {
            GdipCreateSolidFill(argb, &mut brush);
            GdipFillPath(self.g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
            GdipDeletePath(path);
        }
    }

    fn stroke(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, argb: u32) {
        let path = Self::rounded(x, y, w, h, r);
        let mut pen = std::ptr::null_mut();
        // SAFETY: GDI+ objects made and freed here.
        unsafe {
            GdipCreatePen1(argb, width, UnitWorld, &mut pen);
            GdipDrawPath(self.g, pen, path);
            GdipDeletePen(pen);
            GdipDeletePath(path);
        }
    }

    /// Joined lines through `points`, as rc25 draws its little icons.
    fn lines(&mut self, points: &[(f32, f32)], width: f32, argb: u32) {
        let mut pen = std::ptr::null_mut();
        // SAFETY: GDI+ objects made and freed here.
        unsafe {
            GdipCreatePen1(argb, width, UnitWorld, &mut pen);
            GdipSetPenStartCap(pen, LineCapRound);
            GdipSetPenEndCap(pen, LineCapRound);
            GdipSetPenLineJoin(pen, LineJoinRound);
            for w in points.windows(2) {
                GdipDrawLine(self.g, pen, w[0].0, w[0].1, w[1].0, w[1].1);
            }
            GdipDeletePen(pen);
        }
    }

    /// Text in a box, one line, trimmed with an ellipsis, as rc25's (`align`, centred up and down).
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, s: &str, x: f32, y: f32, w: f32, h: f32, family: &'static str, size: f32, argb: u32, align: Align) {
        self.text_with(s, x, y, w, h, family, size, argb, align, true);
    }

    /// The same, wrapping onto more lines where `one_line` is false (then from the top).
    #[allow(clippy::too_many_arguments)]
    fn text_with(&mut self, s: &str, x: f32, y: f32, w: f32, h: f32, family: &'static str, size: f32, argb: u32, align: Align, one_line: bool) {
        if s.is_empty() {
            return;
        }
        let font = self.font(family, size);
        if font.is_null() {
            return;
        }
        let text = wide(s);
        let rect = RectF { X: x, Y: y, Width: w, Height: h };
        let mut format = std::ptr::null_mut();
        let mut brush = std::ptr::null_mut();
        // SAFETY: GDI+ objects made and freed here; the text's length given.
        unsafe {
            GdipCreateStringFormat(0, 0, &mut format);
            GdipSetStringFormatAlign(format, align as i32);
            GdipSetStringFormatLineAlign(format, if one_line { StringAlignmentCenter } else { StringAlignmentNear });
            GdipSetStringFormatTrimming(format, StringTrimmingEllipsisCharacter);
            if one_line {
                GdipSetStringFormatFlags(format, StringFormatFlagsNoWrap as i32);
            }
            GdipCreateSolidFill(argb, &mut brush);
            crate::mods::prompts::draw_text(self.g, text.as_ptr(), text.len() as i32, font, &rect, format, brush as *mut GpBrush);
            GdipDeleteBrush(brush as *mut GpBrush);
            GdipDeleteStringFormat(format);
        }
    }

    /// How wide `s` is set in that font.
    fn measure(&mut self, s: &str, family: &'static str, size: f32) -> f32 {
        let font = self.font(family, size);
        if font.is_null() || s.is_empty() {
            return 0.0;
        }
        let text = wide(s);
        let rect = RectF { X: 0.0, Y: 0.0, Width: 10_000.0, Height: 1_000.0 };
        let mut out = RectF { X: 0.0, Y: 0.0, Width: 0.0, Height: 0.0 };
        // SAFETY: the text's length given; out-pointers ours.
        unsafe {
            GdipMeasureString(self.g, text.as_ptr(), text.len() as i32, font, &rect, std::ptr::null(), &mut out, std::ptr::null_mut(), std::ptr::null_mut());
        }
        out.Width
    }

    /// A picture in a box, cropped to fill it, within a rounded clip (`r` 0: none).
    fn image(&mut self, image: *mut GpImage, x: f32, y: f32, w: f32, h: f32, r: f32) {
        if image.is_null() {
            return;
        }
        let (mut iw, mut ih) = (0u32, 0u32);
        // SAFETY: a live image; out-pointers ours.
        unsafe {
            GdipGetImageWidth(image, &mut iw);
            GdipGetImageHeight(image, &mut ih);
        }
        if iw == 0 || ih == 0 {
            return;
        }
        let (iw, ih) = (iw as f32, ih as f32);
        // Cover: the largest part of the picture with the box's proportions, from its centre.
        let (sw, sh) = if iw / ih > w / h { (ih * w / h, ih) } else { (iw, iw * h / w) };
        let (sx, sy) = ((iw - sw) / 2.0, (ih - sh) / 2.0);
        // The picture scaled to the box's pixels once, then copied (`SIZED`).
        let sized = self.sized(image, w, h, [sx, sy, sw, sh]);
        // SAFETY: GDI+ objects made and freed here; the caller's image.
        unsafe {
            let path = if r > 0.0 { Self::rounded(x, y, w, h, r) } else { std::ptr::null_mut() };
            if !path.is_null() {
                GdipSetClipPath(self.g, path, CombineModeReplace);
            }
            match sized {
                Some((s, pw, ph)) => {
                    GdipSetInterpolationMode(self.g, InterpolationModeNearestNeighbor);
                    GdipDrawImageRectRect(self.g, s, x, y, w, h, 0.0, 0.0, pw as f32, ph as f32, UnitPixel, std::ptr::null(), 0, std::ptr::null_mut());
                    GdipSetInterpolationMode(self.g, InterpolationModeHighQualityBicubic);
                }
                None => {
                    GdipDrawImageRectRect(self.g, image, x, y, w, h, sx, sy, sw, sh, UnitPixel, std::ptr::null(), 0, std::ptr::null_mut());
                }
            }
            if !path.is_null() {
                GdipResetClip(self.g);
                GdipDeletePath(path);
            }
        }
    }

    /// `image`'s part `crop` (x, y, width, height in its pixels) scaled to the box `w` x `h` in
    /// pixels, as drawn before or made now: the bitmap and its width and height.
    fn sized(&self, image: *mut GpImage, w: f32, h: f32, crop: [f32; 4]) -> Option<(*mut GpImage, u32, u32)> {
        let (kx, ky) = self.scale;
        let (pw, ph) = ((w * kx).round() as u32, (h * ky).round() as u32);
        if kx <= 0.0 || pw == 0 || ph == 0 || (pw as usize) * (ph as usize) > SIZED_PIXELS / 2 {
            return None;
        }
        let key: SizedKey = (image as usize, pw, ph, crop.map(f32::to_bits));
        let mut all = SIZED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, b)) = all.iter().find(|(k, _)| *k == key) {
            return Some((*b as *mut GpImage, pw, ph));
        }
        let mut made = std::ptr::null_mut();
        // SAFETY: GDI+ objects made here; the bitmap is kept in `SIZED` until it is let go below.
        unsafe {
            if GdipCreateBitmapFromScan0(pw as i32, ph as i32, 0, PARGB, std::ptr::null(), &mut made) != 0 || made.is_null() {
                return None;
            }
            let mut g = std::ptr::null_mut();
            GdipGetImageGraphicsContext(made as *mut GpImage, &mut g);
            if g.is_null() {
                GdipDisposeImage(made as *mut GpImage);
                return None;
            }
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            let [sx, sy, sw, sh] = crop;
            GdipDrawImageRectRect(g, image, 0.0, 0.0, pw as f32, ph as f32, sx, sy, sw, sh, UnitPixel, std::ptr::null(), 0, std::ptr::null_mut());
            GdipDeleteGraphics(g);
        }
        all.push((key, made as usize));
        // The oldest let go while all of them are more than `SIZED_PIXELS`.
        while all.iter().map(|((_, w, h, _), _)| *w as usize * *h as usize).sum::<usize>() > SIZED_PIXELS && all.len() > 1 {
            let (_, old) = all.remove(0);
            // SAFETY: a bitmap of ours, no longer drawn (this thread draws them, under this lock).
            unsafe { GdipDisposeImage(old as *mut GpImage) };
        }
        Some((made as *mut GpImage, pw, ph))
    }

    /// A whole picture fitted in a box, keeping its proportions, centred.
    fn picture(&mut self, image: *mut GpImage, x: f32, y: f32, w: f32, h: f32) {
        let (mut iw, mut ih) = (0u32, 0u32);
        // SAFETY: a live image; out-pointers ours.
        unsafe {
            GdipGetImageWidth(image, &mut iw);
            GdipGetImageHeight(image, &mut ih);
        }
        if iw == 0 || ih == 0 {
            return;
        }
        let k = (w / iw as f32).min(h / ih as f32);
        let (dw, dh) = (iw as f32 * k, ih as f32 * k);
        // SAFETY: the caller's image.
        unsafe { GdipDrawImageRect(self.g, image, x + (w - dw) / 2.0, y + (h - dh) / 2.0, dw, dh) };
    }

    /// A left-to-right gradient over a box.
    fn gradient(&mut self, x: f32, y: f32, w: f32, h: f32, from: u32, to: u32, vertical: bool) {
        let rect = RectF { X: x, Y: y, Width: w, Height: h };
        let mut brush = std::ptr::null_mut();
        let mode = if vertical { LinearGradientModeVertical } else { LinearGradientModeHorizontal };
        // SAFETY: GDI+ objects made and freed here.
        unsafe {
            GdipCreateLineBrushFromRect(&rect, from, to, mode, WrapModeTileFlipXY, &mut brush);
            GdipFillRectangle(self.g, brush as *mut GpBrush, x, y, w, h);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: fonts and families made by this canvas.
        unsafe {
            for f in self.fonts.values() {
                if !f.is_null() {
                    GdipDeleteFont(*f);
                }
            }
            for f in self.families.values() {
                if !f.is_null() {
                    GdipDeleteFontFamily(*f);
                }
            }
        }
    }
}

/// Pictures by path, loaded once, with a blurred copy for backdrops.
#[derive(Default)]
pub struct Pictures {
    loaded: HashMap<String, usize>,
    blurred: HashMap<String, usize>,
    /// The pixels of the photos made pictures (`photo`), for as long as they are.
    photos: Vec<Box<[u32]>>,
}

impl Pictures {
    fn get(&mut self, path: &str) -> *mut GpImage {
        if path.is_empty() {
            return std::ptr::null_mut();
        }
        *self.loaded.entry(path.to_string()).or_insert_with(|| {
            let name = wide_z(path);
            let mut image = std::ptr::null_mut();
            // SAFETY: a terminated path.
            if unsafe { GdipLoadImageFromFile(name.as_ptr(), &mut image) } != 0 {
                return 0;
            }
            image as usize
        }) as *mut GpImage
    }

    /// The photo 0.4.0 read of the car `name` (`photos`), made a picture once.
    fn photo(&mut self, name: &str) -> Option<*mut GpImage> {
        let key = format!("photo:{name}");
        if let Some(i) = self.loaded.get(&key) {
            return Some(*i as *mut GpImage);
        }
        let pixels = super::photos::get(name)?;
        let mut own: Box<[u32]> = pixels.as_slice().into();
        let mut image = std::ptr::null_mut();
        // SAFETY: a bitmap over our own pixels, which are kept with it (`photos`).
        let made = unsafe { GdipCreateBitmapFromScan0(super::photos::WIDTH as i32, super::photos::HEIGHT as i32, (super::photos::WIDTH * 4) as i32, ARGB, own.as_mut_ptr().cast(), &mut image) };
        if made != 0 || image.is_null() {
            return None;
        }
        self.photos.push(own);
        self.loaded.insert(key, image as usize);
        Some(image as *mut GpImage)
    }

    /// The picture made small (48 x 27) so that drawn large it is a soft blur, as rc25's backdrop.
    fn blurred(&mut self, path: &str) -> *mut GpImage {
        if let Some(b) = self.blurred.get(path) {
            return *b as *mut GpImage;
        }
        let image = self.get(path);
        let mut small = std::ptr::null_mut();
        if !image.is_null() {
            // SAFETY: GDI+ objects made here; the bitmap is kept.
            unsafe {
                if GdipCreateBitmapFromScan0(48, 27, 0, PARGB, std::ptr::null(), &mut small) == 0 {
                    let mut g = std::ptr::null_mut();
                    GdipGetImageGraphicsContext(small as *mut GpImage, &mut g);
                    if !g.is_null() {
                        GdipSetInterpolationMode(g, InterpolationModeHighQualityBilinear);
                        let mut c = Canvas { g, fonts: HashMap::new(), families: HashMap::new(), scale: (0.0, 0.0) };
                        c.image(image, 0.0, 0.0, 48.0, 27.0, 0.0);
                        drop(c);
                        GdipDeleteGraphics(g);
                    }
                }
            }
        }
        self.blurred.insert(path.to_string(), small as usize);
        small as *mut GpImage
    }
}

/// `p` drawn with rc25's look into `pixels` (`width` x `height`, premultiplied BGRA, rows of
/// `width`). `pictures` keeps loaded pictures between calls. `heading`: the tab L1 or R1 is on the
/// way to, lit in the header before 0.4.0 has its page. `cols`: the pad's two columns' focus (the
/// group shown on Vehicles). False where GDI+ refused the picture.
pub fn draw(p: &Page, pixels: &mut [u32], width: usize, height: usize, pictures: &mut Pictures, order: bool, heading: Option<usize>, cols: Option<&Cols>) -> bool {
    if pixels.len() < width * height || width == 0 || height == 0 {
        return false;
    }
    let mut bitmap = std::ptr::null_mut();
    let mut g = std::ptr::null_mut();
    // SAFETY: a bitmap over the caller's pixels, for as long as this call; freed before returning.
    unsafe {
        if GdipCreateBitmapFromScan0(width as i32, height as i32, (width * 4) as i32, PARGB, pixels.as_mut_ptr().cast(), &mut bitmap) != 0 {
            return false;
        }
        GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut g);
        if g.is_null() {
            GdipDisposeImage(bitmap as *mut GpImage);
            return false;
        }
        GdipGraphicsClear(g, 0);
        let mut c = Canvas::new(g, width as f32, height as f32);
        set_buttons(Vec::new());
        page(&mut c, p, pictures, order, heading, cols);
        drop(c);
        GdipDeleteGraphics(g);
        GdipDisposeImage(bitmap as *mut GpImage);
    }
    true
}

fn page(c: &mut Canvas, p: &Page, pictures: &mut Pictures, order: bool, heading: Option<usize>, cols: Option<&Cols>) {
    // A choice of a home's page (Parking) shows its own card in 0.4.0: the home's stays in rc25's.
    let stood;
    let p = match home_card(p) {
        Some(card) => {
            stood = Page { card: Some(card), ..p.clone() };
            &stood
        }
        None => p,
    };
    let picture = p.card.as_ref().map(|k| k.picture.clone()).filter(|s| !s.is_empty()).or_else(|| match &p.body {
        Body::List { rows, chosen: Some(i), .. } => rows.get(*i).map(|r| r.picture.clone()).filter(|s| !s.is_empty()),
        _ => None,
    });
    let home = is_home(p);
    if home {
        home_backdrop(c, picture.as_deref().map(|s| pictures.get(s)).unwrap_or(std::ptr::null_mut()));
    } else {
        backdrop(c, picture.as_deref().map(|s| pictures.blurred(s)).unwrap_or(std::ptr::null_mut()));
    }
    header(c, p, pictures, heading);
    // The left column's focus, on a page of two (`pad`): the footer's help and hints follow it.
    let mut left = None;
    let mut help = None;
    match &p.body {
        Body::List { rows, chosen, .. } if is_grid(p) => grid(c, p, rows, *chosen, pictures, order),
        Body::List { .. } if home => home_page(c, p),
        Body::List { notes, rows, chosen } => {
            left = cols.filter(|_| p.tabs.len() > 1).map(|f| f.left);
            let chosen = if left == Some(true) { None } else { *chosen };
            if left == Some(true) {
                help = Some(String::new());
            }
            list(c, p, rows, chosen, notes, left);
        }
        Body::Vehicles(_) => {
            // The kinds down the left; on the right every home's spaces under the kind, a block
            // each, as cards of their cars' photos or free spaces (and the cars kept elsewhere).
            // 0.4.0's page of spaces for a car it moves is Vehicles with the car carried.
            let moving = super::moving(p);
            let (kind, at) = match cols {
                Some(f) => {
                    left = Some(f.left);
                    (f.kind, (!f.left).then_some((f.group, f.row)))
                }
                None => (0, super::chosen_block(p, 0)),
            };
            let carried = moving.map(|name| (name, p.actions.iter().any(|a| a.label == "Put it here")));
            let kinds: Vec<(String, String)> = super::KINDS.iter().map(|k| (k.to_string(), String::new())).collect();
            let title = if moving.is_some() { "Vehicles".to_string() } else { p.title.clone() };
            let shown = Page { help: String::new(), title, ..p.clone() };
            settings_like(c, &shown, &kinds, Some(kind), &[], None, &[], left);
            stacked(c, &super::blocks(p, kind), kind, at, carried, pictures);
            // The chosen one's help is under the list.
            help = Some(String::new());
        }
        Body::Wheel(choices) => settings_like(c, p, &[], None, choices, None, &[], None),
        Body::Unknown => {}
    }
    footer(c, p, help.as_deref(), left);
}


/// The last home's page drawn: its title, its choices' labels and its card.
static LAST_HOME: std::sync::Mutex<Option<(String, Vec<String>, super::Card)>> = std::sync::Mutex::new(None);

/// The home's card for `p` where `p` is that home's page with another card (a choice's): the same
/// title and choices as the home's page drawn last. Kept from `p` where `p` is a home's page.
fn home_card(p: &Page) -> Option<super::Card> {
    let Body::List { rows, .. } = &p.body else { return None };
    let labels: Vec<String> = rows.iter().map(|r| r.label.clone()).collect();
    let std::result::Result::Ok(mut last) = LAST_HOME.lock() else { return None };
    if is_home(p) {
        *last = Some((p.title.clone(), labels, p.card.clone()?));
        return None;
    }
    let (title, was, card) = last.as_ref()?;
    (!p.title.is_empty() && *title == p.title && *was == labels).then(|| card.clone())
}

/// A home's own page: its name for a title and its card.
fn is_home(p: &Page) -> bool {
    p.card.as_ref().is_some_and(|k| !k.name.is_empty() && k.name == p.title && !k.picture.is_empty())
}

/// rc25's backdrop: the chosen home's picture blurred, under its plum tint.
fn backdrop(c: &mut Canvas, blurred: *mut GpImage) {
    c.fill(0.0, 0.0, W, H, 0.0, 0xFF2A_1E33);
    c.image(blurred, -40.0, -40.0, W + 80.0, H + 80.0, 0.0);
    c.fill(0.0, 0.0, W, H, 0.0, TINT);
}

/// rc25's backdrop on a home's page: the picture itself, darkened towards the text on the left.
fn home_backdrop(c: &mut Canvas, image: *mut GpImage) {
    c.fill(0.0, 0.0, W, H, 0.0, INK);
    c.image(image, 0.0, 0.0, W, H, 0.0);
    c.fill(0.0, 0.0, W, H, 0.0, 0x5521_1629);
    c.gradient(0.0, 0.0, 1400.0, H, 0xF021_1629, 0x0021_1629, false);
    c.gradient(0.0, 0.0, W, 260.0, 0xC021_1629, 0x0021_1629, true);
    c.gradient(0.0, 1180.0, W, 260.0, 0x0021_1629, 0xD021_1629, true);
}

/// The logo rc25's builds showed (`homestead-dark.png`), where it was put beside the mod.
/// Where the last page drawn put its choices as rc25's buttons (a home's page): each one's line
/// (0 the top) and the middle of it across, in the order of the choices. Empty: not as buttons.
static BUTTONS: std::sync::Mutex<Vec<(usize, f32)>> = std::sync::Mutex::new(Vec::new());

/// The buttons of the last page drawn (`BUTTONS`).
pub fn buttons() -> Vec<(usize, f32)> {
    BUTTONS.lock().map(|b| b.clone()).unwrap_or_default()
}

fn set_buttons(b: Vec<(usize, f32)>) {
    if let std::result::Result::Ok(mut g) = BUTTONS.lock() {
        *g = b;
    }
}

static LOGO: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// The logo is at `path` (read when it is first drawn; without it the name is set in Impact).
pub fn logo_at(path: std::path::PathBuf) {
    let _ = LOGO.set(path);
}

fn header(c: &mut Canvas, p: &Page, pictures: &mut Pictures, heading: Option<usize>) {
    let logo = LOGO.get().map(|l| pictures.get(&l.to_string_lossy())).unwrap_or(std::ptr::null_mut());
    if logo.is_null() {
        c.text("HOMESTEAD", 126.7, 80.0, 400.0, 114.7, IMPACT, 66.7, CREAM, Align::Left);
    } else {
        c.picture(logo, 130.0, 78.0, 360.0, 120.0);
    }
    let on = heading.or_else(|| top_tab(p));
    // Five tabs where rc25 had four: the same width, the row centred where rc25's was, with the
    // pad's L1 and R1 at its ends (the prompts draw them as icons).
    let step = 250.67;
    let first = 1274.7 - (step * (TABS.len() - 1) as f32 + 240.0) / 2.0;
    c.text("LB", first - 100.0, 100.0, 90.0, 66.7, SEMI, 33.3, CREAM, Align::Centre);
    c.text("RB", first + step * (TABS.len() - 1) as f32 + 250.0, 100.0, 90.0, 66.7, SEMI, 33.3, CREAM, Align::Centre);
    for (i, name) in TABS.iter().enumerate() {
        let x = first + step * i as f32;
        let colour = if on == Some(i) { CREAM } else { MUTED };
        c.text(name, x, 86.7, 240.0, 93.3, SEMI, 33.3, colour, Align::Centre);
        if on == Some(i) {
            c.fill(x + 18.6, 176.0, 202.7, 5.3, 2.7, ACCENT);
        }
    }
    c.text(&p.money, 2133.3, 98.7, 298.7, 72.0, SEMI, 34.7, CREAM, Align::Right);
}

/// The footer: Back, a note, and the page's actions as rc25's key hints.
fn footer(c: &mut Canvas, p: &Page, help: Option<&str>, left: Option<bool>) {
    c.fill(128.0, 1278.7, 274.7, 93.3, 13.3, CARD);
    c.stroke(129.3, 1280.0, 272.0, 90.7, 12.0, 2.7, HAIR);
    c.lines(&[(176.0, 1312.0), (162.7, 1325.3), (176.0, 1338.7)], 4.7, CREAM);
    c.text("Back", 196.0, 1278.7, 113.3, 93.3, SEMI, 36.0, CREAM, Align::Left);
    c.stroke(314.3, 1299.7, 54.0, 51.3, 7.0, 2.0, MUTED);
    c.text("B", 313.3, 1298.7, 56.0, 53.3, SEMI, 28.0, CREAM, Align::Centre);
    let hints = hints(p, left).join("      ");
    if is_grid(p) {
        let count = match &p.body {
            Body::List { rows, .. } => rows.len(),
            _ => 0,
        };
        pin(c, 470.7, 1308.7, MUTED);
        let noun = if top_tab(p) == Some(2) { "garages" } else { "homes" };
        c.text(&format!("{count}  {noun}"), 509.3, 1285.3, 466.7, 80.0, UI, 32.0, MUTED, Align::Left);
        c.text(&hints, 1533.3, 1285.3, 898.7, 80.0, UI, 30.7, CREAM, Align::Right);
    } else {
        // The hints as wide as they are, the help in the rest.
        let wide = (c.measure(&hints, UI, 30.7) + 24.0).clamp(498.7, 1300.0);
        c.text(help.unwrap_or(&p.help), 450.7, 1286.7, 2432.0 - wide - 40.0 - 450.7, 77.3, UI, 32.0, CREAM, Align::Left);
        c.text(&hints, 2432.0 - wide, 1286.7, wide, 77.3, UI, 30.7, CREAM, Align::Right);
    }
}

/// The page's actions as the footer's hints, for the pad whichever device 0.4.0 wrote them for.
/// Its section switch (LB / RB on the pad, Tab on the keyboard) is the pad's LT / RT here
/// (`pad`), shown on a page of rows with sections (Settings' own does not offer it) and nowhere
/// else: elsewhere the triggers do nothing. On a page of two columns (`left` the left one's focus)
/// the sections are gone down with the D-pad: the left one shows A, the right one the actions.
fn hints(p: &Page, left: Option<bool>) -> Vec<String> {
    if left == Some(true) {
        return vec!["A   Select".to_string()];
    }
    let mut out: Vec<String> = Vec::new();
    let sections = left.is_none() && p.tabs.len() > 1 && !is_grid(p) && matches!(p.body, Body::List { .. });
    for a in &p.actions {
        if a.label.is_empty() || matches!(a.label.as_str(), "Close" | "Back") {
            continue;
        }
        let hint = if is_section(&a.key) {
            // On the cards the header's L1 and R1 change tabs; the triggers have nothing there.
            if is_grid(p) || left.is_some() {
                continue;
            }
            "LT / RT   Section".to_string()
        } else if a.key.is_empty() {
            a.label.clone()
        } else {
            match key_word(&a.key) {
                Some(word) => format!("{word}   {}", a.label),
                None => continue,
            }
        };
        if !out.contains(&hint) {
            out.push(hint);
        }
    }
    let section = "LT / RT   Section".to_string();
    if sections && !out.contains(&section) {
        out.push(section);
    }
    out
}

/// Whether `key` is 0.4.0's section switch, as it writes it for the pad or the keyboard.
fn is_section(key: &str) -> bool {
    matches!(key, "LB / RB" | "LB RB" | "LB/RB" | "Tab")
}

/// 0.4.0's name for a key, as rc25's hints write it for the pad (the prompts turn it to an icon);
/// `None` for a keyboard key with nothing on the pad.
fn key_word(key: &str) -> Option<&str> {
    let arrows = !key.is_empty() && key.chars().all(|c| matches!(c, '↑' | '↓' | '←' | '→' | ' '));
    Some(match key {
        _ if arrows => "D-pad",
        "Enter" | "Space" => "A",
        "Esc" | "Escape" | "Backspace" => "B",
        k if k.chars().count() == 1 && k.chars().all(|c| c.is_ascii_alphabetic()) && !matches!(k, "A" | "B" | "X" | "Y") => return None,
        k => k,
    })
}

/// rc25's map pin, its point at (`x`, `y` + 33).
fn pin(c: &mut Canvas, x: f32, y: f32, colour: u32) {
    let pts = [(0.0, 33.3), (-10.0, 21.6), (-13.4, 15.0), (-13.4, 8.3), (-10.0, 3.3), (-5.0, 0.0), (5.0, 0.0), (10.0, 3.3), (13.3, 8.3), (13.3, 15.0), (10.0, 21.6), (0.0, 33.3)];
    let pts: Vec<(f32, f32)> = pts.iter().map(|(a, b)| (x + a, y + b)).collect();
    c.lines(&pts, 3.1, colour);
    c.stroke(x - 3.6, y + 8.2, 7.2, 7.2, 3.6, 2.4, colour);
}

/// rc25's arrow (→), its tip at (`x`, `y`).
fn arrow(c: &mut Canvas, x: f32, y: f32, colour: u32) {
    c.lines(&[(x - 38.8, y), (x, y)], 3.6, colour);
    c.lines(&[(x - 15.5, y - 15.5), (x, y), (x - 15.5, y + 15.6)], 3.6, colour);
}

/// A heading in rc25's Impact, and the page's sort as rc25's order button.
fn heading(c: &mut Canvas, text: &str) {
    c.text(&text.to_uppercase(), 122.7, 254.7, 1500.0, 146.7, IMPACT, 101.3, CREAM, Align::Left);
}

fn button(c: &mut Canvas, label: &str, x: f32, y: f32, w: f32, h: f32, size: f32, on: bool) {
    if on {
        c.fill(x, y, w, h, 10.7, ACCENT);
        c.stroke(x + 2.0, y + 2.0, w - 4.0, h - 4.0, 9.3, 4.0, CREAM);
        c.text(label, x, y, w, h, SEMI, size, INK, Align::Centre);
    } else {
        c.fill(x, y, w, h, 10.7, BUTTON);
        c.stroke(x + 1.0, y + 1.0, w - 2.0, h - 2.0, 10.0, 2.0, HAIR);
        c.text(label, x, y, w, h, SEMI, size, CREAM, Align::Centre);
    }
}

/// rc25's listing page: three cards a page, the chosen one outlined.
fn grid(c: &mut Canvas, p: &Page, rows: &[Row], chosen: Option<usize>, pictures: &mut Pictures, order: bool) {
    let tab = p.tab.and_then(|t| p.tabs.get(t)).cloned().unwrap_or_else(|| p.title.clone());
    heading(c, if p.title == "Nearby" { "Nearby" } else if tab == "For sale" { "For sale" } else if tab == "Owned" { "My Homes" } else { &tab });
    if let Some(sort) = p.actions.iter().find(|a| a.label.starts_with("Sort")) {
        button(c, &sort.label, 2018.7, 298.7, 413.3, 72.0, 29.3, order);
    }
    if rows.is_empty() {
        c.lines(&[(1221.3, 613.3), (1280.0, 565.3), (1338.7, 613.3)], 9.8, GREEN);
        c.lines(&[(1242.7, 597.3), (1242.7, 666.7), (1269.3, 666.7), (1269.3, 629.3), (1290.7, 629.3), (1290.7, 666.7), (1317.3, 666.7), (1317.3, 597.3)], 9.8, GREEN);
        let note = match &p.body {
            Body::List { notes, .. } => notes.first().cloned(),
            _ => None,
        };
        c.text(note.as_deref().unwrap_or("Nothing here yet."), 373.3, 706.7, 1813.3, 120.0, SEMI, 53.3, CREAM, Align::Centre);
        return;
    }
    let chosen = chosen.unwrap_or(0).min(rows.len() - 1);
    let first = chosen / 3 * 3;
    let pages = rows.len().div_ceil(3);
    for (slot, i) in (first..rows.len().min(first + 3)).enumerate() {
        let r = &rows[i];
        let on = i == chosen;
        // With the sort button focused, no card is lit.
        let lit = on && !order;
        let x = 128.0 + 782.67 * slot as f32;
        c.fill(x, 454.7, 738.7, 736.0, 20.0, SHADOW);
        c.fill(x, 441.3, 738.7, 733.3, 18.7, if lit { CARD_ON } else { CARD });
        c.image(pictures.get(&r.picture), x + 2.0, 443.0, 735.0, 420.0, 17.0);
        c.stroke(x + 0.7, 442.0, 737.3, 732.0, 17.0, 1.3, HAIR);
        if lit {
            c.stroke(x - 3.3, 438.0, 745.3, 740.0, 19.3, 6.7, ACCENT);
        }
        pin(c, x + 59.3, 906.1, MUTED);
        c.text(&r.line, x + 94.7, 889.3, 608.0, 65.3, UI, 29.3, MUTED, Align::Left);
        c.text(&r.label, x + 36.0, 954.7, 680.0, 81.3, SEMI, 48.0, CREAM, Align::Left);
        c.fill(x + 40.0, 1053.3, 658.7, 2.0, 0.0, HAIR);
        // Only the chosen home's price is in the page; the others show where they are.
        let price = if on { p.card.as_ref().and_then(|k| k.facts.iter().find(|f| f.0 == "Price")).map(|f| f.1.clone()) } else { None };
        c.text(price.as_deref().unwrap_or(&r.value), x + 36.0, 1072.0, 526.7, 72.0, SEMI, 40.0, ACCENT, Align::Left);
        arrow(c, x + 693.4, 1107.3, if lit { ACCENT } else { CREAM });
    }
    // The pager.
    button(c, "‹", 1050.7, 1294.7, 96.0, 74.7, 29.3, false);
    c.text(&format!("{}  /  {}", first / 3 + 1, pages), 1148.0, 1294.7, 264.0, 74.7, SEMI, 32.0, CREAM, Align::Centre);
    button(c, "›", 1413.3, 1294.7, 96.0, 74.7, 29.3, false);
}

/// rc25's home page: the home's picture behind its name, price and facts, its choices as buttons.
fn home_page(c: &mut Canvas, p: &Page) {
    let Some(card) = &p.card else { return };
    let kicker: String = if p.status.is_empty() { "HOME".into() } else { p.status.to_uppercase() };
    let spaced: String = kicker.chars().map(|ch| ch.to_string()).collect::<Vec<_>>().join("\u{2009}");
    c.fill(153.3, 346.7, 48.0, 2.7, 0.0, ACCENT);
    c.text(&spaced, 220.0, 318.7, 900.0, 60.0, SEMI, 26.7, ACCENT, Align::Left);
    c.text(&card.name.to_uppercase(), 141.3, 386.7, 1600.0, 165.3, IMPACT, 121.3, CREAM, Align::Left);
    let price = card.facts.iter().find(|f| f.0 == "Price").map(|f| f.1.as_str()).unwrap_or("");
    c.text(price, 148.0, 564.0, 960.0, 85.3, SEMI, 52.0, ACCENT, Align::Left);
    let mut y = 700.0;
    for (label, value) in card.facts.iter().filter(|f| f.0 != "Price" && !f.0.is_empty()) {
        if label == "Parking" {
            car(c, 156.7, y + 16.3, CREAM);
        } else {
            pin(c, 173.3, y + 12.0, CREAM);
        }
        c.text(&format!("{label}   {value}"), 214.7, y, 880.0, 58.7, SEMI, 33.3, CREAM, Align::Left);
        y += 66.0;
    }
    let mut lines = card.lines.clone();
    if let Body::List { notes, .. } = &p.body {
        lines.extend(notes.iter().cloned());
    }
    for line in lines.iter().filter(|l| !l.is_empty()).take(3) {
        c.text_with(line, 148.0, y + 10.0, 1000.0, 120.0, UI, 30.7, MUTED, Align::Left, false);
        y += 90.0;
    }
    // The choices as rc25's buttons, rows of them from the bottom up.
    let Body::List { rows, chosen, .. } = &p.body else { return };
    // 0.4.0's "Go back" is Back's own (to the list): not a button of rc25's.
    let mut placed: Vec<(usize, f32, f32)> = Vec::new();
    let (mut x, mut line) = (153.3f32, 0usize);
    for (i, r) in rows.iter().enumerate() {
        if r.label == super::GO_BACK {
            continue;
        }
        let label = button_label(r);
        let w = (c.measure(&label, SEMI, 36.0) + 90.0).max(240.0);
        if x + w > 1500.0 && x > 153.3 {
            line += 1;
            x = 153.3;
        }
        placed.push((i, x, line as f32));
        x += w + 24.0;
        let _ = w;
    }
    let lines_used = placed.last().map(|p| p.2 as usize + 1).unwrap_or(0);
    // Each choice's place, in the order of the choices; one not drawn is on no line.
    let mut laid = vec![(usize::MAX, 0.0f32); rows.len()];
    for (i, x, l) in placed {
        let label = button_label(&rows[i]);
        let w = (c.measure(&label, SEMI, 36.0) + 90.0).max(240.0);
        laid[i] = (l as usize, x + w / 2.0);
        let y = 1078.7 - (lines_used as f32 - 1.0 - l) * 118.0;
        button(c, &label, x, y, w, 94.7, 36.0, *chosen == Some(i));
    }
    set_buttons(laid);
}

fn button_label(r: &Row) -> String {
    if r.value.is_empty() { r.label.clone() } else { format!("{}  ·  {}", r.label, r.value) }
}

/// rc25's car, its top left near (`x`, `y`).
fn car(c: &mut Canvas, x: f32, y: f32, colour: u32) {
    let pts = [(0.0, 22.0), (0.0, 12.0), (3.3, 8.7), (6.6, 0.3), (26.6, 0.3), (30.0, 8.7), (33.3, 12.0), (33.3, 22.0), (0.0, 22.0)];
    let pts: Vec<(f32, f32)> = pts.iter().map(|(a, b)| (x + a, y + b)).collect();
    c.lines(&pts, 3.1, colour);
    c.lines(&[(x + 3.3, y + 8.7), (x + 30.0, y + 8.7)], 3.1, colour);
    c.lines(&[(x + 5.0, y + 15.3), (x + 10.0, y + 15.3)], 3.1, colour);
    c.lines(&[(x + 23.3, y + 15.3), (x + 28.3, y + 15.3)], 3.1, colour);
    c.lines(&[(x + 5.0, y + 22.0), (x + 5.0, y + 27.0)], 3.1, colour);
    c.lines(&[(x + 28.3, y + 22.0), (x + 28.3, y + 27.0)], 3.1, colour);
}

/// Pages of rows: Settings, a home's own lists, pets. The tabs as rc25's settings sections.
fn list(c: &mut Canvas, p: &Page, rows: &[Row], chosen: Option<usize>, notes: &[String], left: Option<bool>) {
    let sections: Vec<(String, String)> = p.tabs.iter().map(|t| (t.clone(), String::new())).collect();
    settings_like(c, p, &sections, p.tab, rows, chosen, notes, left);
}

/// rc25's settings page: the title, sections down the left, the rows on the right. `left`: on a
/// page of two columns, whether the sections have the focus (else the chosen one is lit, not
/// outlined).
#[allow(clippy::too_many_arguments)]
fn settings_like(c: &mut Canvas, p: &Page, sections: &[(String, String)], section: Option<usize>, rows: &[Row], chosen: Option<usize>, notes: &[String], left: Option<bool>) {
    c.text(&p.title.to_uppercase(), 126.7, 246.7, 640.0, 137.3, IMPACT, 94.7, CREAM, Align::Left);
    let grid_of_cars = matches!(p.body, Body::Vehicles(_));
    let right_heading = section.filter(|_| !grid_of_cars).and_then(|s| sections.get(s)).map(|s| s.0.clone()).or_else(|| p.card.as_ref().map(|k| k.name.clone()).filter(|n| *n != p.title)).unwrap_or_default();
    c.text(&right_heading.to_uppercase(), 796.0, 253.3, 1100.0, 126.7, IMPACT, 62.7, CREAM, Align::Left);
    c.text(&p.status, 1693.3, 281.3, 738.7, 73.3, SEMI, 33.3, GREEN, Align::Right);
    // Sections, seven at most in view.
    let first = in_view(&format!("{}/sections", p.title), section, sections.len(), 7);
    for (slot, (i, (name, count))) in sections.iter().enumerate().skip(first).take(7).enumerate() {
        let y = 416.0 + 112.0 * slot as f32;
        let on = section == Some(i);
        if on && left == Some(false) {
            c.fill(128.0, y, 584.0, 96.0, 13.3, SECTION_ON);
            c.fill(129.3, y + 14.7, 8.0, 66.6, 4.0, ACCENT);
            c.text(name, 169.3, y, 434.7, 96.0, SEMI, 36.0, CREAM, Align::Left);
            c.text(count, 440.0, y, 240.0, 96.0, SEMI, 30.7, MUTED, Align::Right);
        } else if on {
            c.fill(128.0, y, 584.0, 96.0, 13.3, SECTION_ON);
            c.stroke(130.0, y + 2.0, 580.0, 92.0, 12.0, 4.0, CREAM);
            c.fill(129.3, y + 14.7, 8.0, 66.6, 4.0, ACCENT);
            c.text(name, 169.3, y, 434.7, 96.0, SEMI, 36.0, ACCENT, Align::Left);
            arrow(c, 660.9, y + 48.0, ACCENT);
        } else {
            c.fill(128.0, y, 584.0, 96.0, 13.3, CARD);
            c.text(name, 169.3, y, 434.7, 96.0, SEMI, 36.0, CREAM, Align::Left);
            c.text(count, 440.0, y, 240.0, 96.0, SEMI, 30.7, MUTED, Align::Right);
        }
    }
    // Without sections, the card of the page's home in their place.
    let x0 = 790.7;
    if sections.is_empty() && notes.is_empty() {
        if let Some(card) = p.card.as_ref().filter(|k| !k.name.is_empty()) {
            c.fill(128.0, 416.0, 584.0, 560.0, 16.0, CARD);
            c.text(&card.name, 160.0, 430.0, 520.0, 80.0, SEMI, 40.0, CREAM, Align::Left);
            let mut y = 520.0;
            for (label, value) in card.facts.iter().take(5) {
                c.text(label, 160.0, y, 260.0, 60.0, UI, 30.7, MUTED, Align::Left);
                c.text(value, 400.0, y, 290.0, 60.0, SEMI, 30.7, CREAM, Align::Right);
                y += 70.0;
            }
        }
    } else if sections.is_empty() {
        let mut y = 416.0;
        for n in notes.iter().take(4) {
            c.text_with(n, 128.0, y, 584.0, 140.0, UI, 30.7, MUTED, Align::Left, false);
            y += 150.0;
        }
    }
    // Rows, five in view, keeping the chosen one in sight.
    let shown = 5;
    let key = format!("{}/{}", p.title, section.and_then(|s| sections.get(s)).map_or("", |s| s.0.as_str()));
    let first = in_view(&key, chosen, rows.len(), shown);
    for (slot, i) in (first..rows.len().min(first + shown)).enumerate() {
        let r = &rows[i];
        let y = 416.0 + 162.67 * slot as f32;
        let on = chosen == Some(i);
        c.fill(x0, y, 1641.3, 146.7, 16.0, if on { CARD_ON } else { CARD });
        if on {
            c.stroke(x0 - 2.0, y - 2.0, 1645.3, 150.7, 17.0, 4.0, ACCENT);
        }
        let help = if on && !p.help.is_empty() { p.help.as_str() } else { r.line.as_str() };
        if help.is_empty() {
            c.text(&r.label, 833.3, y, 946.7, 146.7, SEMI, 37.3, CREAM, Align::Left);
        } else {
            c.text(&r.label, 833.3, y + 13.3, 946.7, 60.0, SEMI, 37.3, CREAM, Align::Left);
            c.text(help, 833.3, y + 72.0, if r.value.is_empty() { 1560.0 } else { 946.7 }, 54.7, UI, 28.0, MUTED, Align::Left);
        }
        value(c, &r.value, y);
    }
}

/// Cards a line on Vehicles.
pub const GRID_ACROSS: usize = 6;

/// Pictures of the cars, where the player put them (`cars_at`): `<name>.png` or `.jpg`; else the
/// photo 0.4.0 read of it (`photos`).
static CARS_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Pictures of the cars are looked for in `dir`, each by the car's name.
pub fn cars_at(dir: std::path::PathBuf) {
    let _ = CARS_DIR.set(dir);
}

/// The picture of the car `name`, where there is one (its name made fit for a file).
fn car_picture(name: &str) -> Option<String> {
    let dir = CARS_DIR.get()?;
    let file: String = name.chars().map(|ch| if r#"<>:"/\|?*"#.contains(ch) { '_' } else { ch }).collect();
    let file = file.trim().trim_end_matches('.');
    ["png", "jpg", "jpeg"].iter().map(|x| dir.join(format!("{file}.{x}"))).find(|f| f.is_file()).map(|f| f.to_string_lossy().into_owned())
}

/// The mark on a car's card where it is not in its space: its help's first part ("Impounded").
fn away(line: &str) -> Option<&str> {
    let first = line.split('·').next()?.trim();
    (!first.is_empty() && !first.starts_with("Waits in its space") && line != super::FREE_HELP).then_some(first)
}

/// Where Vehicles' list is: its left and right, its top and bottom (the chosen one's details are
/// under it), and its cards' size.
const LIST: (f32, f32, f32, f32) = (790.7, 2380.0, 372.0, 1090.0);
const CARD_GAP: f32 = 18.0;
const HEAD: f32 = 76.0;

/// Vehicles' list under the kind `kind`: every home's block, its name and count over its cards,
/// scrolled to keep the chosen card (`at`, block and card) in view, with a bar where it does not
/// all fit; under it the chosen one's name and help.
/// `carried`: the car being moved, and whether it can be put down in the space chosen.
fn stacked(c: &mut Canvas, blocks: &[super::Block], kind: usize, at: Option<(usize, usize)>, carried: Option<(&str, bool)>, pictures: &mut Pictures) {
    let (x0, right, top, bottom) = LIST;
    if blocks.is_empty() {
        let none = if kind == 2 { "None of your homes has a mooring." } else { "No cars here yet." };
        c.text(none, x0, top, right - x0, 120.0, SEMI, 40.0, MUTED, Align::Left);
        return;
    }
    let w = (right - x0 - CARD_GAP * (GRID_ACROSS as f32 - 1.0)) / GRID_ACROSS as f32;
    let h = (w / 2.0 + 50.0).round();
    // The list as lines: each block's heading, then its lines of cards.
    let mut lines: Vec<(usize, Option<usize>, f32)> = Vec::new();
    for (b, block) in blocks.iter().enumerate() {
        lines.push((b, None, HEAD));
        for l in 0..block.slots.len().div_ceil(GRID_ACROSS) {
            lines.push((b, Some(l), h + CARD_GAP));
        }
    }
    let heights: Vec<f32> = lines.iter().map(|l| l.2).collect();
    // The chosen card's line, and its block's heading where it is the block's first.
    let want = at.and_then(|(b, i)| {
        let line = lines.iter().position(|l| l.0 == b && l.1 == Some(i / GRID_ACROSS))?;
        Some((if i < GRID_ACROSS { line - 1 } else { line }, line))
    });
    let first = lines_in_view(&format!("vehicles/{kind}"), &heights, want, bottom - top);
    let mut y = top;
    let mut last = first;
    // Where the chosen card was drawn (the car carried is drawn over it, last).
    let mut over = None;
    for (n, &(b, line, height)) in lines.iter().enumerate().skip(first) {
        // A line fits where its cards do (the gap under them may not); a heading with its first.
        let needs = if line.is_none() { height + lines.get(n + 1).map_or(0.0, |l| l.2) } else { height };
        if y + needs - CARD_GAP > bottom + 0.5 {
            break;
        }
        last = n;
        let block = &blocks[b];
        match line {
            None => {
                let name = block.name.to_uppercase();
                c.text(&name, x0, y + 4.0, right - x0 - 300.0, 60.0, IMPACT, 44.0, CREAM, Align::Left);
                c.text(&block.count, right - 300.0, y + 4.0, 300.0, 60.0, IMPACT, 40.0, CREAM, Align::Right);
                c.fill(x0, y + HEAD - 10.0, right - x0, 2.0, 0.0, HAIR);
            }
            Some(l) => {
                // A home's spaces numbered, its moorings after them (the cars elsewhere are not).
                let spaces = block.count.contains('/');
                let mut berth = 0;
                for (i, s) in block.slots.iter().enumerate() {
                    let mooring = s.line == super::MOORING_HELP;
                    berth += usize::from(mooring);
                    if i / GRID_ACROSS != l {
                        continue;
                    }
                    let number = if mooring { Some(berth) } else { spaces.then_some(i + 1 - berth) };
                    let x = x0 + (w + CARD_GAP) * (i % GRID_ACROSS) as f32;
                    small_card(c, s, number, at == Some((b, i)), x, y, w, h, pictures);
                    if carried.is_some_and(|(name, _)| name == s.label && matches!(s.to, Some(super::Goal::Car(_)))) {
                        // Where the car carried was: dimmed while it is away.
                        c.fill(x, y, w, h, 6.0, 0xB021_1629);
                    }
                    if at == Some((b, i)) {
                        over = Some((x, y));
                    }
                }
            }
        }
        y += height;
    }
    // Where not all fits: the bar, its thumb as much of it as is in view.
    let all: f32 = heights.iter().sum();
    if all > bottom - top + 0.5 {
        let bar = right + 22.0;
        c.fill(bar, top, 8.0, bottom - top, 4.0, 0x3323_182C);
        let shown: f32 = heights[first..=last].iter().sum();
        let before: f32 = heights[..first].iter().sum();
        let span = bottom - top;
        c.fill(bar, top + span * before / all, 8.0, (span * shown / all).max(40.0), 4.0, MUTED);
    }
    // The car carried, over the space chosen, as 0.4.0 carries it: lifted a little down and right.
    if let (Some((name, _)), Some((x, y))) = (carried, over) {
        let tile = super::Slot { label: name.to_string(), line: String::new(), to: Some(super::Goal::Car(name.to_string())), known: true };
        let (x, y) = (x + w * 0.09, y + h * 0.45);
        c.fill(x + 10.0, y + 12.0, w, h, 8.0, 0x6608_0510);
        small_card(c, &tile, None, false, x, y, w, h, pictures);
        c.stroke(x - 2.0, y - 2.0, w + 4.0, h + 4.0, 8.0, 4.0, CREAM);
    }
    if let Some((name, put)) = carried {
        let y = bottom + 20.0;
        c.fill(x0, y, right - x0, 2.0, 0.0, HAIR);
        c.text(&format!("MOVING {}", name.to_uppercase()), x0, y + 12.0, right - x0, 70.0, IMPACT, 50.0, CREAM, Align::Left);
        let to = if put { "A: put it down here" } else { "It can't go here" };
        c.text(&format!("{to}  ·  B: leave it where it was"), x0, y + 82.0, right - x0, 50.0, UI, 29.3, MUTED, Align::Left);
        return;
    }
    // The chosen one, under the list.
    if let Some(s) = at.and_then(|(b, i)| blocks.get(b)?.slots.get(i)) {
        let y = bottom + 20.0;
        c.fill(x0, y, right - x0, 2.0, 0.0, HAIR);
        c.text(&s.label.to_uppercase(), x0, y + 12.0, right - x0, 70.0, IMPACT, 50.0, CREAM, Align::Left);
        c.text(&s.line, x0, y + 82.0, right - x0, 50.0, UI, 29.3, MUTED, Align::Left);
    }
}

/// The first of `heights`' lines in view, `view` high, for the list `key`: where it was last
/// drawn, moved only as far as keeps the lines `want` (first and last) in view.
fn lines_in_view(key: &str, heights: &[f32], want: Option<(usize, usize)>, view: f32) -> usize {
    static LAST: std::sync::Mutex<Option<std::collections::HashMap<String, usize>>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let last = last.get_or_insert_with(Default::default);
    let mut first = last.get(key).copied().unwrap_or(0).min(heights.len().saturating_sub(1));
    if let Some((from, to)) = want {
        first = first.min(from);
        while first < from && heights[first..=to].iter().sum::<f32>() > view {
            first += 1;
        }
    }
    last.insert(key.to_string(), first);
    first
}

/// One card of Vehicles' list (`number` its space's or mooring's): its car's photo over its name,
/// marked where it is away; or a free space, a dashed box with a plus; or a mooring.
#[allow(clippy::too_many_arguments)]
fn small_card(c: &mut Canvas, s: &super::Slot, number: Option<usize>, on: bool, x: f32, y: f32, w: f32, h: f32, pictures: &mut Pictures) {
    let car = matches!(s.to, Some(super::Goal::Car(_)));
    let number = number.map(|n| format!("{n:02}")).unwrap_or_default();
    let ph = h - 50.0;
    if car {
        c.fill(x, y, w, h, 6.0, if on { CARD_ON } else { CARD });
        c.fill(x, y, w, ph, 6.0, 0xFF1A_1121);
        // Its own photo, from 0.4.0, else the model's picture from the cars folder.
        let photo = pictures.photo(&s.label).filter(|i| !i.is_null()).or_else(|| car_picture(&s.label).map(|path| pictures.get(&path))).filter(|i| !i.is_null());
        match photo {
            Some(image) => c.image(image, x, y, w, ph, 6.0),
            None => side_car(c, x + w / 2.0, y + ph / 2.0 + 4.0, 0.8 * (w / 300.0).min(ph / 130.0), if on { CREAM } else { MUTED }),
        }
        c.text(&s.label, x + 14.0, y + ph, w - 28.0, 50.0, UI, 27.0, CREAM, Align::Left);
        if let Some(mark) = away(&s.line) {
            let tw = c.measure(mark, UI, 21.3) + 20.0;
            c.fill(x + w - tw, y, tw, 32.0, 0.0, 0xCC1A_1121);
            c.text(mark, x + w - tw, y, tw, 32.0, UI, 21.3, CREAM, Align::Centre);
        }
    } else {
        // A free space or a mooring (or a space not yet seen): a dashed box, its number.
        c.fill(x, y, w, h, 6.0, if on { 0x6636_2337 } else { 0x3323_182C });
        dashed(c, x + 1.5, y + 1.5, w - 3.0, h - 3.0, 5.0, 2.7, if on { CREAM } else { MUTED });
        let (mx, my) = (x + w / 2.0, y + h / 2.0 - 8.0);
        let colour = if s.known { if on { CREAM } else { MUTED } } else { HAIR };
        if s.line == super::MOORING_HELP {
            // Waves for a mooring.
            for k in [-1.0f32, 1.0] {
                let wy = my + 9.0 * k;
                c.lines(&[(mx - 30.0, wy), (mx - 15.0, wy - 7.0), (mx, wy), (mx + 15.0, wy - 7.0), (mx + 30.0, wy)], 3.6, colour);
            }
        } else {
            c.lines(&[(mx - 18.0, my), (mx + 18.0, my)], 3.3, colour);
            c.lines(&[(mx, my - 18.0), (mx, my + 18.0)], 3.3, colour);
        }
        c.text(&number, x + 14.0, y + h - 46.0, 100.0, 40.0, UI, 24.0, MUTED, Align::Left);
    }
    if on {
        c.stroke(x - 3.0, y - 3.0, w + 6.0, h + 6.0, 8.0, 5.3, ACCENT);
    }
}

/// A car seen from the side, `k` times 300 wide, centred on (`cx`, `cy`).
fn side_car(c: &mut Canvas, cx: f32, cy: f32, k: f32, colour: u32) {
    let at = |pts: &[(f32, f32)]| -> Vec<(f32, f32)> { pts.iter().map(|(a, b)| (cx + a * k, cy + b * k)).collect() };
    let body = at(&[(-150.0, 30.0), (-150.0, 2.0), (-138.0, -10.0), (-80.0, -18.0), (-48.0, -52.0), (52.0, -52.0), (92.0, -16.0), (140.0, -8.0), (150.0, 6.0), (150.0, 30.0), (118.0, 30.0)]);
    c.lines(&body, 5.0 * k, colour);
    c.lines(&at(&[(-150.0, 30.0), (-118.0, 30.0)]), 5.0 * k, colour);
    c.lines(&at(&[(-62.0, 30.0), (62.0, 30.0)]), 5.0 * k, colour);
    c.lines(&at(&[(-70.0, -18.0), (-40.0, -44.0), (0.0, -44.0), (0.0, -18.0), (-70.0, -18.0)]), 4.0 * k, colour);
    c.lines(&at(&[(10.0, -18.0), (10.0, -44.0), (48.0, -44.0), (76.0, -18.0), (10.0, -18.0)]), 4.0 * k, colour);
    for wx in [-90.0f32, 90.0] {
        let r = 27.0 * k;
        c.stroke(cx + wx * k - r, cy + 30.0 * k - r, 2.0 * r, 2.0 * r, r, 5.0 * k, colour);
        let r = 9.0 * k;
        c.stroke(cx + wx * k - r, cy + 30.0 * k - r, 2.0 * r, 2.0 * r, r, 4.0 * k, colour);
    }
}

/// A rounded box's outline, dashed.
#[allow(clippy::too_many_arguments)]
fn dashed(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, argb: u32) {
    let path = Canvas::rounded(x, y, w, h, r);
    let mut pen = std::ptr::null_mut();
    // SAFETY: GDI+ objects made and freed here.
    unsafe {
        GdipCreatePen1(argb, width, UnitWorld, &mut pen);
        GdipSetPenDashStyle(pen, DashStyleDash);
        GdipDrawPath(c.g, pen, path);
        GdipDeletePen(pen);
        GdipDeletePath(path);
    }
}

/// The first of `shown` rows in view for the list `key` of `len` with `chosen` chosen: where it was last
/// drawn, moved only as far as keeps the chosen row in view, so moving up or down scrolls a row at
/// a time at the list's edges rather than jumping.
fn in_view(key: &str, chosen: Option<usize>, len: usize, shown: usize) -> usize {
    static LAST: std::sync::Mutex<Option<std::collections::HashMap<String, usize>>> = std::sync::Mutex::new(None);
    let Some(at) = chosen.filter(|c| *c < len) else { return 0 };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let last = last.get_or_insert_with(Default::default);
    let was = last.get(key).copied().unwrap_or(0);
    let first = was.clamp((at + 1).saturating_sub(shown), at).min(len.saturating_sub(shown));
    last.insert(key.to_string(), first);
    first
}

/// A row's value as rc25 shows it: On/Off as its pill, a number between its arrows, a key in its box.
fn value(c: &mut Canvas, v: &str, y: f32) {
    if v.is_empty() {
        return;
    }
    match v {
        "On" => {
            c.fill(2074.7, y + 33.4, 312.0, 80.0, 40.0, GREEN);
            c.text("On", 2074.7, y + 33.4, 312.0, 80.0, SEMI, 32.0, INK, Align::Centre);
        }
        "Off" => {
            c.fill(2074.7, y + 33.4, 312.0, 80.0, 40.0, BUTTON);
            c.stroke(2075.7, y + 34.4, 310.0, 78.0, 39.0, 2.0, HAIR);
            c.text("Off", 2074.7, y + 33.4, 312.0, 80.0, SEMI, 32.0, CREAM, Align::Centre);
        }
        v if v.chars().count() <= 2 && v.chars().all(|ch| ch.is_alphanumeric()) => {
            c.stroke(2276.0, y + 40.0, 110.0, 66.7, 9.3, 2.7, MUTED);
            c.text(v, 2276.0, y + 40.0, 110.0, 66.7, SEMI, 34.7, CREAM, Align::Centre);
        }
        v if v.starts_with('x') || v.ends_with('%') || v.ends_with(" m") || v.parse::<f32>().is_ok() => {
            button(c, "<", 1789.3, y + 32.0, 85.3, 82.7, 29.3, false);
            c.text(v, 1878.7, y + 14.7, 426.7, 117.3, SEMI, 34.7, GREEN, Align::Centre);
            button(c, ">", 2309.3, y + 32.0, 85.3, 82.7, 29.3, false);
        }
        v => c.text(v, 1800.0, y, 586.7, 146.7, SEMI, 34.7, GREEN, Align::Right),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_long_list_scrolls_a_row_at_a_time_at_its_edges() {
        let view = |c| super::in_view("test/list", Some(c), 9, 5);
        // Down to the fifth: no scroll; the sixth: one row.
        assert_eq!((0..5).map(view).collect::<Vec<_>>(), [0; 5]);
        assert_eq!(view(5), 1);
        assert_eq!(view(8), 4);
        // Back up: the view stays until the chosen row reaches its top.
        assert_eq!(view(7), 4);
        assert_eq!(view(4), 4);
        assert_eq!(view(3), 3);
        // Another list keeps its own.
        assert_eq!(super::in_view("test/other", Some(2), 9, 5), 0);
        assert_eq!(view(3), 3);
    }

    use super::*;

    #[test]
    fn a_car_away_from_its_space_is_marked() {
        assert_eq!(away("Waits in its space  ·  Southside House  ·  02"), None);
        assert_eq!(away("Impounded  ·  Impound lot"), Some("Impounded"));
        assert_eq!(away(super::super::FREE_HELP), None);
        assert_eq!(away(""), None);
    }

    #[test]
    fn hints_are_the_pad_s_and_section_only_where_offered() {
        let act = |k: &str, l: &str| super::super::Action { key: k.into(), label: l.into() };
        let rows = Body::List { notes: vec![], rows: vec![Row::default()], chosen: Some(0) };
        let page = |actions| Page { title: "Settings".into(), tabs: vec!["Defaults".into(), "Pets".into()], actions, body: rows.clone(), ..Page::default() };
        // 0.4.0 writing for the keyboard: arrows, Tab and Enter become the pad's.
        let keys = page(vec![act("↑ ↓ ← →", "Browse"), act("Tab", "Switch tabs"), act("Enter", "Select"), act("Esc", "Back")]);
        assert_eq!(hints(&keys, None), ["D-pad   Browse", "LT / RT   Section", "A   Select"]);
        // Written for the pad: the same.
        let pad = page(vec![act("D-pad", "Navigate and adjust"), act("A", "Select"), act("LB / RB", "Section")]);
        assert_eq!(hints(&pad, None), ["D-pad   Navigate and adjust", "A   Select", "LT / RT   Section"]);
        // Sections without 0.4.0 offering the switch (Settings): the triggers' hint all the same.
        let none = page(vec![act("A", "Select"), act("← →", "Adjust")]);
        assert_eq!(hints(&none, None), ["A   Select", "D-pad   Adjust", "LT / RT   Section"]);
        // No sections: none.
        let flat = Page { tabs: vec![], ..none };
        assert_eq!(hints(&flat, None), ["A   Select", "D-pad   Adjust"]);
        // A keyboard letter with nothing on the pad is left out.
        assert_eq!(hints(&page(vec![act("H", "Homestead key")]), None), ["LT / RT   Section"]);
        // Two columns: the sections' focus shows A; the rows' the actions, the sections being the D-pad's.
        assert_eq!(hints(&pad, Some(true)), ["A   Select"]);
        assert_eq!(hints(&pad, Some(false)), ["D-pad   Navigate and adjust", "A   Select"]);
    }

    #[test]
    fn parking_chosen_keeps_the_home_page() {
        let row = |l: &str| Row { label: l.into(), ..Row::default() };
        let rows = vec![row("Quick warp"), row("Set as waypoint"), row("Parking"), row("Pets")];
        let card = |name: &str, picture: &str| Some(super::super::Card { name: name.into(), picture: picture.into(), ..Default::default() });
        let page = |k, chosen| Page { title: "Test Cottage".into(), card: k, body: Body::List { notes: vec![], rows: rows.clone(), chosen: Some(chosen) }, ..Page::default() };
        let home = page(card("Test Cottage", "cottage.jpg"), 1);
        assert!(home_card(&home).is_none());
        let parking = page(card("Parking", ""), 2);
        assert_eq!(home_card(&parking).map(|k| k.name), Some("Test Cottage".into()));
        // Another page of the same name, with other choices, is not the home's.
        let other = Page { body: Body::List { notes: vec![], rows: vec![row("Space 1")], chosen: Some(0) }, ..parking };
        assert!(home_card(&other).is_none());
    }

    /// The pages of a recorded run drawn to PNGs beside it: `HS040_SNAPS=<run folder>`, written to
    /// `classic-NNNN.png` (every `HS040_EVERY`th state, default 10).
    #[test]
    #[ignore]
    fn recorded_pages_drawn() {
        let dir = std::path::PathBuf::from(std::env::var("HS040_SNAPS").expect("HS040_SNAPS"));
        let every: usize = std::env::var("HS040_EVERY").ok().and_then(|s| s.parse().ok()).unwrap_or(10);
        let mut token = 0usize;
        let input = GdiplusStartupInput { GdiplusVersion: 1, DebugEventCallback: 0, SuppressBackgroundThread: 0, SuppressExternalCodecs: 0 };
        // SAFETY: GDI+ started for this test.
        unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bin")).collect();
        names.sort();
        if let std::result::Result::Ok(logo) = std::env::var("HS040_LOGO") {
            logo_at(logo.into());
        }
        if let std::result::Result::Ok(listings) = std::env::var("HS040_LISTINGS") {
            super::super::homes_from(std::path::Path::new(&listings));
        }
        // A stand-in photo (a gradient) for 0.4.0's photo key HS040_PHOTO_KEY (hex), as its hook keeps one.
        if let Some(key) = std::env::var("HS040_PHOTO_KEY").ok().and_then(|k| u64::from_str_radix(k.trim_start_matches("0x"), 16).ok()) {
            let (pw, ph) = (super::super::photos::WIDTH, super::super::photos::HEIGHT);
            super::super::photos::put(key, (0..pw * ph).map(|i| (((i % pw) * 255 / pw) as u32) << 16 | (((i / pw) * 255 / ph) as u32) << 8 | 0x40).collect());
        }
        let mut pictures = Pictures::default();
        let (w, h) = (2560usize, 1440usize);
        let mut pixels = vec![0u32; w * h];
        for (n, bin) in names.iter().enumerate() {
            if n % every != 0 {
                continue;
            }
            let head = std::fs::read_to_string(bin.with_extension("txt")).unwrap_or_default();
            let Some(at) = head.split("@ 0x").nth(1).and_then(|s| usize::from_str_radix(s.split(',').next()?, 16).ok()) else { continue };
            let r = super::super::regions(&std::fs::read(bin).unwrap()).unwrap();
            let read = super::super::reader(&r);
            let p = super::super::page(&read, at);
            if p.title.is_empty() {
                continue;
            }
            super::super::note(&p);
            // As the pad has it when the page comes up: its left column focused, on 0.4.0's home.
            let kind = std::env::var("HS040_KIND").ok().and_then(|k| k.parse().ok()).unwrap_or(0);
            let at = super::super::chosen_block(&p, kind);
            let cols = super::super::pad::two_columns(&p).then(|| Cols {
                page: p.title.clone(),
                left: std::env::var_os("HS040_RIGHT").is_none(),
                group: at.map_or(0, |s| s.0),
                row: at.map_or(0, |s| s.1),
                kind,
                carried: super::super::moving(&p).map(str::to_string),
            });
            let first = std::time::Instant::now();
            assert!(draw(&p, &mut pixels, w, h, &mut pictures, false, None, cols.as_ref()));
            let first = first.elapsed();
            let again = std::time::Instant::now();
            assert!(draw(&p, &mut pixels, w, h, &mut pictures, false, None, cols.as_ref()));
            eprintln!("{}: {} drawn in {:?}, again in {:?}; actions {:?}; chosen {:?}", bin.display(), p.title, first, again.elapsed(), p.actions.iter().map(|a| a.label.clone()).collect::<Vec<_>>(), p.chosen);
            let out = dir.join(format!("classic-{}.png", bin.file_stem().unwrap().to_string_lossy().trim_start_matches("state-")));
            save(&mut pixels, w, h, &out);
        }
    }

    fn save(pixels: &mut [u32], w: usize, h: usize, path: &std::path::Path) {
        let clsid = windows_sys::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
        let name = wide_z(&path.to_string_lossy());
        let mut bitmap = std::ptr::null_mut();
        // SAFETY: a bitmap over our pixels, saved and freed here.
        unsafe {
            GdipCreateBitmapFromScan0(w as i32, h as i32, (w * 4) as i32, PARGB, pixels.as_mut_ptr().cast(), &mut bitmap);
            GdipSaveImageToFile(bitmap as *mut GpImage, name.as_ptr(), &clsid, std::ptr::null());
            GdipDisposeImage(bitmap as *mut GpImage);
        }
    }
}
