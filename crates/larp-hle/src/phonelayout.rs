//! [nvfix] A Browser icon on the home screen of the title's phone, and the picture it opens.
//!
//! The home screen is the UI screen `SCRN_HomeScreen`, a binary layout ([`crate::rbf`]) the
//! title opens from memory as it does the pause menu's, so `crate::pauselayout::swap` hands the
//! title our changed copy in the same way. The grid of apps is filled by the title's script, so
//! our icon cannot be one of them: it stands in a row of its own under the grid (a dock), which
//! the title's own focus handling should reach with down. What [`edit`] puts in:
//!
//! * the dock with the icon ([`dock`]), and its name where the title shows an app's;
//! * a sub-screen ([`picture`]) the icon's select opens and back closes, as the pause menu's
//!   Game row does with its own. While it is open the home screen's back, reminders and page
//!   keys are off, so back closes the picture and not the phone.
//!
//! The picture is a test: drawn shapes, to see that the icon takes the focus, that the
//! sub-screen opens over the phone and that back leaves it. Web pages come later.

use crate::rbf::{self, Attr, Element, Node};

/// The screen's name, looked for before the file is read in full.
pub const SCREEN: &[u8] = b"SCRN_HomeScreen";
/// Our texts' keys (`crate::pausemenu::text` answers their hashes).
pub const NAME_KEY: &str = "LARP_PHONE_BROWSER";
pub const TEST_KEY: &str = "LARP_PHONE_TEST";

const CONTENT: &[u8] = b"GRD_HomeScreenContent";
const APPS: &[u8] = b"WPAN_AppList";
const APP_NAME: &[u8] = b"GRD_AppName";
const PICTURE: &str = "SS_LarpBrowser";
/// Whether our icon has the focus, from anywhere in the screen.
const FOCUSED: &str = "@.SCRN_HomeScreen.Children.GRD_HomeScreenContent.Children.PAN_LarpDock.Children.PAN_LarpBrowser.\
     BehaviorSet.Behaviors.focusable.Focused";
/// Whether a sub-screen is open (the title's weapon wheel asks this of its own screen).
const OPEN: &str = "@.SCRN_HomeScreen.HasAnySubscreenActive";

/// The home screen's rows as the title has them, by their fixed height (0: none given). The
/// apps are in row 4; rows 3 and 5 are only space, and the dock goes in row 5.
const ROWS: [f64; 10] = [0.0, 32.0, 0.0, 84.0, 0.0, 84.0, 0.0, 64.0, 32.0, 64.0];
/// What row 3 becomes, so that four rows of apps still fit above the dock.
const ROW_3: f64 = 40.0;

/// The phone's screen.
const W: f64 = 864.0;
const H: f64 = 1536.0;

/// Off with `LARP_PHONE_BROWSER=0`: the phone is the title's own.
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_PHONE_BROWSER").is_ok_and(|v| matches!(v.trim(), "0" | "off")))
}

// --- Elements as the title's files have them ---------------------------------------------------

fn element(name: &str, kind: u8, value: Vec<u8>, attrs: Vec<Attr>, kids: Vec<Node>) -> Node {
    Node::Element(Element { name: name.into(), kind, value, a: 0, b: 0, attrs, kids })
}

fn el(name: &str, kids: Vec<Node>) -> Node {
    element(name, 0, Vec::new(), Vec::new(), kids)
}

/// A structure with its class in the `type` attribute.
fn class(name: &str, class: &str, kids: Vec<Node>) -> Node {
    element(name, 0, Vec::new(), vec![Attr { name: b"type".to_vec(), kind: 6, value: class.into() }], kids)
}

fn text(name: &str, value: &str) -> Node {
    let mut t = value.as_bytes().to_vec();
    t.push(0);
    el(name, vec![Node::Text(t)])
}

fn number(name: &str, value: f64) -> Node {
    element(name, 4, value.to_le_bytes().to_vec(), Vec::new(), Vec::new())
}

/// A whole number: what the title has for a grid's rows and columns and for an alpha (in
/// hundredths). Given as [`number`] they are not read, and the object is in row 0, column 0.
fn whole(name: &str, value: i64) -> Node {
    element(name, 1, value.to_le_bytes().to_vec(), Vec::new(), Vec::new())
}

fn yes(name: &str) -> Node {
    element(name, 2, Vec::new(), Vec::new(), Vec::new())
}

/// Where an object is in its parent: how it lines up, after its margins or size in `sizes`.
/// With a `width` or `height` given, that side is taken as it is.
fn layout(sizes: &[(&str, f64)], across: &str, down: &str) -> Node {
    let mode = |side: &str| if sizes.iter().any(|(n, _)| *n == side) { "CONTENT_MODE_RAW" } else { "CONTENT_MODE_AUTO" };
    let mut kids: Vec<Node> = sizes.iter().map(|&(n, v)| number(n, v)).collect();
    kids.extend([
        text("widthContentMode", mode("width")),
        text("heightContentMode", mode("height")),
        text("horizontalAlignment", across),
        text("verticalAlignment", down),
    ]);
    el("LayoutParams", kids)
}

fn filling() -> Node {
    layout(&[], "HALIGN_STRETCH", "VALIGN_STRETCH")
}

/// A box at `(x, y)` of the phone's screen.
fn placed(x: f64, y: f64, w: f64, h: f64) -> Node {
    layout(&[("width", w), ("height", h), ("leftMargin", x), ("topMargin", y)], "HALIGN_LEFT", "VALIGN_TOP")
}

fn stretch() -> Node {
    class("SpecializedLayoutParams", "rage__fwuiStretchParams", vec![text("Stretch", "FILL")])
}

fn behaviors(list: Vec<Node>) -> Node {
    el("BehaviorSet", vec![el("Behaviors", list)])
}

/// The object's `member` follows `path`, or its opposite.
fn follows(member: &str, path: &str, opposite: bool) -> Node {
    let side = |name: &str, path: &str| el(name, vec![text("PathType", "PATH_LOCAL"), text("Path", path)]);
    let mut kids = vec![side("MemberPath", member), side("BindingSetup", path)];
    if opposite {
        kids.push(class("Converter", "rage__fwuiBoolValueConversion", vec![yes("Invert")]));
    }
    kids.push(text("LinkAttributes", "OPTIONAL_LINK"));
    el("Item", kids)
}

fn bindings(list: Vec<Node>) -> Node {
    el("BindingSet", vec![el("LinkRequests", list)])
}

const HOTKEY: &str = "uiScreenHotkeyBehavior";
const SELECT: &str = "uiScreenSelectableBehavior";
const ACCEPT: &str = "rage__fwuiInputMessageAccept";
const BACK: &str = "rage__fwuiInputMessageBack";
const EXIT: &str = "fwuiExitSubscreen";

/// A press of `message` on the object that goes to the sub-screen `to`.
fn press(kind: &str, message: &str, hint: &str, to: &str) -> Node {
    let mut kids = vec![text("Name", "selectable")];
    if kind == SELECT {
        kids.push(text("Flags", "OP_TRIGGER_FLAGS_ON_SELECT"));
    }
    kids.extend([text("HintText", hint), text("Message", message), text("SubscreenLink", to)]);
    class("Item", kind, kids)
}

fn focusable() -> Node {
    class("Item", "uiScreenFocusableBehavior", vec![text("Name", "focusable")])
}

fn navigable() -> Node {
    behaviors(vec![class("Item", "uiScreenNavigationBehavior", vec![text("Name", "navigable")])])
}

fn no(name: &str) -> Node {
    element(name, 3, Vec::new(), Vec::new(), Vec::new())
}

fn sprite() -> Node {
    class("Item", "rage__fwuiDisplayObjectBehavior", vec![text("SymbolName", "flash.display.Sprite")])
}

fn panel(kids: Vec<Node>) -> Node {
    class("Item", "rage__fwuiPanel", kids)
}

fn rectangle(name: &str, at: Node, colour: &str) -> Node {
    class("Item", "UIRectangle", vec![at, stretch(), text("Name", name), text("Color", colour)])
}

fn circle(name: &str, at: Node, colour: &str) -> Node {
    class("Item", "UICircle", vec![at, text("Name", name), text("Color", colour)])
}

/// A drawing in a box of [`BOX`], as `crate::pauselayout`'s icons are made: the commands M, H,
/// V, C and Z only.
fn path(name: &str, at: Node, colour: &str, data: &str) -> Node {
    let edge = |name: &str| Attr { name: name.into(), kind: 4, value: BOX.to_le_bytes().to_vec() };
    let size = element("ContentSize", 0, Vec::new(), vec![edge("x"), edge("y")], Vec::new());
    class("Item", "UIPath", vec![at, stretch(), text("Name", name), text("Color", colour), text("Data", data), size])
}

fn words(name: &str, at: Node, style: &str, key: &str) -> Node {
    class("Item", "UIText", vec![at, text("Style", style), text("Name", name), text("Text", key)])
}

// --- What is put in ----------------------------------------------------------------------------

/// The side of the drawings' box.
const BOX: f64 = 128.0;
/// A globe: its rim and its middle meridian (its equator is a rectangle).
const GLOBE: &str = "M64 8C33 8 8 33 8 64C8 95 33 120 64 120C95 120 120 95 120 64C120 33 95 8 64 8ZM64 16C90 16 112 38 112 64C112 \
     90 90 112 64 112C38 112 16 90 16 64C16 38 38 16 64 16Z";
const MERIDIAN: &str = "M64 10C46 10 36 36 36 64C36 92 46 118 64 118C82 118 92 92 92 64C92 36 82 10 64 10ZM64 18C75 18 84 38 84 \
     64C84 90 75 110 64 110C53 110 44 90 44 64C44 38 53 18 64 18Z";
/// A palm: its trunk and its fronds.
const TRUNK: &str = "M66 34C62 60 60 92 50 128H62C68 96 70 62 71 34Z";
const FRONDS: &str = "M68 36C52 18 30 18 12 40C32 30 50 32 68 36ZM68 36C50 30 26 40 18 68C34 48 50 42 68 36ZM68 36C56 14 44 8 26 \
     10C44 16 56 24 68 36ZM68 36C66 16 76 4 96 4C82 12 76 24 68 36ZM68 36C84 18 106 20 122 42C104 32 86 32 68 36ZM68 36C88 32 \
     108 44 114 70C100 50 86 42 68 36ZM68 36C58 42 48 60 48 82C56 62 62 50 68 36ZM68 36C80 44 88 60 88 80C80 62 74 50 68 36Z";

/// Our icon's row: a round app icon as the title's are (144, its picture 8 in). What takes the
/// focus and opens the picture is as wide as the row, as the title's own widget above the apps
/// is, so that down reaches it from any column of them.
fn dock() -> Node {
    let drawn = |name: &str, data: &str| path(name, placed(30.0, 30.0, 84.0, 84.0), "COLOR_WHITE", data);
    // The icon's ground is #262626, for which the title names no colour: white at 15 hundredths
    // on black (38 of 255).
    let Node::Element(mut tint) = circle("CIRC_Icon_Tint", placed(8.0, 8.0, 128.0, 128.0), "COLOR_PURE_WHITE") else {
        unreachable!("an element");
    };
    tint.kids.push(whole("Alpha", 15));
    let highlight = class(
        "Item",
        "UICircle",
        vec![
            placed(0.0, 0.0, 144.0, 144.0),
            bindings(vec![follows("Visible", "^.^.BehaviorSet.Behaviors.focusable.Focused", false)]),
            text("Style", "APP_TILE_FOCUSED"),
            text("Name", "CIRC_App_Highlight"),
        ],
    );
    let equator = placed(37.0, 69.5, 70.0, 5.0);
    let icon = panel(vec![
        layout(&[("height", 144.0)], "HALIGN_STRETCH", "VALIGN_TOP"),
        behaviors(vec![focusable(), press(SELECT, ACCEPT, "IB_SELECT", PICTURE), sprite()]),
        text("Name", "PAN_LarpBrowser"),
        el(
            "Children",
            vec![
                highlight,
                circle("CIRC_Icon", placed(8.0, 8.0, 128.0, 128.0), "COLOR_BLACK"),
                Node::Element(tint),
                drawn("PATH_Globe", GLOBE),
                drawn("PATH_Meridian", MERIDIAN),
                rectangle("RECT_Equator", equator, "COLOR_WHITE"),
            ],
        ),
    ]);
    let margins = [("leftMargin", 64.0), ("topMargin", 32.0), ("rightMargin", 64.0), ("bottomMargin", 8.0)];
    panel(vec![
        layout(&margins, "HALIGN_STRETCH", "VALIGN_TOP"),
        navigable(),
        class("DependencyLayoutParams", "rage__GridChildParams", vec![whole("row", 5), whole("column", 1)]),
        text("Name", "PAN_LarpDock"),
        el("Children", vec![icon]),
    ])
}

/// The sub-screen our icon opens: the test picture over the whole of the phone.
fn picture() -> Node {
    let mut drawn = vec![
        rectangle("RECT_Ground", filling(), "COLOR_BLACK"),
        rectangle("RECT_Sky", placed(0.0, 0.0, W, 620.0), "COLOR_THEME_ACCENT_PRIMARY"),
        rectangle("RECT_Glow", placed(0.0, 620.0, W, 280.0), "COLOR_ORANGE"),
        circle("CIRC_Sun", placed(272.0, 560.0, 320.0, 320.0), "COLOR_WHITE"),
        rectangle("RECT_Sea", placed(0.0, 780.0, W, 300.0), "COLOR_THEME_ACCENT_SECONDARY"),
    ];
    for (n, (x, y, side)) in [(20.0, 420.0, 660.0), (500.0, 600.0, 480.0)].into_iter().enumerate() {
        // The right one is cut by the phone's edge: kept inside it.
        let (x, side): (f64, f64) = (x, f64::min(side, W - x));
        for (part, data) in [("Trunk", TRUNK), ("Fronds", FRONDS)] {
            drawn.push(path(&format!("PATH_{part}_{n}"), placed(x, y, side, side), "COLOR_BLACK", data));
        }
    }
    // As a test card has them: bars of plain colours, to see that they come out as they should.
    let bars = [
        "COLOR_WHITE",
        "COLOR_ORANGE",
        "COLOR_VALUE_POSITIVE",
        "COLOR_VALUE_NEGATIVE",
        "COLOR_THEME_ACCENT_PRIMARY",
        "COLOR_THEME_ACCENT_SECONDARY",
    ];
    let wide = W / bars.len() as f64;
    for (n, colour) in bars.iter().enumerate() {
        drawn.push(rectangle(&format!("RECT_Bar_{n}"), placed(n as f64 * wide, 1080.0, wide, 180.0), colour));
    }
    let middle = |y: f64| layout(&[("topMargin", y)], "HALIGN_CENTER", "VALIGN_TOP");
    drawn.push(words("TXT_Title", middle(160.0), "PHONE_APP_NAME", NAME_KEY));
    drawn.push(words("TXT_Test", middle(1340.0), "WIDGET_HEADER_TEXT", TEST_KEY));
    // It takes the focus and select, which leaves it too: neither is for the apps under it.
    let canvas = panel(vec![
        filling(),
        behaviors(vec![focusable(), press(SELECT, ACCEPT, "IB_BACK", EXIT), sprite()]),
        text("Name", "PAN_LarpPicture"),
        el("Children", drawn),
    ]);
    let host = panel(vec![
        layout(&[("width", W), ("height", H)], "HALIGN_LEFT", "VALIGN_TOP"),
        navigable(),
        text("Name", "PAN_LarpPictureHost"),
        el("Children", vec![canvas]),
    ]);
    let keys = behaviors(vec![press(HOTKEY, BACK, "IB_BACK", EXIT)]);
    // Hidden until it is opened, as the title's own (`SS_Mission_Options`) says it.
    class("Item", "rage__fwuiSubScreen", vec![filling(), keys, text("Name", PICTURE), no("Visible"), el("Children", vec![host])])
}

// --- Where it goes -----------------------------------------------------------------------------

fn child<'a>(e: &'a mut Element, name: &[u8]) -> Option<&'a mut Element> {
    e.kids.iter_mut().find_map(|k| match k {
        Node::Element(c) if c.name == name => Some(c),
        _ => None,
    })
}

fn named(e: &Element, name: &[u8]) -> bool {
    e.child(b"Name").and_then(Element::text) == Some(name)
}

/// The item called `name` among `e`'s `Children`, by its place there.
fn item(e: &mut Element, name: &[u8]) -> Option<usize> {
    child(e, b"Children")?.kids.iter().position(|k| matches!(k, Node::Element(c) if named(c, name)))
}

/// `list` put before the links an object already has: where two set the same, the title's
/// (the last) is what it starts with.
fn link_first(e: &mut Element, list: Vec<Node>) {
    if let Some(links) = child(e, b"BindingSet").and_then(|b| child(b, b"LinkRequests")) {
        links.kids.splice(0..0, list);
        return;
    }
    // None yet: after the layout and the behaviours, as the title orders them.
    let before = |k: &Node| matches!(k, Node::Element(c) if c.name == b"LayoutParams" || c.name == b"BehaviorSet");
    let at = e.kids.iter().rposition(before).map_or(0, |i| i + 1);
    e.kids.insert(at, bindings(list));
}

/// The content grid's rows made ready for the dock; false where they are not [`ROWS`].
fn rows(content: &mut Element) -> bool {
    let Some(rows) = child(content, b"SpecializedLayoutParams").and_then(|s| child(s, b"rows")) else { return false };
    let size = |k: &Node| match k {
        Node::Element(r) => match r.child(b"size") {
            Some(s) if s.kind == 4 => s.value.as_slice().try_into().ok().map(f64::from_le_bytes),
            Some(_) => None,
            None => Some(0.0),
        },
        Node::Text(_) => None,
    };
    if rows.kids.len() != ROWS.len() || rows.kids.iter().zip(ROWS).any(|(k, want)| size(k) != Some(want)) {
        return false;
    }
    rows.kids[3] = el("Item", vec![number("size", ROW_3), text("type", "SIZING_TYPE_PIXEL")]);
    rows.kids[5] = el("Item", vec![text("type", "SIZING_TYPE_AUTO")]);
    true
}

/// The child of `e` named as `with` is, made `with`.
fn replace(e: &mut Element, with: Node) -> Option<()> {
    let Node::Element(with) = with else { return None };
    let at = child(e, &with.name)?;
    *at = with;
    Some(())
}

/// The name under the grid: the title's while one of its apps is picked, ours with our icon.
fn name(content: &mut Element) -> Option<()> {
    let at = item(content, APP_NAME)?;
    let list = child(content, b"Children")?;
    let Node::Element(theirs) = &mut list.kids[at] else { return None };
    let mut ours = theirs.clone();
    for k in &mut child(theirs, b"Children")?.kids {
        if let Node::Element(e) = k {
            link_first(e, vec![follows("Visible", FOCUSED, true)]);
        }
    }
    replace(&mut ours, text("Name", "GRD_LarpName"))?;
    replace(&mut ours, bindings(vec![follows("Visible", FOCUSED, false)]))?;
    for k in &mut child(&mut ours, b"Children")?.kids {
        if let Node::Element(e) = k
            && named(e, b"TXT_AppName")
        {
            e.kids.retain(|k| !matches!(k, Node::Element(c) if c.name == b"BindingSet" || c.name == b"Text"));
            e.kids.push(text("Text", NAME_KEY));
        }
    }
    list.kids.insert(at + 1, Node::Element(ours));
    Some(())
}

fn put_in(screen: &mut Element) -> Option<()> {
    if !named(screen, SCREEN) {
        return None;
    }
    let at = item(screen, CONTENT)?;
    let list = child(screen, b"Children")?;
    let Node::Element(content) = &mut list.kids[at] else { return None };
    if !rows(content) {
        return None;
    }
    let apps = item(content, APPS)?;
    child(content, b"Children")?.kids.insert(apps + 1, dock());
    name(content)?;
    list.kids.push(picture());
    // The screen's own keys: select starts the app last picked, the rest belong to the apps.
    let off = |key: &str, path: &str| follows(&format!("BehaviorSet.Behaviors.{key}.Enabled"), path, true);
    link_first(screen, vec![off("select", FOCUSED), off("back", OPEN), off("suggestions", OPEN), off("ChangePage", OPEN)]);
    Some(())
}

fn screen(doc: &mut rbf::Doc) -> Option<&mut Element> {
    doc.kids.iter_mut().find_map(|k| match k {
        Node::Element(e) if e.name == b"UIScreen" => Some(e),
        _ => None,
    })
}

/// Whether the file is the home screen itself: other screens of the phone name it too.
pub fn is_home(bytes: &[u8]) -> bool {
    bytes.windows(SCREEN.len()).any(|w| w == SCREEN)
        && rbf::parse(bytes).is_some_and(|mut doc| screen(&mut doc).is_some_and(|e| named(e, SCREEN)))
}

/// The phone's home screen `bytes` with our icon in it; `None` for any other file, or a home
/// screen not as expected.
pub fn edit(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"RBF0") {
        return None;
    }
    let mut doc = rbf::parse(bytes)?;
    let screen = screen(&mut doc)?;
    put_in(screen)?;
    rbf::write(&doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbf::Doc;

    /// A home screen of the same build as the title's, with what [`edit`] looks at.
    fn home(row_5: f64) -> Vec<u8> {
        let rows = ROWS
            .iter()
            .enumerate()
            .map(|(i, &s)| el("Item", if s == 0.0 { vec![] } else { vec![number("size", if i == 5 { row_5 } else { s })] }))
            .collect();
        let label = vec![
            filling(),
            bindings(vec![follows("Text", "UiHomeScreenApp._appHomeScreenFocusedAppLabel", false)]),
            text("Name", "TXT_AppName"),
        ];
        let ground = vec![filling(), text("Name", "RECT_AppNameBG")];
        let app_name = vec![
            filling(),
            bindings(vec![follows("Visible", "UiHomeScreenApp._showAppName", false)]),
            text("Name", "GRD_AppName"),
            el("Children", vec![class("Item", "UIRectangle", ground), class("Item", "UIText", label)]),
        ];
        let apps = class("Item", "rage__fwuiWrapPanel", vec![text("Name", "WPAN_AppList")]);
        let content = vec![
            class("SpecializedLayoutParams", "rage__GridParams", vec![el("rows", rows)]),
            text("Name", "GRD_HomeScreenContent"),
            el("Children", vec![apps, class("Item", "rage__fwuiGrid", app_name)]),
        ];
        let screen = vec![
            bindings(vec![follows("BehaviorSet.Behaviors.back.Enabled", "UiHomeScreenApp._enableInputs", false)]),
            text("Name", "SCRN_HomeScreen"),
            el("Children", vec![class("Item", "rage__fwuiGrid", content)]),
        ];
        rbf::write(&Doc { version: Some(1), kids: vec![el("UIScreen", screen)] }).unwrap()
    }

    fn all<'a>(kids: &'a [Node], out: &mut Vec<&'a Element>) {
        for k in kids {
            if let Node::Element(e) = k {
                out.push(e);
                all(&e.kids, out);
            }
        }
    }

    fn check(out: &[u8]) {
        let doc = rbf::parse(out).unwrap();
        let mut found = Vec::new();
        all(&doc.kids, &mut found);
        let one = |name: &str| {
            let n: Vec<&Element> = found.iter().copied().filter(|e| named(e, name.as_bytes())).collect();
            assert_eq!(n.len(), 1, "{name}");
            n[0]
        };
        // The icon opens the sub-screen there is, and the sub-screen's keys leave it.
        let links = |e: &Element| {
            let mut v = Vec::new();
            all(&e.kids, &mut v);
            v.iter().filter(|e| e.name == b"SubscreenLink").map(|e| e.text().unwrap().to_vec()).collect::<Vec<_>>()
        };
        assert_eq!(links(one("PAN_LarpBrowser")), [PICTURE.as_bytes()]);
        assert_eq!(links(one(PICTURE)), [EXIT.as_bytes(), EXIT.as_bytes()]);
        // The dock is right after the apps, our name right after the title's.
        let content = one("GRD_HomeScreenContent").child(b"Children").unwrap();
        let at = |name: &str| content.kids.iter().position(|k| matches!(k, Node::Element(e) if named(e, name.as_bytes()))).unwrap();
        assert_eq!(at("PAN_LarpDock"), at("WPAN_AppList") + 1);
        assert_eq!(at("GRD_LarpName"), at("GRD_AppName") + 1);
        // Its row and column are whole numbers: the title reads no other there.
        let place = one("PAN_LarpDock").child(b"DependencyLayoutParams").unwrap();
        for (name, want) in [(b"row".as_slice(), 5i64), (b"column", 1)] {
            let n = place.child(name).unwrap();
            assert_eq!((n.kind, n.value.as_slice()), (1, want.to_le_bytes().as_slice()));
        }
        // The path the bindings name leads to the icon.
        let mut e: &Element = found.iter().copied().find(|e| e.name == b"UIScreen").unwrap();
        for part in FOCUSED.strip_prefix("@.SCRN_HomeScreen.").unwrap().split('.').take(6) {
            e = e.child(part.as_bytes()).unwrap_or_else(|| {
                e.kids
                    .iter()
                    .find_map(|k| match k {
                        Node::Element(c) if named(c, part.as_bytes()) => Some(c),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{part}"))
            });
        }
        assert!(named(e, b"PAN_LarpBrowser"));
        // Ours come before the title's links to the screen's keys.
        let screen = found.iter().copied().find(|e| e.name == b"UIScreen").unwrap();
        let Node::Element(first) = &screen.child(b"BindingSet").unwrap().child(b"LinkRequests").unwrap().kids[0] else { panic!() };
        assert_eq!(first.child(b"MemberPath").unwrap().child(b"Path").unwrap().text(), Some(&b"BehaviorSet.Behaviors.select.Enabled"[..]));
    }

    #[test]
    fn the_home_screen_takes_our_icon_its_name_and_the_picture() {
        check(&edit(&home(84.0)).unwrap());
    }

    #[test]
    fn a_home_screen_not_as_expected_is_left_alone() {
        assert_eq!(edit(&home(90.0)), None);
        assert_eq!(edit(b"RBF0"), None);
        assert!(is_home(&home(84.0)) && !is_home(b"RBF0"));
        // One that only names the home screen.
        let other = rbf::write(&Doc { version: Some(1), kids: vec![el("UIScreen", vec![text("Name", "X"), text("Path", "SCRN_HomeScreen")])] });
        assert!(!is_home(&other.unwrap()));
    }

    #[test]
    fn drawings_use_only_what_the_title_s_own_paths_do() {
        for data in [GLOBE, MERIDIAN, TRUNK, FRONDS] {
            assert!(data.len() <= 1005 && data.starts_with('M') && data.ends_with('Z'));
            assert!(data.chars().all(|c| "MHVCZ 0123456789".contains(c)), "{data}");
            for part in data.split('C').skip(1) {
                let numbers = part.split(['M', 'H', 'V', 'Z']).next().unwrap().split_whitespace().count();
                assert_eq!(numbers, 6, "{part}");
            }
        }
    }

    /// The title's own home screen, captured by `crate::filelog` (`LARP_PHONE_LAYOUT` names it;
    /// game data, so never in the repository); the result goes to `LARP_PHONE_LAYOUT_OUT`.
    #[test]
    #[ignore = "needs a captured home screen"]
    fn the_title_s_home_screen_takes_our_icon() {
        let bytes = std::fs::read(std::env::var_os("LARP_PHONE_LAYOUT").expect("LARP_PHONE_LAYOUT")).unwrap();
        let out = edit(&bytes).unwrap();
        assert_eq!(out.len().to_string().len(), bytes.len().to_string().len(), "a path of the same length");
        check(&out);
        if let Some(o) = std::env::var_os("LARP_PHONE_LAYOUT_OUT") {
            std::fs::write(o, &out).unwrap();
        }
    }
}
