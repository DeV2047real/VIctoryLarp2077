//! [nvfix] Our icons on the home screen of the title's phone, Browser and Spotify, and the
//! screens they open.
//!
//! The home screen is the UI screen `SCRN_HomeScreen`, a binary layout ([`crate::rbf`]) the
//! title opens from memory as it does the pause menu's, so `crate::pauselayout::swap` hands the
//! title our changed copy in the same way. The grid of apps is filled by the title's script, so
//! our icons cannot be among them: they stand in a row of their own under the grid (a dock), which
//! the title's own focus handling should reach with down. What [`edit`] puts in:
//!
//! * the dock with the icons ([`dock`]), and their names where the title shows an app's;
//! * for each a sub-screen ([`subscreen`]) its select opens and back closes, as the pause menu's
//!   Game row does with its own. While one is open the home screen's back, reminders and page
//!   keys are off, so back closes the sub-screen and not the phone, and the apps are hidden (the
//!   title draws them over everything else of the screen).
//!
//! The sub-screens show one of the title's textures ([`PICTURE`]), which the runner's browser
//! (`crate::browser`) puts its own picture over while it is open.

use crate::rbf::{self, Attr, Element, Node};

/// The screen's name, looked for before the file is read in full.
pub const SCREEN: &[u8] = b"SCRN_HomeScreen";
/// One of our apps.
pub struct App {
    /// What its objects are called after.
    id: &'static str,
    /// Its texts' keys (`crate::pausemenu::text` answers their hashes): its name, and the line its
    /// screen shows until there is a picture.
    pub name_key: &'static str,
    pub opening_key: &'static str,
}
pub const BROWSER: App = App { id: "LarpBrowser", name_key: "LARP_PHONE_BROWSER", opening_key: "LARP_PHONE_OPENING" };
pub const SPOTIFY: App = App { id: "LarpSpotify", name_key: "LARP_PHONE_SPOTIFY", opening_key: "LARP_PHONE_OPENING_SPOTIFY" };
/// The title's texture the browser's picture goes over (`larp_gpu::live`): the phone's flow keeps
/// it loaded, and the only place of the home screen that shows it, the status bar with headphones
/// on, is under the sub-screen while one is open.
pub const PICTURE: &str = "NOTIFICATION_HEADPHONES";

const CONTENT: &[u8] = b"GRD_HomeScreenContent";
const APPS: &[u8] = b"WPAN_AppList";
const APP_NAME: &[u8] = b"GRD_AppName";

impl App {
    fn subscreen(&self) -> String {
        format!("SS_{}", self.id)
    }

    /// The path to whether its icon has the focus, from anywhere in the screen.
    fn focused(&self) -> String {
        format!(
            "@.SCRN_HomeScreen.Children.GRD_HomeScreenContent.Children.PAN_LarpDock.Children.PAN_{}.\
             BehaviorSet.Behaviors.focusable.Focused",
            self.id
        )
    }
}
/// Whether a sub-screen is open (the title's weapon wheel asks this of its own screen).
const OPEN: &str = "@.SCRN_HomeScreen.HasAnySubscreenActive";

/// The home screen's rows as the title has them, by their fixed height (0: none given). The
/// apps are in row 4; rows 3 and 5 are only space, and the dock goes in row 5.
const ROWS: [f64; 10] = [0.0, 32.0, 0.0, 84.0, 0.0, 84.0, 0.0, 64.0, 32.0, 64.0];
/// What row 3 becomes, so that four rows of apps still fit above the dock.
const ROW_3: f64 = 40.0;

/// The phone's screen.
pub const W: f64 = 864.0;
pub const H: f64 = 1536.0;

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
/// Spotify's three waves, from the user's own drawing of its logo (its disc fills the box).
const WAVES: [&str; 3] = [
    "M63 34C66 35 71 35 73 35C74 36 75 36 76 36C86 37 97 41 106 46C110 48 111 51 110 54C109 57 105 58 102 57C99 56 95 54 94 53C94 53 93 53 93 53C91 52 85 50 82 49C81 49 81 49 80 49C79 48 76 48 73 47C59 45 41 46 29 49C27 50 27 50 25 50C20 49 18 42 23 39C25 37 36 35 46 34C49 34 60 34 63 34Z",
    "M58 56C67 57 75 58 83 61C92 64 100 68 101 70C103 75 98 79 93 76C92 75 87 73 85 72C75 68 64 66 53 66C45 66 39 67 31 69C29 69 28 69 27 69C23 67 23 61 28 60C35 57 48 56 58 56Z",
    "M60 77C61 77 63 77 64 77C71 78 79 80 86 83C88 84 92 87 92 87C95 90 93 95 89 94C88 94 87 93 86 93C78 88 70 86 60 85C56 84 47 85 44 85C44 85 43 85 42 85C40 86 37 86 35 86C35 87 34 87 33 87C29 88 27 86 27 83C27 81 28 80 31 79C40 77 53 76 60 77Z",
];
/// The dock's width (the content's 800 less its margins), and from one app's left side to the next.
const DOCK: f64 = 672.0;
const PITCH: f64 = 144.0 + 32.0;

/// An app's icon: round as the title's are (144, its picture 8 in). What takes the focus and
/// opens the app is `width` wide.
fn icon(app: &App, width: f64, picture: Vec<Node>) -> Node {
    // The icon's ground is #262626, for which the title names no colour: white at 15 hundredths
    // on black (38 of 255).
    let Node::Element(mut tint) = circle("CIRC_Icon_Tint", placed(8.0, 8.0, 128.0, 128.0), "COLOR_PURE_WHITE") else {
        unreachable!("an element");
    };
    tint.kids.push(whole("Alpha", 15));
    let highlight = class(
        "Item",
        "UIRectangle",
        vec![
            placed(0.0, 0.0, 144.0, 144.0),
            bindings(vec![follows("Visible", "^.^.BehaviorSet.Behaviors.focusable.Focused", false)]),
            text("Style", "APP_TILE_FOCUSED"),
            text("Name", "CIRC_App_Highlight"),
            corners(TILE_RADIUS),
        ],
    );
    let mut drawn = vec![highlight, circle("CIRC_Icon", placed(8.0, 8.0, 128.0, 128.0), "COLOR_BLACK"), Node::Element(tint)];
    drawn.extend(picture);
    panel(vec![
        layout(&[("width", width), ("height", 144.0)], "HALIGN_LEFT", "VALIGN_TOP"),
        behaviors(vec![focusable(), press(SELECT, ACCEPT, "IB_SELECT", &app.subscreen()), sprite()]),
        text("Name", &format!("PAN_{}", app.id)),
        el("Children", drawn),
    ])
}

/// Our icons' row, in the columns of the apps above. The last takes the rest of the row, as the
/// title's own widget above the apps does, so that down reaches the dock from any column of them.
fn dock() -> Node {
    let globe = |name: &str, data: &str| path(name, placed(30.0, 30.0, 84.0, 84.0), "COLOR_WHITE", data);
    let browser = vec![
        globe("PATH_Globe", GLOBE),
        globe("PATH_Meridian", MERIDIAN),
        rectangle("RECT_Equator", placed(37.0, 69.5, 70.0, 5.0), "COLOR_WHITE"),
    ];
    // (The green of the wallet beside the player's money.)
    let mut spotify = vec![circle("CIRC_Spotify", placed(26.0, 26.0, 92.0, 92.0), "COLOR_CURRENCY_POCKET")];
    spotify.extend(WAVES.iter().enumerate().map(|(i, data)| {
        path(&format!("PATH_Wave{}", i + 1), placed(26.0, 26.0, 92.0, 92.0), "COLOR_BLACK", data)
    }));
    let margins = [("leftMargin", 64.0), ("topMargin", 32.0), ("rightMargin", 64.0), ("bottomMargin", 8.0)];
    class(
        "Item",
        "rage__fwuiStackPanel",
        vec![
            layout(&margins, "HALIGN_STRETCH", "VALIGN_TOP"),
            navigable(),
            class("SpecializedLayoutParams", "rage__StackPanelParams", vec![text("orientation", "PANEL_ORIENT_HORIZONTAL")]),
            class("DependencyLayoutParams", "rage__GridChildParams", vec![whole("row", 5), whole("column", 1)]),
            text("Name", "PAN_LarpDock"),
            el("Children", vec![icon(&BROWSER, PITCH, browser), icon(&SPOTIFY, DOCK - PITCH, spotify)]),
        ],
    )
}

/// The sub-screen an icon of ours opens: the browser's picture over the whole of the phone, and
/// under it, until the first one comes, a line of text. The text is also how `crate::pausemenu`
/// knows the focus is here, so which app is open.
fn subscreen(app: &App) -> Node {
    let shown = || bindings(vec![follows("Visible", "^.^.BehaviorSet.Behaviors.focusable.Focused", false)]);
    let live = class("Item", "UIImage", vec![filling(), shown(), stretch(), text("Name", &format!("IMG_{}", app.id)), text("TiledTextureId", PICTURE)]);
    let drawn = vec![
        rectangle("RECT_Ground", filling(), "COLOR_BLACK"),
        words("TXT_Opening", layout(&[], "HALIGN_CENTER", "VALIGN_CENTER"), "PHONE_APP_NAME", app.opening_key),
        live,
    ];
    // Select is the browser's (the runner takes the press, `crate::browser`). With no link and no
    // hint it does nothing here, and is not left for the apps under this.
    let select = class(
        "Item",
        SELECT,
        vec![text("Name", "selectable"), text("Flags", "OP_TRIGGER_FLAGS_ON_SELECT"), no("HintVisible"), text("Message", ACCEPT)],
    );
    let canvas = panel(vec![
        filling(),
        behaviors(vec![focusable(), select, sprite()]),
        text("Name", "PAN_LarpPage"),
        el("Children", drawn),
    ]);
    let host = panel(vec![
        layout(&[("width", W), ("height", H)], "HALIGN_LEFT", "VALIGN_TOP"),
        navigable(),
        text("Name", "PAN_LarpPageHost"),
        el("Children", vec![canvas]),
    ]);
    let keys = behaviors(vec![press(HOTKEY, BACK, "IB_BACK", EXIT)]);
    // Hidden until it is opened, as the title's own (`SS_Mission_Options`) says it.
    class("Item", "rage__fwuiSubScreen", vec![filling(), keys, text("Name", &app.subscreen()), no("Visible"), el("Children", vec![host])])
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

/// The name under the grid: the title's while one of its apps is picked, ours with our icons.
fn names(content: &mut Element) -> Option<()> {
    let at = item(content, APP_NAME)?;
    let list = child(content, b"Children")?;
    let Node::Element(theirs) = &mut list.kids[at] else { return None };
    let ours = [name(theirs, &BROWSER)?, name(theirs, &SPOTIFY)?];
    for k in &mut child(theirs, b"Children")?.kids {
        if let Node::Element(e) = k {
            link_first(e, vec![follows("Visible", &BROWSER.focused(), true)]);
        }
    }
    // Two links to one member would leave it as the last to change says. So the second is a
    // panel's around the title's, in its cell: either hides the name.
    let cell = theirs.kids.iter().find(|k| matches!(k, Node::Element(e) if e.name == b"DependencyLayoutParams"))?.clone();
    let theirs = std::mem::replace(&mut list.kids[at], Node::Text(Vec::new()));
    list.kids[at] = panel(vec![
        layout(&[], "HALIGN_CENTER", "VALIGN_CENTER"),
        bindings(vec![follows("Visible", &SPOTIFY.focused(), true)]),
        cell,
        text("Name", "PAN_LarpTheirName"),
        el("Children", vec![theirs]),
    ]);
    list.kids.splice(at + 1..at + 1, ours);
    Some(())
}

/// The title's name object `theirs` made into `app`'s.
fn name(theirs: &Element, app: &App) -> Option<Node> {
    let mut ours = theirs.clone();
    replace(&mut ours, text("Name", &format!("GRD_{}Name", app.id)))?;
    replace(&mut ours, bindings(vec![follows("Visible", &app.focused(), false)]))?;
    for k in &mut child(&mut ours, b"Children")?.kids {
        if let Node::Element(e) = k
            && named(e, b"TXT_AppName")
        {
            e.kids.retain(|k| !matches!(k, Node::Element(c) if c.name == b"BindingSet" || c.name == b"Text"));
            e.kids.push(text("Text", app.name_key));
        }
    }
    Some(Node::Element(ours))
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
    let objects = child(content, b"Children")?;
    if let Some(Node::Element(apps)) = objects.kids.get_mut(apps) {
        link_first(apps, vec![follows("Visible", OPEN, true)]);
    }
    objects.kids.insert(apps + 1, dock());
    names(content)?;
    list.kids.extend([subscreen(&BROWSER), subscreen(&SPOTIFY)]);
    // The screen's own keys: select starts the app last picked, the rest belong to the apps.
    // (Both icons say it of select: from one of them straight to the other, the last to change
    // holds. Should that be the one left, our icon's own select still takes the press first.)
    let off = |key: &str, path: &str| follows(&format!("BehaviorSet.Behaviors.{key}.Enabled"), path, true);
    let mut links = Vec::new();
    for app in [&BROWSER, &SPOTIFY] {
        links.push(off("select", &app.focused()));
        // (Its prompt too, which else stands greyed out in our icon's own prompt's place.)
        links.push(follows("BehaviorSet.Behaviors.select.HintVisible", &app.focused(), true));
    }
    links.extend([off("back", OPEN), off("suggestions", OPEN), off("ChangePage", OPEN)]);
    link_first(screen, links);
    Some(())
}

fn screen(doc: &mut rbf::Doc) -> Option<&mut Element> {
    doc.kids.iter_mut().find_map(|k| match k {
        Node::Element(e) if e.name == b"UIScreen" => Some(e),
        _ => None,
    })
}

/// Whether the file is the home screen itself: other screens of the phone name it too.
/// The focus frame of an app's tile: the title draws a circle, ours is a square with rounded
/// corners like the icons (Real Florida's iPhone icons, and iOS's own): radius over side as iOS
/// has it (about 0.22), on the frame's 144.
pub const TILE_FOCUS: &[u8] = b"CIRC_App_Highlight";
const TILE_RADIUS: f64 = 32.0;

fn corners(radius: f64) -> Node {
    el("RadiusProperties", vec![number("RadiusX", radius), number("RadiusY", radius)])
}

/// A layout with an app tile's focus frame in it (the tile the title's script fills the home
/// screen's grid with, `phone/app_homescreen/controls/app_tile`), and not the home screen.
pub fn is_tile(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RBF0")
        && bytes.windows(TILE_FOCUS.len()).any(|w| w == TILE_FOCUS)
        && !bytes.windows(SCREEN.len()).any(|w| w == SCREEN)
}

/// Every circle named [`TILE_FOCUS`] in `bytes` made a square with rounded corners; `None` if
/// there is none, or it already has corners.
pub fn round_tiles(bytes: &[u8]) -> Option<Vec<u8>> {
    fn walk(kids: &mut [Node], done: &mut usize, clash: &mut bool) {
        for k in kids {
            let Node::Element(c) = k else { continue };
            if c.kind == 0 && c.name == b"Item" && c.child(b"Name").and_then(Element::text) == Some(TILE_FOCUS) {
                if let Some(t) = c.attrs.iter_mut().find(|a| a.name == b"type") {
                    let nul = t.value.ends_with(b"\0");
                    if t.value.strip_suffix(b"\0").unwrap_or(&t.value) == b"UICircle" {
                        t.value = if nul { b"UIRectangle\0".to_vec() } else { b"UIRectangle".to_vec() };
                        *clash |= c.child(b"RadiusProperties").is_some();
                        if let Node::Element(r) = corners(TILE_RADIUS) {
                            c.kids.push(Node::Element(r));
                        }
                        *done += 1;
                    }
                }
            }
            walk(&mut c.kids, done, clash);
        }
    }
    let mut doc = rbf::parse(bytes)?;
    let (mut done, mut clash) = (0, false);
    walk(&mut doc.kids, &mut done, &mut clash);
    if done == 0 || clash {
        return None;
    }
    rbf::write(&doc)
}

pub fn is_home(bytes: &[u8]) -> bool {
    bytes.windows(SCREEN.len()).any(|w| w == SCREEN)
        && rbf::parse(bytes).is_some_and(|mut doc| screen(&mut doc).is_some_and(|e| named(e, SCREEN)))
}

/// The phone's home screen `bytes` with our icons in it; `None` for any other file, or a home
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

    #[test]
    fn the_tile_focus_circle_becomes_a_rounded_square() {
        let ring = class(
            "Item",
            "UICircle",
            vec![placed(0.0, 0.0, 144.0, 144.0), text("Style", "APP_TILE_FOCUSED"), text("Name", "CIRC_App_Highlight")],
        );
        let icon = circle("CIRC_Icon", placed(8.0, 8.0, 128.0, 128.0), "COLOR_BLACK");
        let tile = class("Item", "rage__fwuiPanel", vec![text("Name", "PAN_AppTile"), el("Children", vec![ring, icon])]);
        let bytes = rbf::write(&Doc { version: None, kids: vec![tile] }).unwrap();
        assert!(is_tile(&bytes));
        let out = round_tiles(&bytes).unwrap();
        let doc = rbf::parse(&out).unwrap();
        let mut found = Vec::new();
        fn walk<'a>(kids: &'a [Node], found: &mut Vec<&'a Element>) {
            for k in kids {
                if let Node::Element(e) = k {
                    if e.name == b"Item" {
                        found.push(e);
                    }
                    walk(&e.kids, found);
                }
            }
        }
        walk(&doc.kids, &mut found);
        let ty = |e: &Element| e.attrs.iter().find(|a| a.name == b"type").map(|a| a.value.clone()).unwrap();
        let ring = found.iter().find(|e| e.child(b"Name").and_then(Element::text) == Some(TILE_FOCUS)).unwrap();
        assert!(ty(ring).starts_with(b"UIRectangle"));
        assert!(ring.child(b"RadiusProperties").is_some());
        let icon = found.iter().find(|e| e.child(b"Name").and_then(Element::text) == Some(&b"CIRC_Icon"[..])).unwrap();
        assert!(ty(icon).starts_with(b"UICircle"));
        // Once is enough: a rounded one is not rounded again.
        assert!(round_tiles(&out).is_none());
    }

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
            class("DependencyLayoutParams", "rage__GridChildParams", vec![whole("row", 6), whole("column", 1)]),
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
        // Each icon opens its sub-screen, and the sub-screen's keys leave it.
        let links = |e: &Element| {
            let mut v = Vec::new();
            all(&e.kids, &mut v);
            v.iter().filter(|e| e.name == b"SubscreenLink").map(|e| e.text().unwrap().to_vec()).collect::<Vec<_>>()
        };
        for app in [&BROWSER, &SPOTIFY] {
            let sub = app.subscreen();
            assert_eq!(links(one(&format!("PAN_{}", app.id))), [sub.as_bytes()]);
            assert_eq!(links(one(&sub)), [EXIT.as_bytes()]);
            // One back prompt there, the title's kind; one text, its own; the browser's picture.
            let mut below = Vec::new();
            all(&one(&sub).kids, &mut below);
            assert_eq!(below.iter().filter(|e| e.name == b"HintText").count(), 1);
            let texts: Vec<_> = below.iter().filter(|e| e.name == b"Text").map(|e| e.text().unwrap()).collect();
            assert_eq!(texts, [app.opening_key.as_bytes()]);
            let image = one(&format!("IMG_{}", app.id));
            assert_eq!(image.child(b"TiledTextureId").and_then(Element::text), Some(PICTURE.as_bytes()));
        }
        // The apps are hidden while it is open.
        let hides = one("WPAN_AppList").child(b"BindingSet").unwrap().child(b"LinkRequests").unwrap();
        let Node::Element(first) = &hides.kids[0] else { panic!() };
        assert_eq!(first.child(b"BindingSetup").unwrap().child(b"Path").unwrap().text(), Some(OPEN.as_bytes()));
        // The dock is right after the apps, our names right after the title's, all in its cell.
        let content = one("GRD_HomeScreenContent").child(b"Children").unwrap();
        let at = |name: &str| content.kids.iter().position(|k| matches!(k, Node::Element(e) if named(e, name.as_bytes()))).unwrap();
        assert_eq!(at("PAN_LarpDock"), at("WPAN_AppList") + 1);
        assert_eq!((at("GRD_LarpBrowserName"), at("GRD_LarpSpotifyName")), (at("PAN_LarpTheirName") + 1, at("PAN_LarpTheirName") + 2));
        assert!(one("PAN_LarpTheirName").child(b"Children").unwrap().kids.iter().any(|k| matches!(k, Node::Element(e) if named(e, APP_NAME))));
        let cell = |name: &str| one(name).child(b"DependencyLayoutParams").unwrap().child(b"row").unwrap().value.clone();
        assert!(["GRD_LarpBrowserName", "GRD_LarpSpotifyName"].iter().all(|n| cell(n) == cell("PAN_LarpTheirName")));
        // Its row and column are whole numbers: the title reads no other there.
        let place = one("PAN_LarpDock").child(b"DependencyLayoutParams").unwrap();
        for (name, want) in [(b"row".as_slice(), 5i64), (b"column", 1)] {
            let n = place.child(name).unwrap();
            assert_eq!((n.kind, n.value.as_slice()), (1, want.to_le_bytes().as_slice()));
        }
        // The paths the bindings name lead to the icons.
        for app in [&BROWSER, &SPOTIFY] {
            let mut e: &Element = found.iter().copied().find(|e| e.name == b"UIScreen").unwrap();
            for part in app.focused().strip_prefix("@.SCRN_HomeScreen.").unwrap().split('.').take(6) {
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
            assert!(named(e, format!("PAN_{}", app.id).as_bytes()));
        }
        // Ours come before the title's links to the screen's keys.
        let screen = found.iter().copied().find(|e| e.name == b"UIScreen").unwrap();
        let Node::Element(first) = &screen.child(b"BindingSet").unwrap().child(b"LinkRequests").unwrap().kids[0] else { panic!() };
        assert_eq!(first.child(b"MemberPath").unwrap().child(b"Path").unwrap().text(), Some(&b"BehaviorSet.Behaviors.select.Enabled"[..]));
    }

    #[test]
    fn the_home_screen_takes_our_icons_their_names_and_screens() {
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
        for data in [GLOBE, MERIDIAN].into_iter().chain(WAVES) {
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
    fn the_title_s_home_screen_takes_our_icons() {
        let bytes = std::fs::read(std::env::var_os("LARP_PHONE_LAYOUT").expect("LARP_PHONE_LAYOUT")).unwrap();
        let out = edit(&bytes).unwrap();
        assert_eq!(out.len().to_string().len(), bytes.len().to_string().len(), "a path of the same length");
        check(&out);
        if let Some(o) = std::env::var_os("LARP_PHONE_LAYOUT_OUT") {
            std::fs::write(o, &out).unwrap();
        }
    }
}
