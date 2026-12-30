//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`larp_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, each shown and hidden on
//! its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`). AMD's swap chain composites the same prepared
//! panels over both the real and the interpolated frame. With none shown,
//! the present reads one flag and nothing else is done.

mod font;
pub mod moddraw;
pub mod perf;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn.
    Bars(Vec<(u8, Tone)>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter { parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8 },
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]) and the middle of its top ([`show_at_top`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
    /// [nvfix] What mods draw over the game ([`moddraw`]): blended where it is drawn, first.
    Mods = 3,
}

const PLACES: [Place; 4] = [Place::Mods, Place::Middle, Place::Corner, Place::Top];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Content)>>,
}

/// [nvfix] A picture its owner paints for an output of `width` x `height`: its size and its
/// pixels (RGBA in display values, rows top to bottom; the alpha is how much of the picture
/// covers the frame), or none if it cannot be painted. From LarpCity's overlay (GPL-3.0-or-later).
pub type Painter = std::sync::Arc<dyn Fn(u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)> + Send + Sync>;

/// [nvfix] What a place shows: a panel of text, or a picture painted by its owner.
#[derive(Clone)]
enum Content {
    Panel(Panel),
    Painted(Painter),
    /// [nvfix] A picture painted and placed by its owner ([`moddraw`]).
    Placed(PlacedPainter),
}

/// [nvfix] A picture for an output of `width` x `height` as [`Painter`] gives it, and where its
/// top left goes.
pub(crate) type PlacedPainter = std::sync::Arc<dyn Fn(u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>, u32, u32)> + Send + Sync>;

static SLOTS: [Slot; 4] = [const { Slot { shown: AtomicBool::new(false), panel: Mutex::new(None) } }; 4];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: impl Into<Content>) {
    let slot = &SLOTS[place as usize];
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    *slot.panel.lock().unwrap_or_else(|e| e.into_inner()) = Some((number, panel.into()));
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    slot.shown.store(true, Ordering::Release);
    SHOWN.store(true, Ordering::Release);
}

fn take_away(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(false, Ordering::Release);
    SHOWN.store(SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)), Ordering::Release);
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    put(Place::Middle, panel);
}

impl From<Panel> for Content {
    fn from(panel: Panel) -> Content {
        Content::Panel(panel)
    }
}

/// [nvfix] Shows the picture `painter` paints in the middle from the next present on, in
/// place of what is shown there: painted for the output's size when it changes, and blended
/// over the frame by its alpha where the present can (else laid over the panel's dark
/// background and copied, as a panel is).
pub fn show_painted(painter: Painter) {
    put(Place::Middle, Content::Painted(painter));
}

/// [nvfix] Shows what mods draw ([`moddraw`]) from the next present on, where the present blends.
fn show_placed(painter: PlacedPainter) {
    put(Place::Mods, Content::Placed(painter));
}

/// [nvfix] Hides what mods drew.
fn hide_placed() {
    take_away(Place::Mods);
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    take_away(Place::Middle);
}

/// Shows `panel` in the top left corner from the next present on, in place
/// of the one shown there.
pub(crate) fn show_in_corner(panel: Panel) {
    put(Place::Corner, panel);
}

/// Shows no panel in the corner from the next present on.
pub(crate) fn hide_corner() {
    take_away(Place::Corner);
}

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub(crate) fn show_at_top(panel: Panel) {
    put(Place::Top, panel);
}

/// Shows no panel at the top from the next present on.
pub(crate) fn hide_top() {
    take_away(Place::Top);
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// A cell of the grid before scaling: the smoothed glyph (10 x 18) and a
/// pixel of space on either side and below it.
const CELL_W: u32 = 12;
const GLYPH_H: u32 = 18;
/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
    /// [nvfix] Darner's look: text by Windows' anti-aliased fonts with a drop shadow, an
    /// accent bar on the title, a marker on the row picked.
    smooth: bool,
}

impl Look {
    /// The settings menu's.
    fn menu(scale: f32) -> Look {
        Look { scale, margin: MARGIN, row: ROW_H, border: true, smooth: true }
    }

    /// The corner panel's: closer set, with no line around it.
    fn corner(scale: f32) -> Look {
        Look { scale, margin: 12, row: 22, border: false, smooth: false }
    }

    fn theme(&self) -> &'static Theme {
        if self.smooth { &DARNER } else { &EMBER }
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

/// The colours of a panel.
#[derive(Debug, PartialEq)]
struct Theme {
    background: [u8; 3],
    border: [u8; 3],
    title_band: [u8; 3],
    selected_band: [u8; 3],
    rule: [u8; 3],
    mark: [u8; 3],
    /// The two accents: the bar on top runs from one to the other; the row picked has the first.
    accents: [[u8; 3]; 2],
    heading: [u8; 3],
    text: [u8; 3],
    dim: [u8; 3],
    value: [u8; 3],
    fixed: [u8; 3],
    now: [u8; 3],
    later: [u8; 3],
}

/// [nvfix] The settings menu's: Darner's theme (`darner-gpu/src/host/font.rs`, `theme`; GPL-3.0, as this is).
static DARNER: Theme = Theme {
    background: BACKGROUND,
    border: [58, 43, 82],
    title_band: [24, 18, 40],
    selected_band: [35, 26, 56],
    rule: [42, 32, 61],
    mark: [232, 226, 244],
    accents: [[255, 79, 163], [92, 235, 255]],
    heading: [232, 226, 244],
    text: [198, 190, 218],
    dim: [146, 136, 172],
    value: [92, 235, 255],
    fixed: [255, 110, 140],
    now: [92, 255, 184],
    later: [255, 184, 92],
};

/// [nvfix] The performance panel's and the top panels' (pipelines being made, screenshots): VODKA's
/// Ember, dark charcoal and orange (skuza-oss/vodka 0.5.5, `overlay.rs`; GPL-3.0-or-later). What is
/// over its limit is red here, to stand out from the orange figures.
static EMBER: Theme = Theme {
    background: [0x0c, 0x0b, 0x0a],
    border: [0x43, 0x3b, 0x35],
    title_band: [0x14, 0x12, 0x10],
    selected_band: [0x48, 0x2b, 0x17],
    rule: [0x2a, 0x25, 0x22],
    mark: [0xf5, 0xf2, 0xee],
    accents: [[0xf9, 0x73, 0x16]; 2],
    heading: [0xf5, 0xf2, 0xee],
    text: [0xdb, 0xd5, 0xce],
    dim: [0xa8, 0x9f, 0x96],
    value: [0xf9, 0x73, 0x16],
    fixed: [0xf8, 0x71, 0x71],
    now: [0x4a, 0xde, 0x80],
    later: [0xfb, 0xbf, 0x24],
};

/// The settings menu's ground, also under its painted picture.
const BACKGROUND: [u8; 3] = [17, 13, 28];
/// The shadow under every text of a smooth look.
const SHADOW: [u8; 3] = [5, 3, 10];
/// The accent bar's height before scaling.
const ACCENT_H: u32 = 3;

impl Theme {
    fn tone(&self, tone: Tone) -> [u8; 3] {
        match tone {
            Tone::Heading => self.heading,
            Tone::Text => self.text,
            Tone::Dim => self.dim,
            Tone::Value => self.value,
            Tone::Fixed => self.fixed,
            Tone::Now => self.now,
            Tone::Later => self.later,
            Tone::Rgb(colour) => colour,
        }
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Plain | Band::Selected => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) { 1 } else { look.margin }
}

/// The panel's size in pixels before scaling.
fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look) + look.margin + panel.rows.iter().map(|r| row_height(&r.band, look)).sum::<u32>();
    (width, height)
}

/// [nvfix] The scale the menu's panel is drawn at, as Darner scales its menu: 117% for each
/// 1080 rows of the output (95% to 275%), in steps of an eighth, made smaller until the panel
/// fits; 0 if it does not fit at a half.
fn scale(panel: &Panel, width: u32, height: u32) -> f32 {
    let (w, h) = size(panel, &Look::menu(1.0));
    let mut s = ((height as f32 * 1.17 / 1080.0).clamp(0.95, 2.75) * 8.0).round() / 8.0;
    while s >= 0.5 && (w as f32 * s > width as f32 || h as f32 * s > height as f32) {
        s -= 0.125;
    }
    if s >= 0.5 { s } else { 0.0 }
}

/// A panel drawn: `width` x `height` pixels, RGB, rows top to bottom.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 3]>,
    /// [nvfix] A painted picture's own pixels with their alpha, to blend over the frame.
    pub(crate) rgba: Option<Vec<[u8; 4]>>,
    /// [nvfix] Where a placed picture's top left goes ([`moddraw`]).
    pub(crate) at: Option<[u32; 2]>,
}

/// Draws `panel` as `look` has it. An edge is its place before scaling
/// times the look's scale, rounded to a pixel. A glyph's pixels are laid
/// over the picture by how much of each of the picture's they cover, so
/// text keeps its shape at a scale that is not whole; at a whole scale
/// every pixel is covered wholly or not at all.
fn raster(panel: &Panel, look: Look) -> Picture {
    let theme = look.theme();
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = vec![theme.background; (width * height) as usize];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
            }
        }
    };
    if look.border {
        fill(0, 0, width, one, theme.border);
        fill(0, height - one, width, height, theme.border);
        fill(0, 0, one, height, theme.border);
        fill(width - one, 0, width, height, theme.border);
    }
    if !look.smooth {
        // A thin line of the accent along the top, as VODKA's.
        fill(0, 0, width, px(2).max(1), theme.accents[0]);
    }
    let mut y = top(panel, &look);
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3], bool, u32)> = Vec::new();
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => {
                fill(one, y0, width - one, y1, theme.title_band);
                if look.smooth {
                    // Darner's accent: a bar along the title's top, pink to cyan.
                    let bar = px(ACCENT_H).max(1);
                    let span = (width - 2 * one).max(1);
                    for x in one..width - one {
                        let t = (x - one) as f32 / span as f32;
                        let c: [u8; 3] =
                            std::array::from_fn(|n| (f32::from(theme.accents[0][n]) + (f32::from(theme.accents[1][n]) - f32::from(theme.accents[0][n])) * t).round() as u8);
                        fill(x, y0, x + 1, y0 + bar, c);
                    }
                }
            }
            Band::Selected => {
                fill(px(look.margin / 2), y0, width - px(look.margin / 2), y1, theme.selected_band);
                if look.smooth {
                    // The row picked: a pink edge on its left, as Darner marks it.
                    fill(px(look.margin / 2), y0, px(look.margin / 2) + px(ACCENT_H).max(1), y1, theme.accents[0]);
                }
            }
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(px(look.margin), line, width - px(look.margin), line + one, theme.rule);
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, theme.rule);
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), theme.tone(tone_of));
                    x += 3;
                }
                y += rh;
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, theme.rule);
                let along = |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, theme.mark);
                }
                y += rh;
                continue;
            }
            Band::Plain | Band::Head => {}
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let head = row.band == Band::Head;
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            let bold = span.tone == Tone::Heading;
            // [nvfix] A smooth run stops before the next span of its row begins.
            let end = row.spans.get(n + 1).map_or(u32::from(panel.columns), |next| u32::from(next.column));
            texts.push((u32::from(span.column), at, big, span.text.as_str(), theme.tone(span.tone), bold, end));
        }
        y += rh;
    }
    let is_zh_tw = larp_core::i18n::language() == "zh-TW";
    // [nvfix] Lays a coverage mask of `w` x `h` at (x0, y0) over the picture in `colour`.
    let blend = |pixels: &mut Vec<[u8; 3]>, mask: &[u8], x0: u32, y0: u32, w: u32, h: u32, colour: [u8; 3]| {
        for y in y0..(y0 + h).min(height) {
            for x in x0..(x0 + w).min(width) {
                let alpha = mask[((y - y0) * w + (x - x0)) as usize];
                if alpha > 0 {
                    let cover = f32::from(alpha) / 255.0;
                    let at = (y * width + x) as usize;
                    let under = pixels[at];
                    pixels[at] = std::array::from_fn(|n| {
                        (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round() as u8
                    });
                }
            }
        }
    };
    let shadow = look.scale.round().max(1.0) as u32;
    for (column, top, big, text, colour, bold, end) in texts {
        let stop = px(look.margin + end.saturating_sub(1).max(column + 1) * CELL_W) as f32;
        let mut col = column;
        // [nvfix] A smooth look sets the run at the font's own width (Consolas: 0.55 of its size),
        // from where the grid puts its first column.
        let mut sx = px(look.margin + column * CELL_W) as f32;
        for c in text.chars() {
            let cw = larp_core::i18n::char_width(c) as u32 * big;
            let ch_px = px(GLYPH_H * big).max(1);
            let font_px = ((ch_px as f32 * 0.88).round()).max(8.0);
            let advance = if larp_core::i18n::char_width(c) == 2 { font_px } else { font_px * 0.55 };
            if !look.smooth && col + cw > u32::from(panel.columns) {
                break;
            }
            if c == ' ' {
                col += cw;
                sx += advance;
                continue;
            }
            if look.smooth && sx + advance > stop {
                break;
            }
            if look.smooth {
                // Darner's text: Windows' anti-aliased glyph over its shadow.
                let cw_px = advance.ceil() as u32 + 2;
                let (x0, y0) = ((sx - 1.0).round().max(0.0) as u32, px(top));
                if let Some(mask) = font::rasterize_smooth(c, cw_px, ch_px, bold) {
                    blend(&mut pixels, &mask, x0 + shadow, y0 + shadow, cw_px, ch_px, SHADOW);
                    blend(&mut pixels, &mask, x0, y0, cw_px, ch_px, colour);
                }
                sx += advance;
            } else if c.is_ascii() {
                let glyph = font::glyph(c);
                let left = look.margin + col * CELL_W + big;
                // The picture's pixels for one of the glyph's.
                let k = look.scale * big as f32;
                let (x0, y0) = (px(left), px(top));
                let x1 = px(left + glyph[0].len() as u32 * big).min(width);
                let y1 = px(top + GLYPH_H * big).min(height);
                for y in y0..y1 {
                    let (v0, v1) = ((y - y0) as f32 / k, (y + 1 - y0) as f32 / k);
                    for x in x0..x1 {
                        let (u0, u1) = ((x - x0) as f32 / k, (x + 1 - x0) as f32 / k);
                        let mut cover = 0.0f32;
                        for gy in (v0 as usize)..glyph.len().min(v1.ceil() as usize) {
                            let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                            for gx in (u0 as usize)..glyph[gy].len().min(u1.ceil() as usize) {
                                if glyph[gy][gx] {
                                    cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                                }
                            }
                        }
                        let cover = (cover / ((u1 - u0) * (v1 - v0))).clamp(0.0, 1.0);
                        if cover > 0.0 {
                            let at = (y * width + x) as usize;
                            let under = pixels[at];
                            pixels[at] = std::array::from_fn(|n| {
                                (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round() as u8
                            });
                        }
                    }
                }
            } else {
                let left = look.margin + col * CELL_W;
                let (x0, y0) = (px(left), px(top));
                let cell_w_px = px(cw * CELL_W).max(1);
                let cell_h_px = px(GLYPH_H * big).max(1);
                if let Some(mask) = font::rasterize_unicode(c, cell_w_px, cell_h_px, is_zh_tw) {
                    let x1 = (x0 + cell_w_px).min(width);
                    let y1 = (y0 + cell_h_px).min(height);
                    for y in y0..y1 {
                        let my = (y - y0) as usize;
                        for x in x0..x1 {
                            let mx = (x - x0) as usize;
                            let alpha = mask[my * cell_w_px as usize + mx];
                            if alpha > 0 {
                                let cover = f32::from(alpha) / 255.0;
                                let at = (y * width + x) as usize;
                                let under = pixels[at];
                                pixels[at] = std::array::from_fn(|n| {
                                    (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round()
                                        as u8
                                });
                            }
                        }
                    }
                }
            }
            col += cw;
        }
    }
    Picture {
        width,
        height,
        pixels,
        rgba: None,
        at: None,
    }
}

/// [nvfix] A painted picture of `width` x `height` RGBA pixels: kept for blending, and laid
/// over the panel's background for a present that copies instead.
fn painted_picture(width: u32, height: u32, rgba: Vec<[u8; 4]>) -> Option<Picture> {
    if width == 0 || height == 0 || rgba.len() != (width * height) as usize {
        return None;
    }
    let pixels = rgba
        .iter()
        .map(|&[r, g, b, a]| {
            let over = |c: u8, under: u8| ((u32::from(c) * u32::from(a) + u32::from(under) * (255 - u32::from(a))) / 255) as u8;
            [over(r, BACKGROUND[0]), over(g, BACKGROUND[1]), over(b, BACKGROUND[2])]
        })
        .collect();
    Some(Picture { width, height, pixels, rgba: Some(rgba), at: None })
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub(crate) fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub(crate) unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let v = [half(linear(r)), half(linear(g)), half(linear(b)), half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// The panel to draw at `place`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
fn picture(
    place: Place,
    drawn: u64,
    (width, height): (u32, u32),
    look_of: impl FnOnce(&Panel) -> Option<Look>,
) -> Option<(u64, Picture, Option<Look>)> {
    let (number, content) = {
        let panel = SLOTS[place as usize].panel.lock().unwrap_or_else(|e| e.into_inner());
        let (number, content) = panel.as_ref()?;
        if *number == drawn {
            return None;
        }
        (*number, content.clone())
    };
    match content {
        Content::Panel(panel) => {
            let look = look_of(&panel)?;
            Some((number, raster(&panel, look), Some(look)))
        }
        Content::Painted(painter) => {
            let (w, h, rgba) = painter(width, height)?;
            Some((number, painted_picture(w.min(width), h.min(height), rgba)?, None))
        }
        Content::Placed(painter) => {
            let (w, h, rgba, x, y) = painter(width, height)?;
            if w > width.saturating_sub(x) || h > height.saturating_sub(y) {
                return None;
            }
            let mut picture = painted_picture(w, h, rgba)?;
            picture.at = Some([x, y]);
            Some((number, picture, None))
        }
    }
}

pub(crate) use copy::{PreparedPanels, prepare, record};

/// [nvfix] A painted picture blended over the back buffer by each pixel's alpha: one triangle
/// whose pixel shader reads the picture from an upload buffer. From LarpCity's overlay
/// (GPL-3.0-or-later; after Darner's see-through pass).
mod blend {
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::s;

    use crate::host::{Host, transition};

    const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), SRV(t0)"
cbuffer Set : register(b0) { uint left; uint top; uint pitch; uint linear_light; uint wide; uint high; uint pq; float paper_white; };
ByteAddressBuffer picture : register(t0);
static const float PQ_M1 = 0.1593017578125, PQ_M2 = 78.84375;
static const float PQ_C1 = 0.8359375, PQ_C2 = 18.8515625, PQ_C3 = 18.6875;
static const float3x3 BT709_TO_BT2020 = {
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953,
};
[RootSignature(RS)]
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
[RootSignature(RS)]
float4 shade(float4 at : SV_Position) : SV_Target {
    // Kept inside the picture: helper lanes past its edge must not read
    // outside the buffer (a root view has no bounds check).
    uint2 p = uint2(clamp(int2(at.xy) - int2(left, top), int2(0, 0), int2(wide, high) - 1));
    uint word = picture.Load(p.y * pitch + p.x * 4);
    float4 c = float4(word & 255, (word >> 8) & 255, (word >> 16) & 255, word >> 24) / 255.0;
    if (linear_light != 0) {
        float3 lo = c.rgb / 12.92;
        float3 hi = pow((c.rgb + 0.055) / 1.055, 2.4);
        c.rgb = lerp(hi, lo, step(c.rgb, 0.04045));
    }
    if (pq != 0) {
        c.rgb = mul(BT709_TO_BT2020, pow(c.rgb, 2.2)) * (paper_white / 10000.0);
        float3 q = pow(saturate(c.rgb), PQ_M1);
        c.rgb = pow((PQ_C1 + PQ_C2 * q) / (1 + PQ_C3 * q), PQ_M2);
    }
    return c;
}
"#;

    struct Pass {
        root: ID3D12RootSignature,
        vs: Vec<u8>,
        ps: Vec<u8>,
        made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
    }
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Pass {}
    // SAFETY: as above.
    unsafe impl Sync for Pass {}

    fn pass(host: &Host) -> Option<&'static Pass> {
        static PASS: OnceLock<Option<Pass>> = OnceLock::new();
        PASS.get_or_init(|| {
            let made = || -> windows::core::Result<Pass> {
                let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
                let ps = crate::host::compile(SOURCE, s!("shade"), s!("ps_5_1"))?;
                // SAFETY: the root signature is inside the pixel shader.
                let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, &ps[..])? };
                Ok(Pass { root, vs, ps, made: Mutex::default() })
            };
            made().inspect_err(|e| tracing::warn!(error = %e, "overlay: no blend pass, the menu is drawn solid")).ok()
        })
        .as_ref()
    }

    fn pipeline(host: &Host, pass: &Pass, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut made = pass.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, p)) = made.iter().find(|m| m.0 == format.0) {
            return p.clone();
        }
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_SRC_ALPHA,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ZERO,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 0x7,
            ..Default::default()
        };
        let mut formats = [DXGI_FORMAT(0); 8];
        formats[0] = format;
        // SAFETY: the description points at live data and never releases its pointer.
        let p = unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&pass.root),
                VS: code(&pass.vs[..]),
                PS: code(&pass.ps[..]),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: formats,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            host.device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
        }
        .inspect_err(|e| tracing::warn!(error = %e, format = format.0, "overlay: no blend pipeline for this format"))
        .ok();
        made.push((format.0, p.clone()));
        p
    }

    fn takes(format: DXGI_FORMAT) -> bool {
        [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT]
            .contains(&format)
    }

    /// Whether a picture can be blended over a back buffer of `format`.
    pub(super) fn ready(host: &Host, format: DXGI_FORMAT) -> bool {
        takes(format) && pass(host).is_some_and(|p| pipeline(host, p, format).is_some())
    }

    /// Records `picture` (RGBA rows `pitch` bytes apart, `size` pixels)
    /// blended over `back` (a copy destination, left so) at `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        picture: &ID3D12Resource,
        pitch: u32,
        at: (u32, u32),
        size: (u32, u32),
    ) -> bool {
        if !takes(format) || at.0 >= width || at.1 >= height {
            return false;
        }
        let Some(pass) = pass(host) else { return false };
        let Some(pipeline) = pipeline(host, pass, format) else { return false };
        let rtv = host.rtv(0, Some(back), None);
        let linear = u32::from(format == DXGI_FORMAT_R16G16B16A16_FLOAT);
        let pq = u32::from(format == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active());
        let words = [at.0, at.1, pitch, linear, size.0.max(1), size.1.max(1), pq, crate::hdr::paper_white().to_bits()];
        let rect = RECT {
            left: at.0 as i32,
            top: at.1 as i32,
            right: (at.0 + size.0).min(width) as i32,
            bottom: (at.1 + size.1).min(height) as i32,
        };
        // SAFETY: an open list; live resources; the pass lives as long as the process.
        unsafe {
            list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            list.SetGraphicsRootSignature(&pass.root);
            list.SetPipelineState(&pipeline);
            list.SetGraphicsRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            list.SetGraphicsRootShaderResourceView(1, picture.GetGPUVirtualAddress());
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[rect]);
            list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
            list.DrawInstanced(3, 1, 0, 0);
            list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
        }
        true
    }
}

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{Look, PLACES, Panel, Place, SLOTS, Texel, encode, picture, scale, size};

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and the number of the panel in
    /// it. A changed panel is drawn into a new buffer; the one before lives
    /// on with the lists that copy from it.
    struct Drawn {
        output: (u32, u32, i32),
        buffer: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
        number: u64,
        /// How far the picture stands in from the output's edges (the
        /// corner's panel).
        inset: u32,
        /// [nvfix] The buffer holds RGBA blended over the frame, not a texture copied.
        blend: bool,
        /// [nvfix] Where a placed picture goes.
        at: [u32; 2],
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 16;

    /// The scale the corner's panel is drawn at: the monitor's scale for
    /// text (its DPI over 96) times how much the picture is stretched into
    /// the window, so that the panel is as large on the screen as the
    /// system's setting asks of text. At 96 DPI it is 3/4: the font's lines
    /// are 18 pixels, a little above the system's own text. In eighths, so
    /// that the panel's edges fall the same from one drawing to the next.
    fn corner_scale(back_height: u32) -> f32 {
        const AT_96_DPI: f32 = 0.75;
        let (dpi, client_height) = crate::host::shown_dpi().unwrap_or((96, back_height));
        let stretch = if client_height > 0 { back_height as f32 / client_height as f32 } else { 1.0 };
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0).clamp(0.5, 4.0)
    }

    static DRAWN: [Mutex<Option<Drawn>>; 4] = [const { Mutex::new(None) }; 4];

    #[derive(Clone)]
    struct PanelCopy {
        buffer: ID3D12Resource,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        offset: [u32; 2],
        /// [nvfix] Blended by its alpha ([`super::blend`]), not copied.
        blend: bool,
    }

    /// Panels for one output, with their immutable upload buffers kept alive.
    #[derive(Clone)]
    pub(crate) struct PreparedPanels(Vec<PanelCopy>);

    impl PartialEq for PreparedPanels {
        fn eq(&self, other: &Self) -> bool {
            // Each upload has one immutable footprint.
            self.0.len() == other.0.len()
                && self.0.iter().zip(&other.0).all(|(a, b)| a.buffer == b.buffer && a.offset == b.offset)
        }
    }

    impl PreparedPanels {
        /// Records the copies into the output in copy-destination state.
        /// Keep this snapshot until the list has run. A panel to blend is
        /// passed over here ([`record`] blends it).
        pub(crate) fn record(&self, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource) {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer the location never releases.
                pResource: unsafe { std::mem::transmute_copy(back) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            for panel in self.0.iter().filter(|p| !p.blend) {
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: as above.
                    pResource: unsafe { std::mem::transmute_copy(&panel.buffer) },
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: panel.footprint },
                };
                let [x, y] = panel.offset;
                // SAFETY: an open list and a copy destination matching the prepared output.
                unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
            }
        }
    }

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    /// Prepares and records the panels into the output in copy-destination
    /// state: copied, and a painted picture blended by its alpha. The caller
    /// keeps the snapshot until the list has run.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<PreparedPanels> {
        let panels = prepare_for(host, format, width, height, true)?;
        panels.record(list, back);
        for p in panels.0.iter().filter(|p| p.blend) {
            let f = p.footprint.Footprint;
            let at = (p.offset[0], p.offset[1]);
            super::blend::draw(host, list, back, format, (width, height), &p.buffer, f.RowPitch, at, (f.Width, f.Height));
        }
        Some(panels)
    }

    /// Reuses the uploads for panels whose content and output are unchanged.
    /// Every panel is copied: a painted picture is laid over the panel's
    /// background (a present that copies only, as the AMD and FSR paths do).
    pub(crate) fn prepare(
        host: &crate::host::Host,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<PreparedPanels> {
        prepare_for(host, format, width, height, false)
    }

    fn prepare_for(
        host: &crate::host::Host,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
        may_blend: bool,
    ) -> Option<PreparedPanels> {
        let texel = texel(format)?;
        let may_blend = may_blend && super::blend::ready(host, format);
        let panels: Vec<_> = PLACES
            .iter()
            .filter(|&&place| SLOTS[place as usize].shown.load(std::sync::atomic::Ordering::Acquire))
            .filter_map(|&place| prepare_one(host, format, texel, width, height, place, may_blend))
            .collect();
        (!panels.is_empty()).then_some(PreparedPanels(panels))
    }

    /// [`prepare`] for the panel at `place`.
    fn prepare_one(
        host: &crate::host::Host,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
        may_blend: bool,
    ) -> Option<PanelCopy> {
        // [nvfix] What mods draw is blended or not drawn: copied, it would hide the frame around it.
        if place == Place::Mods && !may_blend {
            return None;
        }
        let mut drawn = DRAWN[place as usize].lock().unwrap_or_else(|e| e.into_inner());
        let output = (width, height, format.0);
        if drawn.as_ref().is_some_and(|d| d.output != output || (d.blend && !may_blend)) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn { output, buffer: None, number: 0, inset: 0, blend: false, at: [0; 2] });
        let look_of = |panel: &Panel| match place {
            Place::Middle => {
                let s = scale(panel, width, height);
                (s > 0.0).then(|| Look::menu(s))
            }
            Place::Mods => None,
            Place::Corner | Place::Top => {
                let look = Look::corner(corner_scale(height));
                let (w, h) = size(panel, &look);
                (look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height).then_some(look)
            }
        };
        if let Some((number, picture, look)) = picture(place, d.number, (width, height), look_of) {
            if let Some(rgba) = picture.rgba.as_ref().filter(|_| may_blend) {
                let pitch = u64::from(picture.width) * 4;
                let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
                // SAFETY: the new buffer, mapped, holds the picture's rows; nothing reads it yet.
                unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr().cast::<u8>(), data, rgba.len() * 4) };
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: picture.width,
                        Height: picture.height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                };
                d.buffer = Some((resource, footprint));
                d.blend = true;
            } else {
                let pitch = (picture.width as u64 * texel.bytes() as u64)
                    .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
                let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: picture.width,
                        Height: picture.height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                };
                // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
                // picture's rows, and nothing reads it yet.
                unsafe { encode(&picture, texel, data, pitch as usize) };
                d.buffer = Some((resource, footprint));
                d.blend = false;
            }
            d.number = number;
            d.at = picture.at.unwrap_or_default();
            d.inset = match (place, look) {
                (Place::Corner | Place::Top, Some(look)) => look.px(CORNER_INSET),
                _ => 0,
            };
        }
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        let inset = d.inset;
        if f.Width + inset > width || f.Height + inset > height {
            return None;
        }
        let offset = match place {
            Place::Middle => [(width - f.Width) / 2, (height - f.Height) / 2],
            Place::Corner => [inset, inset],
            Place::Top => [(width - f.Width) / 2, inset],
            Place::Mods => d.at,
        };
        Some(PanelCopy { buffer: buffer.clone(), footprint: *footprint, offset, blend: d.blend })
    }
}

#[cfg(test)]
mod theme_tests {
    use super::{DARNER, EMBER, Look, Panel, raster};

    #[test]
    fn the_corner_panel_is_orange_and_the_menu_keeps_its_own() {
        let panel = Panel { columns: 10, rows: Vec::new() };
        let corner = raster(&panel, Look::corner(1.0));
        assert_eq!(corner.pixels[0], EMBER.accents[0]);
        assert_eq!(corner.pixels.last(), Some(&EMBER.background));
        assert_eq!(*Look::menu(1.0).theme(), DARNER);
    }
}
