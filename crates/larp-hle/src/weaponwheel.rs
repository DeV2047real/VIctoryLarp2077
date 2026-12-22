//! [nvfix] The weapon wheel's look: a ring of rounded slices with a neon edge on the picked one,
//! or the title's own cards in the same colours. Only the look: its slots, bindings, tabs, counts
//! and controls stay the title's.
//!
//! From Neon Weapon Wheel 1.1.0 (MIT, Copyright (c) 2026 Neon Weapon Wheel contributors): what is
//! changed and to what, and the shapes (`crate::wheelshapes`). It is a VISE plugin; here the two
//! files it changes are handed over by `crate::pauselayout::swap`, which needs neither VISE nor a
//! changed copy of the game's files on disk:
//! * the wheel's screen (`MV_HudQuickSelect`), a binary layout ([`crate::rbf`]) opened from
//!   memory: [`edit`];
//! * the style catalog, whose tile colours are changed: [`catalog`]. The title opens it by name
//!   through a buffer of its opener's own (title+0x48C90: the path is made on the stack, its
//!   device looked up, and the same buffer opened for reading), so the name is written over with
//!   the memory path of our copy, made from the player's own `data.rpf`.
//!
//! Anything not as it is in build 1.0.2.1 is left as the title has it.

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::rbf::{self, Attr, Element, Node};
use crate::wheelshapes::{self as shapes, Shape};

/// Elements' types (`crate::rbf`).
const INTEGER: u8 = 1;
const TRUE: u8 = 2;
const FALSE: u8 = 3;
const DOUBLE: u8 = 4;
const STRING: u8 = 6;

/// The wheel's screen in build 1.0.2.1.
pub const LAYOUT_SIZE: usize = 1_094_224;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Ring,
    Cards,
}

fn style_from(value: Option<&str>) -> Option<Style> {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off") => None,
        Some("cards") => Some(Style::Cards),
        _ => Some(Style::Ring),
    }
}

/// `LARP_WEAPON_WHEEL`: `ring` (the default), `cards`, or `0`/`off` for the title's own look.
pub fn style() -> Option<Style> {
    static STYLE: OnceLock<Option<Style>> = OnceLock::new();
    *STYLE.get_or_init(|| style_from(std::env::var("LARP_WEAPON_WHEEL").ok().as_deref()))
}

// ---- elements

fn element(name: &[u8], kind: u8, value: Vec<u8>, kids: Vec<Node>) -> Element {
    Element { name: name.to_vec(), kind, value, a: 0, b: 0, attrs: Vec::new(), kids }
}

fn double(name: &str, v: f64) -> Node {
    Node::Element(element(name.as_bytes(), DOUBLE, v.to_le_bytes().to_vec(), Vec::new()))
}

fn text_of(s: &str) -> Vec<Node> {
    vec![Node::Text([s.as_bytes(), b"\0"].concat())]
}

fn with_text(name: &str, s: &str) -> Node {
    Node::Element(element(name.as_bytes(), 0, Vec::new(), text_of(s)))
}

fn as_element(n: &Node) -> Option<&Element> {
    if let Node::Element(e) = n { Some(e) } else { None }
}

/// The structures directly in `e`.
fn structures(e: &Element) -> impl Iterator<Item = &Element> {
    e.kids.iter().filter_map(as_element).filter(|c| c.kind == 0)
}

fn position(e: &Element, name: &str) -> Option<usize> {
    e.kids.iter().position(|k| as_element(k).is_some_and(|c| c.kind == 0 && c.name == name.as_bytes()))
}

fn child<'a>(e: &'a mut Element, name: &str) -> Option<&'a mut Element> {
    let i = position(e, name)?;
    match &mut e.kids[i] {
        Node::Element(c) => Some(c),
        Node::Text(_) => None,
    }
}

/// The first structure in `e`.
fn first<'a>(e: &'a mut Element) -> Option<&'a mut Element> {
    e.kids.iter_mut().find_map(|k| match k {
        Node::Element(c) if c.kind == 0 => Some(c),
        _ => None,
    })
}

fn remove(e: &mut Element, name: &str) {
    if let Some(i) = position(e, name) {
        e.kids.remove(i);
    }
}

/// The text of `e`'s child `name`.
fn text<'a>(e: &'a Element, name: &str) -> Option<&'a [u8]> {
    e.child(name.as_bytes()).and_then(Element::text)
}

fn is_item(e: &Element) -> bool {
    e.kind == 0 && e.name == b"Item"
}

/// Where the first item named `want` is below `e`: the index at each level.
fn path_to(e: &Element, want: &str) -> Option<Vec<usize>> {
    for (i, k) in e.kids.iter().enumerate() {
        let Some(c) = as_element(k).filter(|c| c.kind == 0) else { continue };
        if is_item(c) && text(c, "Name") == Some(want.as_bytes()) {
            return Some(vec![i]);
        }
        if let Some(mut below) = path_to(c, want) {
            below.insert(0, i);
            return Some(below);
        }
    }
    None
}

fn find<'a>(e: &'a mut Element, want: &str) -> Option<&'a mut Element> {
    let path = path_to(e, want)?;
    let mut at = e;
    for i in path {
        let Node::Element(c) = &mut at.kids[i] else { return None };
        at = c;
    }
    Some(at)
}

/// Sets the value `name` of `e`, which may have it already.
fn set(e: &mut Element, name: &str, kind: u8, value: Vec<u8>) {
    let new = element(name.as_bytes(), kind, value, Vec::new());
    let old = e.kids.iter_mut().find_map(|k| match k {
        Node::Element(c) if c.kind != 0 && c.name == name.as_bytes() => Some(c),
        _ => None,
    });
    match old {
        Some(c) => *c = new,
        None => e.kids.push(Node::Element(new)),
    }
}

fn set_alpha(e: &mut Element, alpha: i64) {
    set(e, "Alpha", INTEGER, alpha.to_le_bytes().to_vec());
}

fn set_visible(e: &mut Element, on: bool) {
    set(e, "Visible", if on { TRUE } else { FALSE }, Vec::new());
}

/// Sets a number of `e`'s `LayoutParams`; a new one goes first.
fn set_layout(e: &mut Element, name: &str, v: f64) -> Option<()> {
    let params = child(e, "LayoutParams")?;
    let has = params.kids.iter().any(|k| as_element(k).is_some_and(|c| c.kind != 0 && c.name == name.as_bytes()));
    if has {
        set(params, name, DOUBLE, v.to_le_bytes().to_vec());
    } else {
        params.kids.insert(0, double(name, v));
    }
    Some(())
}

fn size_of_item(e: &Element) -> Option<(f64, f64)> {
    let params = e.child(b"LayoutParams")?;
    let number = |name: &[u8]| {
        params.kids.iter().filter_map(as_element).find(|c| c.kind == DOUBLE && c.name == name)
            .and_then(|c| <[u8; 8]>::try_from(c.value.as_slice()).ok())
            .map(f64::from_le_bytes)
    };
    Some((number(b"width")?, number(b"height")?))
}

// ---- the cards

const RADIUS: f64 = 16.0;
const EQUIPPED_ALPHA: i64 = 45;
/// The guide rings behind the wheel: as the title has them, and fainter.
const GUIDE_ALPHA: (i64, i64) = (30, 18);

/// How many of each thing were changed; [`EXPECTED`] for the screen of build 1.0.2.1.
#[derive(Debug, Default, PartialEq, Eq)]
struct Cards {
    tiles: usize,
    ammo_bars: usize,
    focus: usize,
    tutorial: usize,
    blurs: usize,
    equipped: usize,
    guides: usize,
    /// Something was not as expected.
    clash: bool,
}

const EXPECTED: Cards =
    Cards { tiles: 20, ammo_bars: 20, focus: 21, tutorial: 20, blurs: 20, equipped: 16, guides: 10, clash: false };

impl Cards {
    fn round(&mut self, e: &mut Element, radius: f64) {
        self.clash |= position(e, "RadiusProperties").is_some();
        let kids = vec![double("RadiusX", radius), double("RadiusY", radius)];
        e.kids.push(Node::Element(element(b"RadiusProperties", 0, Vec::new(), kids)));
    }

    /// `owner` is the size of the item `e` is in (or is).
    fn walk(&mut self, e: &mut Element, owner: Option<(f64, f64)>) {
        // The gap of the frame around a tile: half of what its item is larger by.
        let tile = e.kids.iter().filter_map(as_element).find(|c| is_item(c) && text(c, "Name") == Some(b"PAN_VisualSize"));
        let gap = match (owner, tile.and_then(size_of_item)) {
            (Some((w, h)), Some((tile_w, tile_h))) => (w - tile_w).min(h - tile_h) / 2.0,
            _ => 8.0,
        };
        let mut has_tile = false;
        for k in &mut e.kids {
            let Node::Element(c) = k else { continue };
            if !is_item(c) {
                continue;
            }
            let Some(name) = text(c, "Name").map(<[u8]>::to_vec) else { continue };
            match name.as_slice() {
                b"RECT_Background" => match text(c, "Style") {
                    Some(b"INVENTORY_TILE_LARGE_BACKGROUND_ENABLED" | b"INVENTORY_TILE_SMALL_BACKGROUND_ENABLED") => {
                        self.round(c, RADIUS);
                        self.tiles += 1;
                        has_tile = true;
                    }
                    Some(b"INVENTORY_TILE_AMMO_COUNTER_BACKGROUND") => {
                        set_visible(c, false);
                        self.ammo_bars += 1;
                    }
                    _ => {}
                },
                b"RECT_FocusElement" => {
                    self.clash |= !(0.0..=32.0).contains(&gap);
                    self.round(c, RADIUS + gap);
                    // the white frame of the picked tile: hidden here, not in the style catalog
                    set_visible(c, false);
                    set_alpha(c, 0);
                    self.focus += 1;
                }
                b"RECT_BackgroundTutorial" => {
                    self.round(c, RADIUS);
                    self.tutorial += 1;
                }
                b"IMG_Equipped_Indicator" if text(c, "Color") == Some(b"COLOR_OBJECTIVE") => {
                    if let Some(colour) = child(c, "Color") {
                        colour.kids = text_of("COLOR_CURRENCY_STASH");
                    }
                    set_alpha(c, EQUIPPED_ALPHA);
                    self.equipped += 1;
                }
                [b'P', b'A', b'T', b'H', b'_', b'B', b'a', b'c', b'k', b'g', b'r', b'o', b'u', b'n', b'd', b'R', b'i', b'n', b'g', b'0'..=b'4'] => {
                    for v in &mut c.kids {
                        if let Node::Element(v) = v
                            && v.kind == INTEGER
                            && v.name == b"Alpha"
                            && v.value == GUIDE_ALPHA.0.to_le_bytes()
                        {
                            v.value = GUIDE_ALPHA.1.to_le_bytes().to_vec();
                            self.guides += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        let own = if is_item(e) { size_of_item(e) } else { owner };
        for k in &mut e.kids {
            let Node::Element(c) = k else { continue };
            if c.kind != 0 {
                continue;
            }
            if has_tile && is_item(c) && text(c, "Name") == Some(b"IMG_Blur") {
                set_visible(c, false);
                self.blurs += 1;
            }
            self.walk(c, own);
        }
    }
}

// ---- the ring

/// The three marks of a slot: the title's picture, and the slot's own value that shows it.
const MARKS: [(&str, &str, &str); 3] = [
    ("IMG_Equipped_Indicator", "PAN_RingEquipped_Indicator", "_isEquipped"),
    ("IMG_Item_Owned_Indicator", "PAN_RingItem_Owned_Indicator", "_isOwned"),
    ("IMG_Unique_Item_Indicator", "PAN_RingUnique_Item_Indicator", "_isUniqueItem"),
];

/// Elements of the title's the ring's are copies of.
struct Ring {
    path: Element,
    panel: Element,
}

impl Ring {
    fn path(&self, s: &Shape) -> Option<Node> {
        let mut p = self.path.clone();
        let [left, top, width, height] = s.at;
        child(&mut p, "LayoutParams")?.kids = vec![
            double("leftMargin", left),
            double("topMargin", top),
            double("width", width),
            double("height", height),
            with_text("widthContentMode", "CONTENT_MODE_RAW"),
            with_text("heightContentMode", "CONTENT_MODE_RAW"),
            with_text("horizontalAlignment", "HALIGN_LEFT"),
            with_text("verticalAlignment", "VALIGN_TOP"),
        ];
        remove(&mut p, "BindingSet");
        set_visible(&mut p, true);
        child(&mut p, "Name")?.kids = text_of(s.name);
        set_alpha(&mut p, s.alpha);
        child(&mut p, "Data")?.kids = text_of(s.data);
        let size = child(&mut p, "ContentSize")?;
        for (name, v) in [(b"x", width), (b"y", height)] {
            let v = v.to_le_bytes().to_vec();
            if let Some(a) = size.attrs.iter_mut().find(|a| a.name == name && a.kind == DOUBLE) {
                a.value = v;
            } else {
                size.kids.iter_mut().find_map(|k| match k {
                    Node::Element(c) if c.name == name && c.kind == DOUBLE => Some(c),
                    _ => None,
                })?.value = v;
            }
        }
        match s.colour {
            Some(colour) => child(&mut p, "Color")?.kids = text_of(colour),
            None => {
                let after = position(&p, "Color")? + 1;
                p.kids.insert(after, with_text("Style", "INVENTORY_TILE_LARGE_BACKGROUND_ENABLED"));
            }
        }
        Some(Node::Element(p))
    }

    /// A panel as large as the wheel holding `shapes`; with `slot`, shown while that one is picked.
    fn panel(&self, name: &str, kids: Vec<Node>, slot: Option<i64>) -> Option<Element> {
        let mut p = self.panel.clone();
        child(&mut p, "Name")?.kids = text_of(name);
        child(&mut p, "LayoutParams")?.kids.retain(|k| !as_element(k).is_some_and(|c| c.name.ends_with(b"Margin")));
        set_layout(&mut p, "width", shapes::BOX)?;
        set_layout(&mut p, "height", shapes::BOX)?;
        remove(&mut p, "BindingSet");
        if let Some(slot) = slot {
            let mut bind = self.path.child(b"BindingSet")?.clone();
            let request = first(child(&mut bind, "LinkRequests")?)?;
            child(child(request, "BindingSetup")?, "Path")?.kids = text_of("WeaponWheelRoot._focusedIndex");
            set(child(child(request, "Converter")?, "TargetValue")?, "value", INTEGER, slot.to_le_bytes().to_vec());
            let before = position(&p, "Name")?;
            p.kids.insert(before, Node::Element(bind));
            set_visible(&mut p, false);
        }
        child(&mut p, "Children")?.kids = kids;
        Some(p)
    }

    fn shapes(&self, shapes: &[Shape]) -> Option<Vec<Node>> {
        shapes.iter().map(|s| self.path(s)).collect()
    }
}

/// Points a copied binding's target at another element: the names on the way to it.
fn point_at(target: &mut Element, way: &[&str]) -> Option<()> {
    let elements = child(child(target, "TargetElement")?, "pathElements")?;
    let one = first(elements)?.clone();
    elements.kids = way
        .iter()
        .map(|name| {
            let mut e = one.clone();
            e.kids = text_of(name);
            Node::Element(e)
        })
        .collect();
    Some(())
}

/// Whether `e` has exactly the one key `key`.
fn keyed(e: &Element, key: &str) -> bool {
    let in_attrs = e.attrs.iter().filter(|a: &&Attr| a.name == b"key").map(|a| a.value.as_slice());
    let in_kids = e.kids.iter().filter_map(as_element).filter(|c| c.kind != 0 && c.name == b"key").map(|c| c.value.as_slice());
    let mut keys = in_attrs.chain(in_kids);
    keys.next() == Some(key.as_bytes()) && keys.next().is_none()
}

/// The targets of the slot's value `key`: what its binding sets by it.
fn targets<'a>(slot: &'a mut Element, key: &str) -> Option<&'a mut Element> {
    let request = first(child(child(slot, "BindingSet")?, "LinkRequests")?)?;
    let templates = child(child(request, "Converter")?, "DataTemplates")?;
    if structures(templates).filter(|e| keyed(e, key)).count() != 1 {
        return None;
    }
    let template = templates.kids.iter_mut().find_map(|k| match k {
        Node::Element(c) if c.kind == 0 && keyed(c, key) => Some(c),
        _ => None,
    })?;
    child(template, "Targets")
}

/// One wheel (`sub`: the one on foot, or a trunk's) made a ring. `plus`: a cross in empty slots.
fn ring_wheel(root: &mut Element, ring: &Ring, sub: &str, plus: bool) -> Option<()> {
    let cross = find(find(root, sub)?, "PAN_CombatCrossContainer")?;
    let oval = find(cross, "RPAN_WeaponOval")?;
    set_layout(oval, "width", shapes::PANEL)?;
    set_layout(oval, "height", shapes::PANEL)?;
    for k in 0..8 {
        let slot = find(oval, &format!("PRE_Item_{k}"))?;
        set_layout(slot, "width", shapes::SLOT)?;
        set_layout(slot, "height", shapes::SLOT)?;
        if k % 2 == 1 {
            for (name, v) in ["leftMargin", "rightMargin", "topMargin", "bottomMargin"].iter().zip(shapes::DIAGONAL[k / 2]) {
                set_layout(slot, name, v)?;
            }
        }
        // The card and its blur go; the marks are drawn on the ring instead of the title's.
        let visual = find(slot, "PAN_VisualSize")?;
        let (mut cards, mut blurs) = (0, 0);
        for c in &mut child(visual, "Children")?.kids {
            let Node::Element(c) = c else { continue };
            if c.kind != 0 {
                continue;
            }
            match text(c, "Name") {
                Some(b"RECT_Background") if text(c, "Style").is_some_and(|s| s.starts_with(b"INVENTORY_TILE_LARGE_BACKGROUND")) => {
                    set_visible(c, false);
                    cards += 1;
                }
                Some(b"IMG_Blur") => {
                    set_alpha(c, 0);
                    blurs += 1;
                }
                _ => {}
            }
        }
        if (cards, blurs) != (1, 1) {
            return None;
        }
        let mut marks = Vec::new();
        for (m, (picture, name, key)) in MARKS.iter().enumerate() {
            set_alpha(find(find(slot, "PAN_VisualSize")?, picture)?, 0);
            let mut panel = ring.panel(name, ring.shapes(&shapes::MARKS[k][m])?, None)?;
            set_visible(&mut panel, false);
            marks.push(Node::Element(panel));
            let to = targets(slot, key)?;
            let mut target = first(to)?.clone();
            point_at(&mut target, &["Children", "PAN_VisualSize", "Children", name, "Visible"])?;
            to.kids.push(Node::Element(target));
        }
        child(find(slot, "PAN_VisualSize")?, "Children")?.kids.splice(0..0, marks);
        if plus {
            let to = targets(slot, "_isSlotEmpty")?;
            let is_bool = |e: &&Element| {
                e.child(b"Converter").and_then(|c| c.attrs.first())
                    .is_some_and(|a| a.kind == STRING && a.value == b"rage__fwuiBoolValueConversion")
            };
            let mut target = structures(to).find(is_bool)?.clone();
            let converter = child(&mut target, "Converter")?;
            converter.attrs.retain(|a| a.name != b"Invert");
            converter.kids.retain(|k| !as_element(k).is_some_and(|c| c.name == b"Invert"));
            point_at(&mut target, &["Children", "PAN_RingEmptyPlus", "Visible"])?;
            to.kids.push(Node::Element(target));
            let mut panel = ring.panel("PAN_RingEmptyPlus", ring.shapes(&shapes::PLUS[k..=k])?, None)?;
            set_visible(&mut panel, false);
            child(slot, "Children")?.kids.push(Node::Element(panel));
        }
    }
    let scale = oval.child(b"Scale").cloned();
    for k in 0..5 {
        set_alpha(find(cross, &format!("PATH_BackgroundRing{k}"))?, 0);
    }
    let mut slices = ring.shapes(&shapes::IDLE)?;
    for (k, focus) in shapes::FOCUS.iter().enumerate() {
        slices.push(Node::Element(ring.panel(&format!("PAN_RingFocus{k}"), ring.shapes(focus)?, Some(k as i64))?));
    }
    let mut panel = ring.panel("PRE_RingSlices", slices, None)?;
    if let Some(scale) = scale {
        let before = position(&panel, "Name")?;
        panel.kids.insert(before, Node::Element(scale));
    }
    // Under the text in the middle, over what is behind the wheel.
    let kids = &mut child(cross, "Children")?.kids;
    let before = kids.iter().position(|k| {
        as_element(k).is_some_and(|c| is_item(c) && text(c, "Name") == Some(b"SP_Center_Info_Text"))
    })?;
    kids.insert(before, Node::Element(panel));
    Some(())
}

fn ring(root: &mut Element) -> Option<()> {
    let ring = Ring { path: find(root, "PATH_BackgroundRing0")?.clone(), panel: find(root, "PRE_BackgroundRings")?.clone() };
    ring_wheel(root, &ring, "SUB_Weapons", true)?;
    ring_wheel(root, &ring, "SUB_Weapons_Trunk", false)
}

fn edit_as(bytes: &[u8], style: Style) -> Option<Vec<u8>> {
    let mut doc = rbf::parse(bytes)?;
    // The document as one element, to look through it as any other.
    let mut root = element(b"", 0, Vec::new(), std::mem::take(&mut doc.kids));
    let mut cards = Cards::default();
    cards.walk(&mut root, None);
    if cards != EXPECTED {
        return None;
    }
    if style == Style::Ring {
        let mut ringed = root.clone();
        if ring(&mut ringed).is_some() {
            root = ringed;
        } else {
            tracing::warn!("weapon wheel: the ring does not fit this screen; the cards instead");
        }
    }
    doc.kids = root.kids;
    rbf::write(&doc)
}

/// The wheel's screen in our look; `None` where it is not as expected.
pub fn edit(bytes: &[u8]) -> Option<Vec<u8>> {
    edit_as(bytes, style()?)
}

// ---- the colours

/// The style catalog as the title asks for it.
const CATALOG: &[u8] = b"platform:/data/ui/styles_catalog.zmt";
/// Where `data.rpf` of build 1.0.2.1 has it: zlib streams of 64 KB each, every one at the next
/// multiple of 16 bytes, and a last part stored as it is.
const CATALOG_AT: u64 = 473_165_824;
const CATALOG_STORED: usize = 0x1_B0E8;
const CATALOG_SIZE: usize = 595_480;
const CATALOG_PART: usize = 65_536;
/// The BLAKE3 of the title's.
const CATALOG_HASH: &str = "5e92477cb4fd5c79d24de2e5e0c2c7adc51316be0fc4b6d7b038e5b3bc11e014";

/// The changed bytes: where, the title's and ours.
/// The mod's change of the focus frame's alpha (0x01_BEBC, 100 to 0) is left out: that style frames
/// the picked tile of the radio wheel too. The weapon wheel hides its frames itself ([`edit`]).
const COLOURS: [(usize, &[u8], &[u8]); 11] = [
    (0x01_F8CC, &[0x1E], &[0x00]),
    (0x01_F8D8, &[0xC5, 0xF3, 0xFD, 0xAC, 0x0A], &[0x09, 0x1A, 0xF9, 0xE1, 0x15]),
    (0x01_FF7C, &[0x1E], &[0x00]),
    (0x01_FF88, &[0xC5, 0xF3, 0xFD, 0xAC, 0x0A], &[0x09, 0x1A, 0xF9, 0xE1, 0x15]),
    (0x04_7A5B, &[0xFA, 0x00], &[0x36, 0x01]),
    (0x07_D350, &[0xC5, 0xF3, 0xFD, 0xAC, 0x46], &[0x92, 0x76, 0x9B, 0x81, 0x64]),
    (0x07_D35A, &[0x00, 0x3F, 0xC5, 0xF3, 0xFD, 0xAC, 0x14], &[0x80, 0x3F, 0x70, 0xF2, 0x4D, 0x5F, 0x64]),
    (0x07_D4DC, &[0xC5, 0xF3, 0xFD, 0xAC, 0x46], &[0x93, 0x4C, 0xDA, 0xB4, 0x50]),
    (0x07_D4E6, &[0x00, 0x3F, 0xC5, 0xF3, 0xFD, 0xAC, 0x14], &[0x80, 0x3F, 0xFF, 0xC3, 0xF9, 0x46, 0x48]),
    (0x08_3DD8, &[0x02, 0x00, 0x00, 0xAC, 0x0A], &[0x1C, 0x00, 0x00, 0xFA, 0x00]),
    (0x08_40B8, &[0x02, 0x00, 0x00, 0x17, 0x0B], &[0x1C, 0x00, 0x00, 0xFA, 0x00]),
];

/// The catalog out of its stored form.
fn unpack(stored: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(CATALOG_SIZE);
    let mut at = 0usize;
    while out.len() < CATALOG_SIZE {
        at = at.next_multiple_of(16);
        let from = stored.get(at..)?;
        let left = CATALOG_SIZE - out.len();
        if left < CATALOG_PART {
            out.extend_from_slice(from.get(..left)?);
            break;
        }
        let mut part = vec![0u8; CATALOG_PART];
        let mut inflate = zlib_rs::Inflate::new(true, 15);
        inflate.decompress(from, &mut part, zlib_rs::InflateFlush::Finish).ok()?;
        if inflate.total_out() as usize != CATALOG_PART {
            return None;
        }
        at += inflate.total_in() as usize;
        out.extend_from_slice(&part);
    }
    Some(out)
}

/// The catalog in our colours; `None` where it is not the one expected.
fn recolour(mut catalog: Vec<u8>) -> Option<Vec<u8>> {
    if blake3::hash(&catalog).to_hex().as_str() != CATALOG_HASH {
        return None;
    }
    for (at, from, to) in COLOURS {
        let bytes = catalog.get_mut(at..at + from.len())?;
        if bytes != from {
            return None;
        }
        bytes.copy_from_slice(to);
    }
    Some(catalog)
}

/// The game's folder: the one its program is in, or `LARP_GAME_DIR`.
fn game_files() -> impl Iterator<Item = PathBuf> {
    let program = crate::runtime::main_image().and_then(crate::runtime::image_path);
    let beside = program.and_then(|p| p.parent().map(|d| d.join("data.rpf")));
    let named = std::env::var_os("LARP_GAME_DIR").map(|d| PathBuf::from(d).join("data.rpf"));
    beside.into_iter().chain(named)
}

fn stored(file: PathBuf) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(file)?;
    f.seek(SeekFrom::Start(CATALOG_AT))?;
    let mut bytes = vec![0; CATALOG_STORED];
    f.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Whether `path` is the style catalog and the wheel is ours.
pub fn is_catalog(path: &[u8]) -> bool {
    path.eq_ignore_ascii_case(CATALOG) && style().is_some()
}

/// The catalog in our colours, made once from the player's own game files and kept for the run.
pub fn catalog() -> Option<&'static [u8]> {
    static MADE: OnceLock<Option<&'static [u8]>> = OnceLock::new();
    *MADE.get_or_init(|| {
        let made = game_files().find_map(|f| stored(f).ok()).and_then(|s| unpack(&s)).and_then(recolour);
        if made.is_none() {
            tracing::warn!("weapon wheel: data.rpf's style catalog is not as expected; its colours stay the title's");
        }
        made.map(|m| &*Box::leak(m.into_boxed_slice()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_style_is_the_ring_unless_named() {
        assert_eq!(style_from(None), Some(Style::Ring));
        assert_eq!(style_from(Some("ring")), Some(Style::Ring));
        assert_eq!(style_from(Some(" Cards ")), Some(Style::Cards));
        assert_eq!(style_from(Some("0")), None);
        assert_eq!(style_from(Some("off")), None);
    }

    #[test]
    fn other_screens_and_catalogs_are_left_alone() {
        let screen = Element { name: b"UIScreen".to_vec(), ..element(b"", 0, Vec::new(), text_of("x")) };
        let bytes = rbf::write(&rbf::Doc { version: Some(1), kids: vec![Node::Element(screen)] }).unwrap();
        assert_eq!(edit_as(&bytes, Style::Ring), None);
        assert_eq!(edit_as(b"RBF1", Style::Ring), None);
        assert_eq!(recolour(vec![0; CATALOG_SIZE]), None);
        assert_eq!(unpack(&[0; 64]), None);
        assert!(!CATALOG.eq_ignore_ascii_case(b"platform:/data/ui/loose/main_colortable.zmt"));
    }

    #[test]
    fn values_are_set_once_and_layout_numbers_go_first() {
        let mut e = element(b"Item", 0, Vec::new(), vec![Node::Element(element(b"LayoutParams", 0, Vec::new(), vec![double("width", 1.0)]))]);
        set_alpha(&mut e, 5);
        set_alpha(&mut e, 7);
        assert_eq!(e.kids.len(), 2);
        set_layout(&mut e, "width", 3.0).unwrap();
        set_layout(&mut e, "height", 4.0).unwrap();
        assert_eq!(size_of_item(&e), Some((3.0, 4.0)));
        assert_eq!(e.child(b"LayoutParams").unwrap().kids[0], double("height", 4.0));
    }

    /// The title's own wheel, captured by `crate::filelog` (`LARP_WHEEL_LAYOUT` names it), in both
    /// styles. `LARP_WHEEL_OUT` names a folder to put the results in.
    #[test]
    #[ignore = "needs a captured wheel screen"]
    fn the_title_s_wheel_takes_both_styles() {
        let bytes = std::fs::read(std::env::var_os("LARP_WHEEL_LAYOUT").expect("LARP_WHEEL_LAYOUT")).unwrap();
        assert_eq!(bytes.len(), LAYOUT_SIZE);
        assert_eq!(rbf::write(&rbf::parse(&bytes).unwrap()).unwrap(), bytes);
        let count = |b: &[u8], what: &[u8]| b.windows(what.len()).filter(|w| *w == what).count();
        let start = std::time::Instant::now();
        let ring = edit_as(&bytes, Style::Ring).unwrap();
        println!("ring made in {:?}: {} bytes", start.elapsed(), ring.len());
        let cards = edit_as(&bytes, Style::Cards).unwrap();
        // Both wheels: 8 focus panels and 3 marks for each of 8 slots; the cross on foot only.
        assert_eq!(count(&ring, b"PRE_RingSlices"), 2);
        assert_eq!(count(&ring, b"WeaponWheelRoot._focusedIndex\0") - count(&bytes, b"WeaponWheelRoot._focusedIndex\0"), 16);
        // Each mark's panel, and the binding that shows it.
        assert_eq!(count(&ring, b"PAN_RingEquipped_Indicator\0"), 32);
        assert_eq!(count(&ring, b"PAN_RingEmptyPlus\0"), 16);
        assert_eq!(count(&cards, b"PRE_RingSlices"), 0);
        for made in [&ring, &cards] {
            assert_eq!(&rbf::write(&rbf::parse(made).unwrap()).unwrap(), made);
            assert_eq!(edit_as(made, Style::Ring), None, "already ours");
        }
        if let Some(out) = std::env::var_os("LARP_WHEEL_OUT").map(PathBuf::from) {
            std::fs::write(out.join("ring.bin"), &ring).unwrap();
            std::fs::write(out.join("cards.bin"), &cards).unwrap();
        }
    }

    /// The catalog out of the player's `data.rpf` (in `LARP_GAME_DIR`).
    #[test]
    #[ignore = "needs the game"]
    fn the_title_s_catalog_takes_the_colours() {
        let dir = PathBuf::from(std::env::var_os("LARP_GAME_DIR").expect("LARP_GAME_DIR"));
        let catalog = unpack(&stored(dir.join("data.rpf")).unwrap()).unwrap();
        println!("catalog {}", blake3::hash(&catalog).to_hex());
        let ours = recolour(catalog.clone()).unwrap();
        assert_eq!(ours.len(), catalog.len());
        if let Some(out) = std::env::var_os("LARP_WHEEL_OUT").map(PathBuf::from) {
            std::fs::write(out.join("catalog.bin"), &ours).unwrap();
        }
    }
}
