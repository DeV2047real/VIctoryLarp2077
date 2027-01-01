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
/// A mod's app (`crate::modapp`), there only with an icon of the player's ([`dock_icon`]). Both
/// its texts are the name the mod registers.
pub const MODAPP: App = App { id: "LarpModApp", name_key: "LARP_PHONE_MODAPP", opening_key: "LARP_PHONE_OPENING_MODAPP" };

/// One shape of the mod's app's icon: the title's colour by name, its alpha in hundredths
/// (`None`: whole), and its path in the icon's box of [`BOX`].
pub type Shape = (String, Option<i64>, String);

static MOD_ICON: std::sync::OnceLock<Vec<Shape>> = std::sync::OnceLock::new();

/// The mod's app's icon, before the title reads the home screen: with one, the dock has the app.
pub fn dock_icon(shapes: Vec<Shape>) -> bool {
    !shapes.is_empty() && MOD_ICON.set(shapes).is_ok()
}

/// An icon's shapes from its file: a line each, `COLOR_<name> [alpha] <path>`, the path in the
/// commands M, L, H, V, C and Z only with absolute numbers; `#` starts a comment. An error
/// names the first line that is not so.
pub fn parse_icon(text: &str) -> Result<Vec<Shape>, String> {
    let mut shapes = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || format!("line {}: not `COLOR_<name> [alpha] <path>`", i + 1);
        let (colour, rest) = line.split_once(char::is_whitespace).ok_or_else(bad)?;
        if !colour.starts_with("COLOR_") || !colour.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
            return Err(bad());
        }
        let rest = rest.trim();
        let (alpha, path) = match rest.split_once(char::is_whitespace) {
            Some((a, p)) if a.bytes().all(|b| b.is_ascii_digit()) => (Some(a.parse::<i64>().map_err(|_| bad())?.min(100)), p.trim()),
            _ => (None, rest),
        };
        if !path.starts_with('M') || path.len() > 1000 || !path.bytes().all(|b| b"MLHVCZ0123456789.- ".contains(&b)) {
            return Err(bad());
        }
        shapes.push((colour.to_owned(), alpha, path.to_owned()));
    }
    if shapes.is_empty() { Err("no shapes".into()) } else { Ok(shapes) }
}

/// Whether the dock has the mod's app.
fn has_mod_app() -> bool {
    MOD_ICON.get().is_some()
}

/// Our apps in the dock, from the left.
fn ours() -> Vec<&'static App> {
    if has_mod_app() { vec![&BROWSER, &MODAPP, &SPOTIFY] } else { vec![&BROWSER, &SPOTIFY] }
}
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
/// apps are in row 4, the app's name in row 6 and the page dots in row 8; rows 3, 5, 7 and 9
/// are only space.
const ROWS: [f64; 10] = [0.0, 32.0, 0.0, 84.0, 0.0, 84.0, 0.0, 64.0, 32.0, 64.0];
/// What they become, in the order of an iPhone's home screen: the apps, the page dots (row 5),
/// the name where iOS has its Search pill (row 6), and at the bottom the dock (row 8, 0: as tall
/// as it is). Row 3 is less, so that four rows of apps still fit above all that.
const OUR_ROWS: [(usize, f64); 5] = [(3, 40.0), (5, 32.0), (7, 24.0), (8, 0.0), (9, 24.0)];
const DOTS_ROW: i64 = 5;
const DOCK_ROW: i64 = 8;
const DOTS: &[u8] = b"PAN_PageList";

/// The phone's screen.
pub const W: f64 = 864.0;
pub const H: f64 = 1536.0;

static DOCK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether the phone the player has now gets our dock and app frames (the runner's phone
/// profiles: a phone with files of its own does). Read when the title next opens the screen.
pub fn set_dock(on: bool) {
    DOCK.store(on, std::sync::atomic::Ordering::Release);
}

/// Our dock and app frames go in now ([`on`], and the player's phone takes them).
pub fn wanted() -> bool {
    on() && DOCK.load(std::sync::atomic::Ordering::Acquire)
}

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

/// (The title's own tile has one; our icons are paths.)
#[cfg(test)]
fn circle(name: &str, at: Node, colour: &str) -> Node {
    class("Item", "UICircle", vec![at, text("Name", name), text("Color", colour)])
}

/// A drawing in a box of [`BOX`], as `crate::pauselayout`'s icons are made: the commands M, H,
/// V, C and Z only.
fn path(name: &str, at: Node, colour: &str, data: &str) -> Node {
    sized_path(name, at, colour, data, BOX, BOX)
}

/// [`path`] in a box of `w` by `h`.
fn sized_path(name: &str, at: Node, colour: &str, data: &str, w: f64, h: f64) -> Node {
    let edge = |name: &str, v: f64| Attr { name: name.into(), kind: 4, value: v.to_le_bytes().to_vec() };
    let size = element("ContentSize", 0, Vec::new(), vec![edge("x", w), edge("y", h)], Vec::new());
    class("Item", "UIPath", vec![at, stretch(), text("Name", name), text("Color", colour), text("Data", data), size])
}

fn words(name: &str, at: Node, style: &str, key: &str) -> Node {
    class("Item", "UIText", vec![at, text("Style", style), text("Name", name), text("Text", key)])
}

// --- What is put in ----------------------------------------------------------------------------

/// The side of the drawings' box: the picture's place in an app's tile (144, its picture 8 in).
const BOX: f64 = 128.0;
/// The box an icon of the dock is drawn in. The dock is drawn about an eighth taller than wide
/// beside the tiles (Safari's 128 square was 68 by 76 in play, the tiles' pictures square), so
/// its box is that much wider than tall, and as large as the tiles' pictures on the screen.
const DOCK_ICON_W: f64 = 140.0;
const DOCK_ICON_H: f64 = 124.0;
/// The dock's frame's corners, across and down, so that they are round on the screen.
const DOCK_FRAME_RX: f64 = 32.0;
const DOCK_FRAME_RY: f64 = 28.0;
/// The icons, from the user's SVGs of Safari and Spotify (SVG Repo), in iOS's shape as the Real
/// iPhone's pictures fill the same place: a square with rounded corners, its radius over side as
/// iOS has it (about 0.22, so 29 on 128). Safari's blue goes from light at the top to deep at the
/// bottom: stacked caps of a lighter blue over the disc, as the weapon wheel's ring does its glow
/// (`crate::wheelshapes`), whose paths also have L and decimals; none here is longer than 1,005.
const SAFARI_DISC: &str = "M120 64C120 94.9 94.9 120 64 120C33.1 120 8 94.9 8 64C8 33.1 33.1 8 64 8C94.9 8 120 33.1 120 64Z";
const SAFARI_BANDS: [&str; 10] = [
    "M31.8 18.2C51.1 4.6 76.9 4.6 96.2 18.2Z",
    "M20.8 28.4C31.4 15.5 47.3 8 64 8C80.7 8 96.6 15.5 107.2 28.4Z",
    "M14.1 38.5C23.7 19.8 43 8 64 8C85 8 104.3 19.8 113.9 38.5Z",
    "M10.1 48.7C17 24.6 39 8 64 8C89 8 111 24.6 117.9 48.7Z",
    "M8.2 58.9C10.9 30.1 35 8 64 8C93 8 117.1 30.1 119.8 58.9Z",
    "M8.2 69.1C6.3 48 16.5 27.5 34.5 16.4C52.6 5.2 75.4 5.2 93.5 16.4C111.5 27.5 121.7 48 119.8 69.1Z",
    "M10.1 79.3C3.6 56.4 12.3 32 31.7 18.3C51 4.6 77 4.6 96.3 18.3C115.7 32 124.4 56.4 117.9 79.3Z",
    "M14.1 89.5C2.1 65.9 8.2 37.1 28.7 20.5C49.3 3.8 78.7 3.8 99.3 20.5C119.8 37.1 125.9 65.9 113.9 89.5Z",
    "M20.8 99.6C2 76.8 4.1 43.4 25.7 23.2C47.2 2.9 80.8 2.9 102.3 23.2C123.9 43.4 126 76.8 107.2 99.6Z",
    "M31.8 109.8C11.8 95.8 3.2 70.4 10.6 47.1C18 23.8 39.6 8 64 8C88.4 8 110 23.8 117.4 47.1C124.8 70.4 116.2 95.8 96.2 109.8Z",
];
const SAFARI_TICKS: [&str; 3] = [
    "M63.5 13.5L63.5 21.8L64.5 21.8L64.5 13.5ZM63.5 106L63.5 114.2L64.5 114.2L64.5 106ZM72.3 14.2L70.8 22.3L71.8 22.5L73.2 14.3ZM56.2 105.2L54.8 113.4L55.7 113.6L57.2 105.4ZM80.8 16.4L78 24.1L78.9 24.5L81.7 16.7ZM49.1 103.3L46.3 111L47.2 111.4L50.1 103.6ZM54.8 14.3L56.2 22.5L57.2 22.3L55.7 14.2ZM70.8 105.4L72.3 113.6L73.2 113.4L71.8 105.2ZM46.3 16.7L49.1 24.5L50 24.1L47.2 16.4ZM77.9 103.6L80.7 111.4L81.7 111L78.8 103.3ZM38.4 20.5L42.5 27.7L43.4 27.1L39.2 20ZM84.6 100.6L88.8 107.7L89.6 107.3L85.5 100.1ZM31.2 25.6L36.5 31.9L37.3 31.3L32 24.9ZM90.7 96.4L96 102.8L96.8 102.1L91.5 95.8ZM25.1 31.8L31.4 37.1L32 36.4L25.7 31.1ZM95.9 91.3L102.3 96.6L102.9 95.9L96.6 90.6ZM20.1 39.1L27.2 43.3L27.7 42.4L20.6 38.3ZM100.2 85.4L107.4 89.5L107.9 88.6L100.7 84.5ZM16.5 47.1L24.2 49.9L24.5 49L16.8 46.2ZM103.4 78.7L111.1 81.5L111.4 80.6L103.7 77.8ZM14.3 55.5L22.4 57L22.6 56L14.4 54.6ZM105.4 71.7L113.5 73.1L113.7 72.1L105.6 70.7ZM13.6 64.4L21.9 64.4L21.9 63.4L13.6 63.4Z",
    "M106.1 64.4L114.4 64.4L114.4 63.4L106.1 63.4ZM14.5 73.1L22.6 71.7L22.4 70.7L14.3 72.1ZM105.6 57L113.7 55.6L113.5 54.6L105.4 56.1ZM16.9 81.6L24.6 78.8L24.3 77.8L16.5 80.7ZM103.7 50L111.5 47.1L111.2 46.2L103.4 49ZM20.6 89.5L27.8 85.4L27.3 84.5L20.1 88.6ZM100.8 43.3L107.9 39.1L107.4 38.3L100.3 42.4ZM25.7 96.6L32 91.3L31.4 90.6L25.1 95.9ZM96.5 37.2L102.9 31.9L102.2 31.1L95.9 36.4ZM31.9 102.8L37.2 96.5L36.5 95.9L31.2 102.2ZM91.4 31.9L96.7 25.6L95.9 25L90.6 31.3ZM39.2 107.8L43.4 100.6L42.5 100.1L38.4 107.2ZM85.5 27.6L89.6 20.5L88.8 20L84.6 27.2ZM59.1 13.7L59.5 18.2L60.5 18.2L60.1 13.7ZM67.5 109.6L67.9 114.1L68.9 114.1L68.5 109.6ZM50.5 15.4L51.6 19.7L52.6 19.5L51.4 15.1ZM75.4 108.3L76.6 112.7L77.5 112.4L76.4 108.1ZM42.2 18.5L44.1 22.5L45.1 22.1L43.2 18ZM82.9 105.7L84.8 109.8L85.7 109.3L83.8 105.3ZM34.7 22.9L37.3 26.6L38.1 26L35.5 22.3ZM89.9 101.7L92.5 105.4L93.3 104.9L90.7 101.2ZM28 28.6L31.2 31.8L31.9 31.1L28.7 27.9ZM96.1 96.7L99.3 99.9L100 99.1L96.8 96ZM22.5 35.4L26.2 38L26.7 37.2L23 34.6Z",
    "M101.3 90.7L105 93.2L105.5 92.3L101.9 89.8ZM18.1 43L22.2 44.9L22.6 44L18.6 42.1ZM105.4 83.7L109.4 85.6L109.9 84.7L105.8 82.8ZM15.2 51.3L19.6 52.5L19.8 51.5L15.5 50.3ZM108.2 76.2L112.5 77.4L112.8 76.4L108.4 75.3ZM13.8 60L18.3 60.4L18.4 59.4L13.9 59ZM109.7 68.4L114.2 68.8L114.3 67.8L109.8 67.4ZM13.9 68.8L18.4 68.4L18.3 67.4L13.8 67.8ZM109.8 60.4L114.3 60L114.2 59L109.7 59.4ZM15.5 77.4L19.8 76.2L19.6 75.3L15.2 76.4ZM108.4 52.5L112.8 51.3L112.5 50.3L108.2 51.5ZM18.6 85.6L22.6 83.7L22.2 82.8L18.1 84.7ZM105.8 45L109.9 43.1L109.4 42.2L105.4 44.1ZM23 93.2L26.7 90.6L26.2 89.8L22.5 92.3ZM101.9 37.9L105.5 35.4L105 34.6L101.3 37.1ZM35.5 105.4L38.1 101.7L37.3 101.2L34.7 104.9ZM90.7 26.6L93.3 22.9L92.5 22.3L89.9 26ZM43.2 109.7L45.1 105.6L44.2 105.2L42.2 109.3ZM83.8 22.5L85.8 18.4L84.8 18L82.9 22ZM51.4 112.6L52.6 108.3L51.6 108L50.5 112.4ZM76.4 19.7L77.5 15.3L76.6 15.1L75.4 19.4ZM60.1 114L60.5 109.5L59.5 109.5L59.1 114ZM68.5 18.1L68.9 13.6L67.9 13.6L67.5 18.1Z",
];
const SAFARI_RED: &str = "M102.2 25.5L59.2 59.2L69.2 69.2Z";
const SAFARI_WHITE: &str = "M25.5 102.2L59.2 59.2L69.2 69.2Z";
const SPOTIFY_DISC: &str = "M106.8 64C106.8 87.6 87.6 106.8 64 106.8C40.4 106.8 21.2 87.6 21.2 64C21.2 40.4 40.4 21.2 64 21.2C87.6 21.2 106.8 40.4 106.8 64Z";
const SPOTIFY_WAVES: [&str; 3] = [
    "M90.2 60C89.6 60 89 59.8 88.5 59.5C65 46.3 39.1 54.2 38.9 54.2C37 54.8 35.1 53.7 34.5 51.9C33.9 50 34.9 48.1 36.7 47.4C37.9 47.1 65.7 38.5 91.9 53.3C93.4 54.1 94.1 55.7 93.7 57.3C93.2 58.9 91.8 60 90.2 60Z",
    "M84 72C83.4 72 82.9 71.9 82.5 71.6C63.2 59.8 41.2 66.9 41 67C39.5 67.4 38 66.5 37.5 65.1C37 63.7 37.8 62.1 39.2 61.5C40.2 61.2 63.9 53.4 85.5 66.7C86.6 67.3 87.1 68.7 86.8 69.9C86.4 71.2 85.3 72 84 72Z",
    "M79.5 83.3C79 83.3 78.6 83.2 78.2 83C62.1 73 42.7 79 42.5 79.1C41.2 79.4 39.9 78.7 39.5 77.4C39.1 76.2 39.7 74.8 41 74.4C41.9 74.1 62.8 67.7 80.7 78.8C81.7 79.4 82.1 80.5 81.8 81.6C81.5 82.6 80.5 83.3 79.5 83.3Z",
];
/// Both icons' ground.
const GROUND: &str = "M29 0H99C115 0 128 13 128 29V99C128 115 115 128 99 128H29C13 128 0 115 0 99V29C0 13 13 0 29 0Z";
/// Each cap's alpha (hundredths).
const BAND_ALPHA: i64 = 12;

/// `node` drawn at `alpha` hundredths.
fn faint(node: Node, alpha: i64) -> Node {
    let Node::Element(mut e) = node else { unreachable!("an element") };
    e.kids.push(whole("Alpha", alpha));
    Node::Element(e)
}

/// The dock, as an iPhone's: a band with rounded corners the width of the content (800, the
/// screen's 864 less the grid's sides), half again as tall as an icon (128) and its corners about
/// three eighths of that, as iOS has them. The icons are centred in it, as iOS sets a dock of two,
/// an iOS gap (0.42 of an icon) apart.
const DOCK_W: f64 = 800.0;
const DOCK_H: f64 = 192.0;
const DOCK_RADIUS: f64 = 72.0;
const ICON_GAP: f64 = 54.0;
/// The dock's band: black at [`DOCK_ALPHA`] hundredths over the wallpaper, and a rim of white at
/// [`RIM_ALPHA`] (iOS's glass is lighter at its edge).
const DOCK_ALPHA: i64 = 40;
const RIM_ALPHA: i64 = 25;
const RIM: f64 = 2.0;
/// The focus frame as the Real iPhone's tiles have it: 2 wider than the picture on each side,
/// as tall, white, 5 thick, corners of 36.
const FRAME_RADIUS: f64 = 36.0;
const FRAME: f64 = 5.0;

/// A solid colour, at `alpha` hundredths (`None`: the colour's own).
fn solid(colour: Option<&str>, alpha: Option<i64>) -> Node {
    let mut kids = Vec::new();
    if let Some(c) = colour {
        kids.push(text("Color", c));
    }
    if let Some(a) = alpha {
        kids.push(whole("Alpha", a));
    }
    class("FillParameters", "rage__fwuiSolidColorParameters", kids)
}

/// A rectangle's outline only: `thick`, of `colour`, its corners of `radius`.
fn outline(name: &str, at: Node, colour: &str, alpha: Option<i64>, thick: f64, radius: f64, extra: Vec<Node>) -> Node {
    let mut kids = vec![at];
    kids.extend(extra);
    kids.extend([
        text("Name", name),
        el("StrokeProperties", vec![solid(Some(colour), alpha), number("Thickness", thick)]),
        el("FillProperties", vec![solid(None, Some(0))]),
        corners(radius),
    ]);
    class("Item", "UIRectangle", kids)
}

/// A rounded square's path data, `w` by `h` with corners of `r`, in whole numbers.
fn rounded(w: f64, h: f64, r: f64) -> String {
    let k = (r * (1.0 - 0.5523)).round();
    format!(
        "M{r} 0H{a}C{b} 0 {w} {k} {w} {r}V{c}C{w} {d} {b} {h} {a} {h}H{r}C{k} {h} 0 {d} 0 {c}V{r}C0 {k} {k} 0 {r} 0Z",
        a = w - r,
        b = w - k,
        c = h - r,
        d = h - k,
    )
}

/// The dock's band, in the dock's cell under it.
fn dock_band() -> Node {
    let cell = class("DependencyLayoutParams", "rage__GridChildParams", vec![whole("row", DOCK_ROW), whole("column", 1)]);
    let fill = faint(
        sized_path("PATH_DockBand", placed(0.0, 0.0, DOCK_W, DOCK_H), "COLOR_BLACK", &rounded(DOCK_W, DOCK_H, DOCK_RADIUS), DOCK_W, DOCK_H),
        DOCK_ALPHA,
    );
    let rim = outline("RECT_DockRim", placed(0.0, 0.0, DOCK_W, DOCK_H), "COLOR_PURE_WHITE", Some(RIM_ALPHA), RIM, DOCK_RADIUS, Vec::new());
    panel(vec![
        layout(&[("width", DOCK_W), ("height", DOCK_H)], "HALIGN_CENTER", "VALIGN_TOP"),
        cell,
        text("Name", "PAN_LarpDockBand"),
        el("Children", vec![fill, rim]),
    ])
}

/// An app's icon: `picture` (drawn in a box of [`BOX`], put in one of [`DOCK_ICON_W`] by
/// [`DOCK_ICON_H`]) at `x` of a part of the dock `width` wide,
/// which is what takes the focus and opens the app.
fn icon(app: &App, width: f64, x: f64, picture: Vec<Node>) -> Node {
    let top = (DOCK_H - DOCK_ICON_H) / 2.0;
    let frame = outline(
        "CIRC_App_Highlight",
        placed(x - 2.0, top - 2.0, DOCK_ICON_W + 4.0, DOCK_ICON_H + 4.0),
        "COLOR_WHITE",
        None,
        FRAME,
        FRAME_RADIUS,
        vec![bindings(vec![follows("Visible", "^.^.BehaviorSet.Behaviors.focusable.Focused", false)])],
    );
    let frame = oval_corners(frame, DOCK_FRAME_RX, DOCK_FRAME_RY);
    let mut drawn = vec![frame];
    drawn.extend(picture.into_iter().map(|p| shifted(p, x, top)));
    panel(vec![
        layout(&[("width", width), ("height", DOCK_H)], "HALIGN_LEFT", "VALIGN_TOP"),
        behaviors(vec![focusable(), press(SELECT, ACCEPT, "IB_SELECT", &app.subscreen()), sprite()]),
        text("Name", &format!("PAN_{}", app.id)),
        el("Children", drawn),
    ])
}

/// `node`'s corners made `rx` across and `ry` down.
fn oval_corners(node: Node, rx: f64, ry: f64) -> Node {
    let Node::Element(mut e) = node else { return node };
    if let Some(r) = child(&mut e, b"RadiusProperties") {
        r.kids = vec![number("RadiusX", rx), number("RadiusY", ry)];
    }
    Node::Element(e)
}

/// A drawing placed in the picture's box, put at `(x, y)` of the icon.
fn shifted(node: Node, x: f64, y: f64) -> Node {
    let Node::Element(mut e) = node else { return node };
    if let Some(l) = child(&mut e, b"LayoutParams") {
        l.kids = match placed(x, y, DOCK_ICON_W, DOCK_ICON_H) {
            Node::Element(p) => p.kids,
            Node::Text(_) => unreachable!("an element"),
        };
    }
    Node::Element(e)
}

/// Our icons' row, in the dock. Each takes half of it, so that down reaches the dock from any
/// column of the apps, and its picture is at the middle's side.
fn dock() -> Node {
    let draw = |name: &str, colour: &str, data: &str| {
        path(name, placed(0.0, 0.0, BOX, BOX), colour, data)
    };
    let mut browser = vec![
        draw("PATH_Ground", "COLOR_PURE_WHITE", GROUND),
        draw("PATH_Dial", "COLOR_PHONE_OS_BLUE", SAFARI_DISC),
    ];
    browser.extend(SAFARI_BANDS.iter().enumerate().map(|(i, d)| {
        faint(draw(&format!("PATH_Light{}", i + 1), "COLOR_BLUE_LIGHT", d), BAND_ALPHA)
    }));
    browser.extend(SAFARI_TICKS.iter().enumerate().map(|(i, d)| {
        draw(&format!("PATH_Ticks{}", i + 1), "COLOR_PURE_WHITE", d)
    }));
    browser.push(draw("PATH_NeedleNorth", "COLOR_RED", SAFARI_RED));
    browser.push(draw("PATH_NeedleSouth", "COLOR_PURE_WHITE", SAFARI_WHITE));
    // (The green of the wallet beside the player's money.)
    let mut spotify = vec![
        draw("PATH_Ground", "COLOR_BLACK", GROUND),
        draw("PATH_Disc", "COLOR_CURRENCY_POCKET", SPOTIFY_DISC),
    ];
    spotify.extend(SPOTIFY_WAVES.iter().enumerate().map(|(i, d)| {
        draw(&format!("PATH_Wave{}", i + 1), "COLOR_BLACK", d)
    }));
    let icons = match MOD_ICON.get() {
        None => {
            let half = DOCK_W / 2.0;
            vec![
                icon(&BROWSER, half, half - ICON_GAP / 2.0 - DOCK_ICON_W, browser),
                icon(&SPOTIFY, DOCK_W - half, ICON_GAP / 2.0, spotify),
            ]
        }
        Some(shapes) => {
            // Three (Safari, the mod's app, Spotify), the middle one centred and the others an
            // iOS gap from it; each takes the dock up to halfway to the next icon.
            let middle = (DOCK_W - DOCK_ICON_W) / 2.0;
            let lefts = [middle - ICON_GAP - DOCK_ICON_W, middle, middle + DOCK_ICON_W + ICON_GAP];
            let cut = |a: f64| a + DOCK_ICON_W + ICON_GAP / 2.0;
            let edges = [0.0, cut(lefts[0]), cut(lefts[1]), DOCK_W];
            let modapp = shapes
                .iter()
                .enumerate()
                .map(|(i, (colour, alpha, data))| {
                    let shape = draw(&format!("PATH_Mod{}", i + 1), colour, data);
                    match alpha {
                        Some(a) => faint(shape, *a),
                        None => shape,
                    }
                })
                .collect();
            [(&BROWSER, browser), (&MODAPP, modapp), (&SPOTIFY, spotify)]
                .into_iter()
                .enumerate()
                .map(|(i, (app, picture))| icon(app, edges[i + 1] - edges[i], lefts[i] - edges[i], picture))
                .collect()
        }
    };
    class(
        "Item",
        "rage__fwuiStackPanel",
        vec![
            layout(&[("width", DOCK_W), ("height", DOCK_H)], "HALIGN_CENTER", "VALIGN_TOP"),
            navigable(),
            class("SpecializedLayoutParams", "rage__StackPanelParams", vec![text("orientation", "PANEL_ORIENT_HORIZONTAL")]),
            class("DependencyLayoutParams", "rage__GridChildParams", vec![whole("row", DOCK_ROW), whole("column", 1)]),
            text("Name", "PAN_LarpDock"),
            el("Children", icons),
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
    for (row, size) in OUR_ROWS {
        rows.kids[row] = if size == 0.0 {
            el("Item", vec![text("type", "SIZING_TYPE_AUTO")])
        } else {
            el("Item", vec![number("size", size), text("type", "SIZING_TYPE_PIXEL")])
        };
    }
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
    let apps = ours();
    let names = apps.iter().map(|app| name(theirs, app)).collect::<Option<Vec<_>>>()?;
    for k in &mut child(theirs, b"Children")?.kids {
        if let Node::Element(e) = k {
            link_first(e, vec![follows("Visible", &BROWSER.focused(), true)]);
        }
    }
    // Two links to one member would leave it as the last to change says. So each other app's is
    // a panel's around the title's, in its cell: any of them hides the name.
    let cell = theirs.kids.iter().find(|k| matches!(k, Node::Element(e) if e.name == b"DependencyLayoutParams"))?.clone();
    let mut theirs = std::mem::replace(&mut list.kids[at], Node::Text(Vec::new()));
    for (i, app) in apps.iter().enumerate().skip(1) {
        let name = if i == 1 { "PAN_LarpTheirName".to_owned() } else { format!("PAN_LarpTheirName{i}") };
        theirs = panel(vec![
            layout(&[], "HALIGN_CENTER", "VALIGN_CENTER"),
            bindings(vec![follows("Visible", &app.focused(), true)]),
            cell.clone(),
            text("Name", &name),
            el("Children", vec![theirs]),
        ]);
    }
    list.kids[at] = theirs;
    list.kids.splice(at + 1..at + 1, names);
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
    objects.kids.splice(apps + 1..apps + 1, [dock_band(), dock()]);
    // The page dots under the apps, as iOS has them (not every home screen has them).
    if let Some(dots) = item(content, DOTS)
        && let Some(Node::Element(dots)) = child(content, b"Children")?.kids.get_mut(dots)
        && let Some(cell) = child(dots, b"DependencyLayoutParams")
        && let Some(row) = child(cell, b"row")
    {
        *row = match whole("row", DOTS_ROW) {
            Node::Element(r) => r,
            Node::Text(_) => unreachable!("an element"),
        };
    }
    names(content)?;
    list.kids.extend(ours().into_iter().map(subscreen));
    // The screen's own keys: select starts the app last picked, the rest belong to the apps.
    // (Both icons say it of select: from one of them straight to the other, the last to change
    // holds. Should that be the one left, our icon's own select still takes the press first.)
    let off = |key: &str, path: &str| follows(&format!("BehaviorSet.Behaviors.{key}.Enabled"), path, true);
    let mut links = Vec::new();
    for app in ours() {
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
/// has it (about 0.22), on our frame of 152 across. Its corners are less down than across, as
/// the frame is ([`OUR_FRAME`]), so that they are round on the screen.
pub const TILE_FOCUS: &[u8] = b"CIRC_App_Highlight";
const TILE_RADIUS_X: f64 = 34.0;
const TILE_RADIUS_Y: f64 = 31.0;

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

/// The tile's picture, and how its margins are in the Real iPhone's tile: 8 in from the tile's
/// 144 on every side, with the frame 2 in from the sides and 8 from the top and bottom.
const TILE_PICTURE: &[u8] = b"IMG_App_Icon";
const THEIR_PICTURE: [f64; 4] = [8.0, 8.0, 8.0, 8.0];
const THEIR_FRAME: [f64; 4] = [2.0, 8.0, 2.0, 8.0];
/// The picture's texture (the Real iPhone's are 128 square, their art to the edges) is drawn at
/// its own size unless the picture stretches it: the title's tile gives it stretch parameters
/// with no stretch, so its margins never changed what is seen (176 and 140 drew the same 128, as
/// seen in play). Ours stretches it ([`fill`]): 112 showed at 54 where the dock's icons show at
/// 72 (in play), so it is 3 out past the tile on each side (150), as large as the dock's. The
/// picture keeps its texture square, but a rectangle in the tile is drawn about 8% taller than
/// wide (114 square showed 59 by 64), so the frame is 152 across, on the picture's edge, and 140
/// down, square on the screen.
const OUR_PICTURE: [f64; 4] = [-3.0, -3.0, -3.0, -3.0];
const OUR_FRAME: [f64; 4] = [-4.0, 2.0, -4.0, 2.0];
const MARGINS: [&[u8]; 4] = [b"leftMargin", b"topMargin", b"rightMargin", b"bottomMargin"];

/// An element's four margins, when each is a number as the title stores it.
fn margins(e: &mut Element) -> Option<[&mut Element; 4]> {
    let params = child(e, b"LayoutParams")?;
    let mut found: [Option<&mut Element>; 4] = [None, None, None, None];
    for k in params.kids.iter_mut() {
        let Node::Element(m) = k else { continue };
        if let Some(i) = MARGINS.iter().position(|n| m.name == *n) {
            if m.kind == 4 && m.value.len() == 8 && found[i].is_none() {
                found[i] = Some(m);
            }
        }
    }
    let [a, b, c, d] = found;
    Some([a?, b?, c?, d?])
}

fn read(m: &[&mut Element; 4]) -> [f64; 4] {
    m.each_ref().map(|e| f64::from_le_bytes(e.value[..8].try_into().unwrap()))
}

fn set(m: [&mut Element; 4], to: [f64; 4]) {
    for (e, v) in m.into_iter().zip(to) {
        e.value = v.to_le_bytes().to_vec();
    }
}

/// Whether an element fills its parent: it has layout, and no margins or size of its own (the
/// title's own tile has its focus frame so, on the tile's 144).
fn fills(e: &Element) -> bool {
    e.child(b"LayoutParams").is_some_and(|p| {
        !p.kids.iter().any(|k| matches!(k, Node::Element(m) if MARGINS.contains(&&m.name[..]) || m.name == b"width" || m.name == b"height"))
    })
}

/// In each tile with its picture 8 in ([`THEIR_PICTURE`]) and its frame on the whole tile (the
/// title's own tile, the one the game loads) or as the Real iPhone has it ([`THEIR_FRAME`]), the
/// picture made larger and the frame square around it; how many tiles were changed. A tile laid
/// out otherwise, or one already changed, is left as it is.
fn fit_pictures(kids: &mut [Node]) -> usize {
    let mut done = 0;
    for k in kids.iter_mut() {
        let Node::Element(e) = k else { continue };
        done += fit_pictures(&mut e.kids);
        let Some(list) = child(e, b"Children") else { continue };
        let named_item = |n: &Node, name: &[u8]| matches!(n, Node::Element(c) if c.name == b"Item" && c.child(b"Name").and_then(Element::text) == Some(name));
        let Some(f) = list.kids.iter().position(|n| named_item(n, TILE_FOCUS)) else { continue };
        // The picture is inside the tile's icon panel, beside the frame.
        let p = list.kids.iter().position(|n| {
            let Node::Element(c) = n else { return false };
            c.child(b"Children").is_some_and(|ch| ch.kids.iter().any(|g| named_item(g, TILE_PICTURE)))
        });
        let Some(p) = p else { continue };
        let (lo, hi) = list.kids.split_at_mut(f.max(p));
        let (frame, panel) = if f < p { (&mut lo[f], &mut hi[0]) } else { (&mut hi[0], &mut lo[p]) };
        let (Node::Element(frame), Node::Element(panel)) = (frame, panel) else { continue };
        let Some(pictures) = child(panel, b"Children") else { continue };
        let Some(Node::Element(picture)) = pictures.kids.iter_mut().find(|g| named_item(g, TILE_PICTURE)) else { continue };
        let Some(pm) = margins(picture) else { continue };
        let fits = match margins(frame) {
            Some(fm) => read(&fm) == THEIR_FRAME,
            None => fills(frame),
        };
        if !fits || read(&pm) != THEIR_PICTURE {
            continue;
        }
        set(pm, OUR_PICTURE);
        fill(picture);
        match margins(frame) {
            Some(fm) => set(fm, OUR_FRAME),
            None => {
                let Some(params) = child(frame, b"LayoutParams") else { continue };
                let sides = MARGINS.iter().zip(OUR_FRAME).map(|(n, v)| number(std::str::from_utf8(n).unwrap(), v));
                params.kids.splice(0..0, sides);
            }
        }
        done += 1;
    }
    done
}

/// The picture's texture stretched to its box: its stretch parameters given a stretch, or the
/// parameters added.
fn fill(picture: &mut Element) {
    match child(picture, b"SpecializedLayoutParams") {
        Some(params) => {
            if params.child(b"Stretch").is_none() {
                params.kids.push(text("Stretch", "FILL"));
            }
        }
        None => picture.kids.push(stretch()),
    }
}

/// Every circle named [`TILE_FOCUS`] in `bytes` made a square with rounded corners, and the
/// pictures of a tile laid out as the Real iPhone's made to fill its frame ([`fit_pictures`]);
/// `None` if there is nothing to change, or a circle already has corners.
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
                        if let Node::Element(r) = el("RadiusProperties", vec![number("RadiusX", TILE_RADIUS_X), number("RadiusY", TILE_RADIUS_Y)]) {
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
    if !clash {
        done += fit_pictures(&mut doc.kids);
    }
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

    fn sides(at: [f64; 4]) -> Node {
        let mut kids: Vec<Node> = MARGINS.iter().zip(at).map(|(n, v)| number(std::str::from_utf8(n).unwrap(), v)).collect();
        kids.push(text("horizontalAlignment", "HALIGN_STRETCH"));
        el("LayoutParams", kids)
    }

    /// A tile laid out as the Real iPhone's.
    fn their_tile() -> Vec<u8> {
        let frame = class("Item", "UIRectangle", vec![sides(THEIR_FRAME), text("Name", "CIRC_App_Highlight"), corners(36.0)]);
        let shadow = class("Item", "UIImage", vec![filling(), text("Name", "IMG_App_Icon_DropShadow")]);
        let picture = class("Item", "UIImage", vec![sides(THEIR_PICTURE), text("Name", "IMG_App_Icon")]);
        let panel = class("Item", "rage__fwuiPanel", vec![filling(), text("Name", "PAN_Icon"), el("Children", vec![shadow, picture])]);
        let tile = class("Item", "rage__fwuiPanel", vec![text("Name", "PAN_AppTile"), el("Children", vec![frame, panel])]);
        rbf::write(&Doc { version: None, kids: vec![tile] }).unwrap()
    }

    fn margins_of(out: &[u8], name: &[u8]) -> [f64; 4] {
        fn find<'a>(kids: &'a mut [Node], name: &[u8]) -> Option<&'a mut Element> {
            for k in kids {
                let Node::Element(e) = k else { continue };
                if e.name == b"Item" && e.child(b"Name").and_then(Element::text) == Some(name) {
                    return Some(e);
                }
                if let Some(f) = find(&mut e.kids, name) {
                    return Some(f);
                }
            }
            None
        }
        let mut doc = rbf::parse(out).unwrap();
        read(&margins(find(&mut doc.kids, name).unwrap()).unwrap())
    }

    /// The stretch the tile's picture has.
    fn stretch_of(out: &[u8]) -> Option<Vec<u8>> {
        let doc = rbf::parse(out).unwrap();
        let mut found = Vec::new();
        all(&doc.kids, &mut found);
        let picture = found.into_iter().find(|e| named(e, TILE_PICTURE)).unwrap();
        picture.child(b"SpecializedLayoutParams")?.child(b"Stretch")?.text().map(<[u8]>::to_vec)
    }

    #[test]
    fn the_real_iphone_s_pictures_fill_a_square_frame() {
        let bytes = their_tile();
        assert!(is_tile(&bytes));
        let out = round_tiles(&bytes).unwrap();
        assert_eq!(margins_of(&out, b"CIRC_App_Highlight"), OUR_FRAME);
        assert_eq!(margins_of(&out, b"IMG_App_Icon"), OUR_PICTURE);
        assert_eq!(stretch_of(&out).as_deref(), Some(b"FILL".as_slice()));
        // Once is enough.
        assert!(round_tiles(&out).is_none());
    }

    /// A tile laid out as the title's own: the frame a circle on the whole tile.
    fn game_tile() -> Vec<u8> {
        let frame = class("Item", "UICircle", vec![filling(), text("Style", "APP_TILE_FOCUSED"), text("Name", "CIRC_App_Highlight")]);
        let picture = class("Item", "UIImage", vec![sides(THEIR_PICTURE), text("Name", "IMG_App_Icon")]);
        let panel = class("Item", "rage__fwuiPanel", vec![filling(), el("Children", vec![picture])]);
        let badge = class("Item", "UICircle", vec![placed(8.0, 8.0, 24.0, 24.0), text("Name", "PRE_Notification_Badge")]);
        let tile = class("Item", "rage__fwuiPanel", vec![el("Children", vec![frame, panel, badge])]);
        rbf::write(&Doc { version: None, kids: vec![tile] }).unwrap()
    }

    #[test]
    fn the_game_s_own_tile_gets_the_picture_filling_a_square_frame() {
        let bytes = game_tile();
        assert!(is_tile(&bytes));
        let out = round_tiles(&bytes).unwrap();
        assert_eq!(margins_of(&out, b"CIRC_App_Highlight"), OUR_FRAME);
        assert_eq!(margins_of(&out, b"IMG_App_Icon"), OUR_PICTURE);
        assert_eq!(stretch_of(&out).as_deref(), Some(b"FILL".as_slice()));
        assert!(round_tiles(&out).is_none());
    }

    /// The title's own tile as the runner's file log kept it (`LARP_GAME_TILE` names it; game
    /// data, so never in the repository).
    #[test]
    #[ignore]
    fn the_game_s_own_tile() {
        let bytes = std::fs::read(std::env::var_os("LARP_GAME_TILE").expect("LARP_GAME_TILE")).unwrap();
        assert!(is_tile(&bytes));
        let out = round_tiles(&bytes).unwrap();
        assert_eq!(out.len().to_string().len(), bytes.len().to_string().len());
        assert_eq!(margins_of(&out, b"CIRC_App_Highlight"), OUR_FRAME);
        assert_eq!(margins_of(&out, b"IMG_App_Icon"), OUR_PICTURE);
        assert_eq!(stretch_of(&out).as_deref(), Some(b"FILL".as_slice()));
        assert!(round_tiles(&out).is_none());
        if let Some(o) = std::env::var_os("LARP_GAME_TILE_OUT") {
            std::fs::write(o, &out).unwrap();
        }
    }

    /// The Real iPhone's own tile (`LARP_PHONE_TILE` names it; game data, so never in the
    /// repository).
    #[test]
    #[ignore]
    fn the_real_iphone_s_own_tile() {
        let bytes = std::fs::read(std::env::var_os("LARP_PHONE_TILE").expect("LARP_PHONE_TILE")).unwrap();
        let out = round_tiles(&bytes).unwrap();
        assert_eq!(out.len().to_string().len(), bytes.len().to_string().len());
        assert_eq!(margins_of(&out, b"CIRC_App_Highlight"), OUR_FRAME);
        assert_eq!(margins_of(&out, b"IMG_App_Icon"), OUR_PICTURE);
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
        // The dock's band right after the apps, under the dock.
        assert_eq!((at("PAN_LarpDockBand"), at("PAN_LarpDock")), (at("WPAN_AppList") + 1, at("WPAN_AppList") + 2));
        assert_eq!((at("GRD_LarpBrowserName"), at("GRD_LarpSpotifyName")), (at("PAN_LarpTheirName") + 1, at("PAN_LarpTheirName") + 2));
        assert!(one("PAN_LarpTheirName").child(b"Children").unwrap().kids.iter().any(|k| matches!(k, Node::Element(e) if named(e, APP_NAME))));
        let cell = |name: &str| one(name).child(b"DependencyLayoutParams").unwrap().child(b"row").unwrap().value.clone();
        assert!(["GRD_LarpBrowserName", "GRD_LarpSpotifyName"].iter().all(|n| cell(n) == cell("PAN_LarpTheirName")));
        // Its row and column are whole numbers: the title reads no other there.
        for dock in ["PAN_LarpDock", "PAN_LarpDockBand"] {
            let place = one(dock).child(b"DependencyLayoutParams").unwrap();
            for (name, want) in [(b"row".as_slice(), DOCK_ROW), (b"column", 1)] {
                let n = place.child(name).unwrap();
                assert_eq!((n.kind, n.value.as_slice()), (1, want.to_le_bytes().as_slice()));
            }
        }
        // Each icon has the Real iPhone's focus frame, and its picture inside it.
        for app in [&BROWSER, &SPOTIFY] {
            let mut below = Vec::new();
            all(&one(&format!("PAN_{}", app.id)).kids, &mut below);
            let frame = below.iter().find(|e| named(e, b"CIRC_App_Highlight")).unwrap();
            assert!(frame.child(b"StrokeProperties").is_some() && frame.child(b"RadiusProperties").is_some());
            assert!(below.iter().any(|e| named(e, b"PATH_Ground")));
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
    fn drawings_use_only_what_the_title_s_paths_do() {
        let all = [GROUND, SAFARI_DISC, SAFARI_RED, SAFARI_WHITE, SPOTIFY_DISC];
        let all = all.into_iter().chain(SAFARI_BANDS).chain(SAFARI_TICKS).chain(SPOTIFY_WAVES);
        for data in all {
            assert!(data.len() <= 1005 && data.starts_with('M') && data.ends_with('Z'));
            assert!(data.chars().all(|c| "MLHVCZ .0123456789".contains(c)), "{data}");
            for part in data.split('C').skip(1) {
                let numbers = part.split(['M', 'L', 'H', 'V', 'Z']).next().unwrap().split_whitespace().count();
                assert_eq!(numbers, 6, "{part}");
            }
            // Every point in the box.
            for n in data.split(|c: char| c.is_ascii_alphabetic() || c == ' ').filter(|n| !n.is_empty()) {
                let n: f64 = n.parse().unwrap();
                assert!((0.0..=BOX).contains(&n), "{n} in {data}");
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

    #[test]
    fn a_mod_icon_is_read_line_by_line() {
        let shapes = parse_icon("# icon\nCOLOR_BLACK M0 0H128V128H0Z\nCOLOR_CURRENCY_POCKET 70 M1.5 2L3 4C5 6 7 8 9 10Z\n").unwrap();
        assert_eq!(shapes.len(), 2);
        assert_eq!(shapes[1], ("COLOR_CURRENCY_POCKET".into(), Some(70), "M1.5 2L3 4C5 6 7 8 9 10Z".into()));
        assert!(parse_icon("COLOR_BLACK m0 0z").is_err());
        assert!(parse_icon("red M0 0Z").is_err());
        assert!(parse_icon("# nothing").is_err());
    }
}
