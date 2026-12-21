//! [nvfix] The web browser in the title's phone, and the apps that are a web page of their own
//! ([`App`]).
//!
//! The phone's home screen has icons of ours whose screens show one of the title's textures
//! (`crate::phonelayout`). While such a screen has the focus ([`focus`], from
//! `crate::pausemenu`), a thread here shows its own picture there (`larp_gpu::live`): web pages,
//! drawn with no window by the Microsoft Edge of the player's ([`edge`]), between bars of our
//! own (`bars.html`, a page of the same program), with the pointer over them ([`paint`]).
//!
//! The pad is the browser's meanwhile ([`pad`]): the title gets only Back, which closes the
//! screen as it closes any app, and its pause and map buttons. Left stick: pointer; right stick
//! or the cross: scroll; A: click; Y: the address; X: load again; the bumpers: the page before
//! and after. With the keyboard up: the cross and A pick keys, X erases, Y is the space, the
//! right trigger Enter, the left stick's press Shift, B closes it.
//!
//! Spotify is the same program with the same sign-ins, its page over the whole screen with no
//! bars; Y goes to its search. The page is Spotify's remote: what plays is the Spotify program
//! on this PC, which the car's radio can have (`third_party/vi_radio`).
//!
//! The program runs on a profile in `%LOCALAPPDATA%\larp\browser`, starts when the browser is
//! first opened and ends with the runner, or once the browser was closed for [`LET_GO`].
//! `LARP_BROWSER_HOME` names the first page.

mod edge;
mod json;
mod paint;
mod process;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use json::{Json, quote};
use paint::Image;

/// Our picture's texels to one pixel of the pages, and its size: the phone's screen.
const SCALE: u32 = 2;
const WIDTH: usize = crate::phonelayout::W as usize;
const HEIGHT: usize = crate::phonelayout::H as usize;
/// The same in the pages' pixels, and the height of each bar.
const WIDE: u32 = WIDTH as u32 / SCALE;
const HIGH: u32 = HEIGHT as u32 / SCALE;
const BAR: u32 = 56;

const HOME: &str = "https://duckduckgo.com/";
const FIND: &str = "https://duckduckgo.com/?q=";
const SPOTIFY: &str = "https://open.spotify.com/";
/// How long after its closing the program is let go.
const LET_GO: Duration = Duration::from_secs(600);
/// How long after Back went to the title the screen must be gone: kept longer, the pad is given
/// back whatever the title said of the focus.
const LEFT_BY: Duration = Duration::from_millis(1500);
/// The least time between two pictures sent to the card.
const PICTURES_APART: Duration = Duration::from_millis(28);
const TABS_LIMIT: usize = 12;

// --- What the title's side says ----------------------------------------------------------------

/// The apps of ours on the phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    /// The browser: pages in tabs between the bars.
    Web,
    /// Spotify's page, and those it opens, with no bars.
    Spotify,
}

impl App {
    /// The rows its pages have, in the pages' pixels.
    fn rows(self) -> (u32, u32) {
        match self {
            App::Web => (BAR, HIGH - BAR),
            App::Spotify => (0, HIGH),
        }
    }

    fn high(self) -> u32 {
        self.rows().1 - self.rows().0
    }

    fn home(self) -> String {
        match self {
            App::Web => home(),
            App::Spotify => SPOTIFY.to_string(),
        }
    }
}

/// The app whose screen has the title's focus: 0 none, else its number and 1.
static FOCUS: AtomicU8 = AtomicU8::new(0);
/// Its bars are drawn: the pad is the browser's from here on.
static READY: AtomicBool = AtomicBool::new(false);
/// What is over the page: 0 nothing, 1 a list, 2 the keyboard.
static OVER: AtomicU8 = AtomicU8::new(0);

enum Event {
    /// The focus came or went.
    Focus,
    /// From the program (its number, as one started later may speak meanwhile); `None`: it ended.
    Said(u32, Option<Json>),
}

static EVENTS: Mutex<Option<Sender<Event>>> = Mutex::new(None);

fn focused() -> Option<App> {
    [App::Web, App::Spotify].into_iter().find(|&a| FOCUS.load(Ordering::Acquire) == a as u8 + 1)
}

/// The screen of `app` took the focus, or none of ours has it. On the title's thread: nothing
/// here waits.
pub fn focus(app: Option<App>) {
    let now = app.map_or(0, |a| a as u8 + 1);
    if FOCUS.swap(now, Ordering::AcqRel) == now {
        return;
    }
    tracing::info!(?app, "browser: its screen on the phone has the focus");
    larp_gpu::live::show(app.is_some());
    let mut events = lock(&EVENTS);
    if events.is_none() && app.is_some() {
        let (to, from) = channel();
        let again = to.clone();
        if std::thread::Builder::new().name("browser".into()).spawn(move || Browser::new(again).run(&from)).is_ok() {
            *events = Some(to);
        }
    }
    if let Some(e) = &*events {
        let _ = e.send(Event::Focus);
    }
}

/// Whether the pad is the browser's: its screen is up, drawn, and no menu of the title's is over
/// it. (The phone itself may count as the last of the causes.)
fn active() -> bool {
    FOCUS.load(Ordering::Acquire) != 0
        && READY.load(Ordering::Acquire)
        && matches!(crate::mouselook::menu_or_paused(), None | Some("extra_pause"))
}

/// Whether the pad is the browser's now ([`active`]), for the routes beside the title's.
pub(crate) fn is_open() -> bool {
    active()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// --- The pad -----------------------------------------------------------------------------------

/// The pad's buttons as the browser names them.
pub const UP: u32 = 1;
pub const DOWN: u32 = 1 << 1;
pub const LEFT: u32 = 1 << 2;
pub const RIGHT: u32 = 1 << 3;
pub const CLICK: u32 = 1 << 4;
pub const BACK: u32 = 1 << 5;
/// X and Y.
pub const THIRD: u32 = 1 << 6;
pub const FOURTH: u32 = 1 << 7;
pub const BEFORE: u32 = 1 << 8;
pub const AFTER: u32 = 1 << 9;
pub const SHIFT: u32 = 1 << 10;
pub const ENTER: u32 = 1 << 11;

#[derive(Clone, Copy)]
struct Pad {
    held: u32,
    /// Pressed since the browser last looked.
    pressed: u32,
    /// Left x, y, right x, y: -1 to 1, up positive.
    sticks: [f32; 4],
    /// Back is kept from the title, from a press that closed something here to its release.
    back_taken: bool,
    /// When Back last went to the title.
    back_given: Option<Instant>,
}

static PAD: Mutex<Pad> = Mutex::new(Pad { held: 0, pressed: 0, sticks: [0.0; 4], back_taken: false, back_given: None });

/// What the title gets of the pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Share {
    /// All of it: the browser is not up.
    All,
    /// Its pause and map buttons, and Back when `back`.
    Little { back: bool },
}

/// The pad (and the keys that stand for its buttons) as it is now, at every poll of it: `held` of
/// the buttons above.
pub fn pad(held: u32, sticks: [f32; 4]) -> Share {
    share(&mut lock(&PAD), held, sticks, active(), OVER.load(Ordering::Acquire) != 0, Instant::now()).unwrap_or_else(|| {
        tracing::info!("browser: still up after Back; the pad is the title's again");
        focus(None);
        Share::All
    })
}

/// [`pad`] with the browser `up` or not, something `over` its page or not. `None`: Back went to
/// the title too long ago for the screen to be there still.
fn share(p: &mut Pad, held: u32, sticks: [f32; 4], up: bool, over: bool, now: Instant) -> Option<Share> {
    let pressed = held & !p.held;
    p.held = held;
    let dead = |v: f32| if v.abs() < 0.15 { 0.0 } else { (v.abs() - 0.15) / 0.85 * v.signum() };
    p.sticks = if up { sticks.map(dead) } else { [0.0; 4] };
    if held & BACK == 0 {
        p.back_taken = false;
    }
    if !up {
        (p.pressed, p.back_taken, p.back_given) = (0, false, None);
        return Some(Share::All);
    }
    if p.back_given.is_some_and(|t| now.saturating_duration_since(t) > LEFT_BY) {
        p.back_given = None;
        return None;
    }
    p.pressed |= pressed;
    if pressed & BACK != 0 {
        p.back_taken = over;
        if !over {
            p.pressed &= !BACK;
            p.back_given = Some(now);
        }
    }
    Some(Share::Little { back: held & BACK != 0 && !p.back_taken })
}

// --- The browser -------------------------------------------------------------------------------

/// What an answer is to.
enum Asked {
    /// The history of the page attached as this.
    History(String),
    /// Whether what a click picked takes text.
    Editable,
    /// A new page.
    Made,
}

struct Tab {
    app: App,
    target: String,
    session: String,
    title: String,
    url: String,
    loading: bool,
    back: bool,
    forward: bool,
}

struct Browser {
    events: Sender<Event>,
    /// The program, and its number.
    edge: Option<edge::Edge>,
    /// The last one ended as soon as it was started: the next says what it does.
    explain: bool,
    number: u32,
    tried: Option<Instant>,
    version: String,
    asked: HashMap<u64, Asked>,
    /// The page of the bars: its target and session.
    bars: Option<(String, String)>,
    tabs: Vec<Tab>,
    /// The apps new pages were asked for, until they are there (they come in that order).
    made: VecDeque<App>,
    /// Each app's tab that is shown, by its target.
    shown: [String; 2],
    /// The app that is open, or was last; and the one the bars are set for.
    app: App,
    bars_for: App,
    decoder: Option<paint::Decoder>,
    bars_image: Image,
    page_image: Image,
    out: Vec<u8>,
    dirty: bool,
    painted: Instant,
    /// The page's rows, in pages' pixels.
    view: (u32, u32),
    pointer: (f32, f32),
    pointing: bool,
    stepped: Instant,
    wheel: f32,
    /// The cross held with something over the page: when it next repeats.
    repeat: Option<Instant>,
    /// When to ask what the last click picked, and how often again while that takes no text: a
    /// page may put a field there only after it.
    look: Option<Instant>,
    looks: u8,
    open: Option<App>,
    closed_at: Instant,
    checked: Instant,
}

fn folder() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("larp").join("browser")
}

fn home() -> String {
    std::env::var("LARP_BROWSER_HOME").ok().filter(|h| web(h)).unwrap_or_else(|| HOME.to_string())
}

/// An address the pages may be sent to: the web's only, never a file of the player's.
fn web(url: &str) -> bool {
    let start = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    (start.starts_with("https://") || start.starts_with("http://")) && !url.chars().any(char::is_control)
}

/// Whether what has the page's focus takes text, brought into view if so.
const EDITABLE: &str = "(()=>{let e=document.activeElement;while(e&&e.shadowRoot&&e.shadowRoot.activeElement)e=e.shadowRoot.activeElement;\
    const t=!!e&&(e.isContentEditable||e.tagName==='TEXTAREA'||(e.tagName==='INPUT'&&!/^(button|checkbox|color|file|hidden|image|radio|range|reset|submit)$/.test(e.type)));\
    if(t)e.scrollIntoView({block:'center'});return t})()";
/// Spotify's search, by its own link where the page has one: what plays in the page goes on then.
const SEARCH: &str = "(()=>{const a=document.querySelector('a[href=\"/search\"]');if(a)a.click();else location.href='/search'})()";
const QUIET: &str = "document.querySelectorAll('video,audio').forEach(m=>m.pause())";

/// The page of the bars, its words in the player's language.
fn bars_page() -> String {
    let words = [
        ("search", larp_core::i18n::text("phone.browser_search")),
        ("tabs", larp_core::i18n::text("phone.browser_tabs")),
        ("bookmarks", larp_core::i18n::text("phone.browser_bookmarks")),
        ("new_tab", larp_core::i18n::text("phone.browser_new_tab")),
        ("no_bookmarks", larp_core::i18n::text("phone.browser_no_bookmarks")),
        ("space", larp_core::i18n::text("phone.browser_space")),
    ]
    .map(|(name, text)| format!("{name}:{}", quote(text)))
    .join(",");
    include_str!("bars.html").replace("/*WORDS*/{}", &format!("{{{words},find:{}}}", quote(FIND)))
}

impl Browser {
    fn new(events: Sender<Event>) -> Browser {
        let now = Instant::now();
        Browser {
            events,
            edge: None,
            explain: false,
            number: 0,
            tried: None,
            version: String::new(),
            asked: HashMap::new(),
            bars: None,
            tabs: Vec::new(),
            made: VecDeque::new(),
            shown: [String::new(), String::new()],
            app: App::Web,
            bars_for: App::Web,
            decoder: paint::Decoder::new(),
            bars_image: Image::default(),
            page_image: Image::default(),
            out: Vec::new(),
            dirty: false,
            painted: now,
            view: (BAR, HIGH - BAR),
            pointer: (WIDE as f32 / 2.0, HIGH as f32 / 2.0),
            pointing: false,
            stepped: now,
            wheel: 0.0,
            repeat: None,
            look: None,
            looks: 0,
            open: None,
            closed_at: now,
            checked: now,
        }
    }

    fn run(mut self, events: &Receiver<Event>) {
        clear();
        loop {
            let wait = Duration::from_millis(if self.open.is_some() { 7 } else { 500 });
            match events.recv_timeout(wait) {
                Ok(e) => {
                    self.event(e);
                    while let Ok(e) = events.try_recv() {
                        self.event(e);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.turn();
        }
    }

    /// One turn: the program kept or let go, the pad, the picture.
    fn turn(&mut self) {
        let now = Instant::now();
        let open = focused();
        if open != self.open {
            if self.open.is_some() {
                self.opened(false);
            }
            self.open = open;
            if let Some(app) = open {
                self.app = app;
                self.opened(true);
            }
        }
        if open.is_none() {
            if self.edge.is_some() && self.closed_at.elapsed() > LET_GO {
                tracing::info!("browser: closed for a while; its program is let go");
                self.gone();
            }
            return;
        }
        if now - self.checked > Duration::from_millis(500) {
            self.checked = now;
            if crate::pausemenu::app_there() != open {
                focus(None);
                return;
            }
        }
        self.keep_running();
        self.pad_turn(now);
        if self.look.is_some_and(|t| now >= t) {
            self.look = None;
            if let Some(session) = self.page_session() {
                let id = self.evaluate(&session, EDITABLE);
                self.asked.insert(id, Asked::Editable);
            }
        }
        self.show(now);
    }

    fn keep_running(&mut self) {
        if self.edge.is_some() || self.tried.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            return;
        }
        self.tried = Some(Instant::now());
        self.number += 1;
        let (number, events) = (self.number, self.events.clone());
        let profile = folder().join("profile");
        let made = std::fs::create_dir_all(&profile).map_err(|e| e.to_string());
        match made.and_then(|()| {
            edge::Edge::start(&profile, self.explain, move |m| {
                let _ = events.send(Event::Said(number, m));
            })
        }) {
            Ok(e) => {
                self.edge = Some(e);
                self.ask("", "Browser.getVersion", "");
                self.ask("", "Browser.setDownloadBehavior", "\"behavior\":\"deny\"");
                self.ask("", "Target.setDiscoverTargets", "\"discover\":true");
                self.ask("", "Target.setAutoAttach", "\"autoAttach\":true,\"waitForDebuggerOnStart\":true,\"flatten\":true");
            }
            Err(why) => tracing::warn!("browser: not started: {why}"),
        }
    }

    /// The program ended or is let go: the next one starts on the first page.
    fn gone(&mut self) {
        self.number += 1;
        OVER.store(0, Ordering::Release);
        READY.store(false, Ordering::Release);
        clear();
        self.edge = None;
        self.bars = None;
        self.tabs.clear();
        self.made.clear();
        self.shown = [String::new(), String::new()];
        self.asked.clear();
        (self.bars_image, self.page_image) = (Image::default(), Image::default());
        self.view = self.app.rows();
    }

    /// The app came up or went: the pictures start or stop, and what plays stops with them. (What
    /// the Spotify program plays does not: the page only says what.)
    fn opened(&mut self, open: bool) {
        self.closed_at = Instant::now();
        self.stepped = self.closed_at;
        self.checked = self.closed_at;
        self.pointing = false;
        self.repeat = None;
        {
            let mut p = lock(&PAD);
            (p.pressed, p.back_given) = (0, None);
        }
        let page = self.page_session();
        if open {
            self.dirty = true;
            if self.bars_for != self.app {
                // Nothing of the other app is shown, or gets the pad, until this one's bars are there.
                self.bars_for = self.app;
                READY.store(false, Ordering::Release);
                OVER.store(0, Ordering::Release);
                clear();
                (self.bars_image, self.page_image) = (Image::default(), Image::default());
                self.view = self.app.rows();
                self.look = None;
                self.bars_do(&format!("ui.bare({})", self.app == App::Spotify));
                self.state();
            }
            self.first();
            self.cast_bars();
            self.cast_page();
        } else {
            self.bars_do("ui.hide()");
            for s in [self.bars_session(), page.clone()].into_iter().flatten() {
                self.ask(&s, "Page.stopScreencast", "");
            }
            if let Some(s) = page {
                self.evaluate(&s, QUIET);
            }
        }
    }

    // --- Speaking to it ---

    fn ask(&mut self, session: &str, method: &str, params: &str) -> u64 {
        self.edge.as_mut().map_or(0, |e| e.ask(session, method, params))
    }

    fn evaluate(&mut self, session: &str, script: &str) -> u64 {
        self.ask(session, "Runtime.evaluate", &format!("\"expression\":{},\"returnByValue\":true", quote(script)))
    }

    fn bars_session(&self) -> Option<String> {
        self.bars.as_ref().map(|b| b.1.clone())
    }

    fn bars_do(&mut self, script: &str) {
        if let Some(session) = self.bars_session() {
            self.evaluate(&session, script);
        }
    }

    /// The target of the open app's page that is shown.
    fn shown(&self) -> &str {
        &self.shown[self.app as usize]
    }

    fn page(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.target == self.shown())
    }

    fn page_session(&self) -> Option<String> {
        self.page().map(|t| t.session.clone())
    }

    fn page_do(&mut self, script: &str) {
        if let Some(session) = self.page_session() {
            self.evaluate(&session, script);
        }
    }

    fn cast_bars(&mut self) {
        if let Some(session) = self.bars_session() {
            self.ask(&session, "Page.startScreencast", &format!("\"format\":\"png\",\"maxWidth\":{WIDTH},\"maxHeight\":{HEIGHT}"));
        }
    }

    fn cast_page(&mut self) {
        if let Some(session) = self.page_session() {
            let high = self.app.high() * SCALE;
            self.ask(&session, "Page.startScreencast", &format!("\"format\":\"jpeg\",\"quality\":90,\"maxWidth\":{WIDTH},\"maxHeight\":{high}"));
        }
    }

    fn size(&mut self, session: &str, high: u32, phone: bool) {
        self.ask(
            session,
            "Emulation.setDeviceMetricsOverride",
            &format!("\"width\":{WIDE},\"height\":{high},\"deviceScaleFactor\":0,\"mobile\":{phone}"),
        );
    }

    fn new_tab(&mut self) {
        if self.tabs.iter().filter(|t| t.app == self.app).count() < TABS_LIMIT {
            self.made.push_back(self.app);
            // (Empty at first: its address is asked for once it is set up as a phone's, or the first
            // page is the one for computers.)
            let id = self.ask("", "Target.createTarget", "\"url\":\"about:blank\",\"newWindow\":true");
            self.asked.insert(id, Asked::Made);
        }
    }

    /// The open app's first page, where it has none and the program can be asked for it.
    fn first(&mut self) {
        if self.bars.is_some() && !self.tabs.iter().any(|t| t.app == self.app) && !self.made.contains(&self.app) {
            self.new_tab();
        }
    }

    fn go(&mut self, url: &str) {
        if web(url)
            && let Some(session) = self.page_session()
        {
            self.ask(&session, "Page.navigate", &format!("\"url\":{}", quote(url)));
        }
    }

    fn pick(&mut self, target: &str) {
        let Some(app) = self.tabs.iter().find(|t| t.target == target).map(|t| t.app) else { return };
        if target == self.shown[app as usize] {
            return;
        }
        if app != self.app {
            // (Of an app closed meanwhile: shown when that is opened again.)
            self.shown[app as usize] = target.to_string();
            return;
        }
        if let Some(old) = self.page_session() {
            self.ask(&old, "Page.stopScreencast", "");
            self.evaluate(&old, QUIET);
        }
        self.shown[app as usize] = target.to_string();
        self.page_image = Image::default();
        self.dirty = true;
        self.ask("", "Target.activateTarget", &format!("\"targetId\":{}", quote(target)));
        if self.open.is_some() {
            self.cast_page();
        }
        self.state();
    }

    /// Says the tabs to the bars.
    fn state(&mut self) {
        let tabs: Vec<String> =
            self.tabs.iter().filter(|t| t.app == self.app).map(|t| format!("[{},{},{}]", quote(&t.target), quote(&t.title), quote(&t.url))).collect();
        let (back, forward, loading) = self.page().map_or((false, false, true), |t| (t.back, t.forward, t.loading));
        let script = format!(
            "ui.state({{tabs:[{}],active:{},back:{back},forward:{forward},loading:{loading}}})",
            tabs.join(","),
            quote(self.shown())
        );
        self.bars_do(&script);
    }

    // --- Hearing it ---

    fn event(&mut self, e: Event) {
        let Event::Said(number, m) = e else { return };
        if number != self.number || self.edge.is_none() {
            return;
        }
        let Some(m) = m else {
            let code = self.edge.as_ref().and_then(edge::Edge::ended);
            // (Of one that ran, what it wrote has the pages' addresses in it: not for the log.)
            let edge = self.edge.as_ref();
            let after = edge.map(|e| e.age()).unwrap_or_default();
            let early = after < Duration::from_secs(5);
            let why = edge.filter(|_| early).and_then(edge::Edge::why);
            tracing::warn!(code, ?after, why, "browser: its program ended");
            self.explain = early;
            self.gone();
            return;
        };
        if let Some(id) = m.at("id").number() {
            self.answer(id as u64, &m);
            return;
        }
        let session = m.at("sessionId").text();
        let p = m.at("params");
        match m.at("method").text() {
            "Target.attachedToTarget" => self.attached(p.at("sessionId").text().to_string(), p.at("targetInfo")),
            "Target.detachedFromTarget" => self.left(|t| t.session == p.at("sessionId").text()),
            "Target.targetDestroyed" => self.left(|t| t.target == p.at("targetId").text()),
            "Target.targetInfoChanged" => {
                let i = p.at("targetInfo");
                let Some(t) = self.tabs.iter_mut().find(|t| t.target == i.at("targetId").text()) else { return };
                (t.title, t.url) = (i.at("title").text().to_string(), i.at("url").text().to_string());
                let session = t.session.clone();
                self.history(session);
                self.state();
            }
            method @ ("Page.frameStartedLoading" | "Page.frameStoppedLoading") => {
                // (A page's main frame has its target's number.)
                let frame = p.at("frameId").text();
                let shown = self.shown().to_string();
                let Some(t) = self.tabs.iter_mut().find(|t| t.session == session && t.target == frame) else { return };
                t.loading = method == "Page.frameStartedLoading";
                let (session, shown) = (t.session.clone(), t.target == shown);
                self.history(session);
                self.state();
                if shown && OVER.load(Ordering::Acquire) == 2 {
                    // What is typed into may be gone with its page, or not: one that only changes
                    // its address (Spotify's search) says this too.
                    self.look = Some(Instant::now() + Duration::from_millis(300));
                }
            }
            "Page.javascriptDialogOpening" => {
                let accept = matches!(p.at("type").text(), "alert" | "beforeunload");
                self.ask(session, "Page.handleJavaScriptDialog", &format!("\"accept\":{accept}"));
            }
            "Page.screencastFrame" => self.picture(session, p),
            "Runtime.bindingCalled" if self.bars.as_ref().is_some_and(|b| b.1 == session) => {
                self.bars_said(p.at("payload").text());
            }
            _ => {}
        }
    }

    fn answer(&mut self, id: u64, m: &Json) {
        let product = m.at("result.product").text();
        if self.version.is_empty() && !product.is_empty() {
            self.version = product.split(['/', '.']).nth(1).unwrap_or("0").to_string();
            tracing::info!(product, "browser: its program answers");
        }
        match self.asked.remove(&id) {
            Some(Asked::History(session)) => {
                let (at, entries) = (m.at("result.currentIndex").number().unwrap_or(0.0) as usize, m.at("result.entries").list());
                // (A tab may start on an empty page of its own.)
                let first = usize::from(entries.first().is_some_and(|e| e.at("url").text() == "about:blank"));
                let (back, forward) = (at > first, at + 1 < entries.len());
                let title = entries.get(at).map_or("", |e| e.at("title").text());
                if let Some(t) = self.tabs.iter_mut().find(|t| t.session == session) {
                    // (The program's own word of a title comes late or not at all.)
                    let new_title = !title.is_empty() && t.title != title;
                    if new_title {
                        t.title = title.to_string();
                    }
                    if new_title || (t.back, t.forward) != (back, forward) {
                        (t.back, t.forward) = (back, forward);
                        self.state();
                    }
                }
            }
            Some(Asked::Editable) => {
                let takes = m.at("result.result.value").is_true();
                if !takes && self.looks > 0 {
                    self.looks -= 1;
                    self.look = Some(Instant::now() + Duration::from_millis(350));
                }
                self.bars_do(&format!("ui.page({takes})"));
            }
            Some(Asked::Made) if !m.at("error.message").text().is_empty() => {
                // (Those asked for before it are there already.)
                self.made.pop_front();
                tracing::warn!(error = m.at("error.message").text(), "browser: no new page");
            }
            Some(Asked::Made) => {}
            None => {
                let error = m.at("error.message").text();
                if !error.is_empty() {
                    tracing::debug!(error, "browser: refused");
                }
            }
        }
    }

    fn history(&mut self, session: String) {
        let id = self.ask(&session, "Page.getNavigationHistory", "");
        self.asked.insert(id, Asked::History(session));
    }

    /// A page the program made, held until it is set up: the first is the bars', the rest tabs,
    /// those the pages open among them.
    fn attached(&mut self, session: String, info: &Json) {
        let target = info.at("targetId").text().to_string();
        if info.at("type").text() != "page" {
            self.ask(&session, "Runtime.runIfWaitingForDebugger", "");
            self.ask("", "Target.detachFromTarget", &format!("\"sessionId\":{}", quote(&session)));
            return;
        }
        self.ask(&session, "Page.enable", "");
        if self.bars.is_none() {
            self.bars = Some((target, session.clone()));
            self.size(&session, HIGH, false);
            self.ask(&session, "Runtime.enable", "");
            self.ask(&session, "Runtime.addBinding", "\"name\":\"larp\"");
            self.ask(&session, "Runtime.runIfWaitingForDebugger", "");
            self.evaluate(&session, &format!("document.open();document.write({});document.close()", quote(&bars_page())));
            self.bars_for = self.app;
            self.evaluate(&session, &format!("ui.bare({})", self.app == App::Spotify));
            if self.open.is_some() {
                self.cast_bars();
            }
            self.first();
            return;
        }
        if self.tabs.iter().any(|t| t.target == target) {
            return;
        }
        // One a page opened is of that page's app.
        let opener = info.at("openerId").text();
        let made = if opener.is_empty() { self.made.pop_front() } else { None };
        let app = made.or_else(|| self.tabs.iter().find(|t| t.target == opener).map(|t| t.app)).unwrap_or(App::Web);
        self.size(&session, app.high(), true);
        // The pages' phone form, as the program's own device view asks for it.
        let version = if self.version.is_empty() { "120" } else { &self.version };
        let agent = format!(
            "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{version}.0.0.0 Mobile Safari/537.36"
        );
        self.ask(&session, "Emulation.setUserAgentOverride", &format!("\"userAgent\":{},\"platform\":\"Android\"", quote(&agent)));
        self.ask(&session, "Runtime.runIfWaitingForDebugger", "");
        if made.is_some() {
            self.ask(&session, "Page.navigate", &format!("\"url\":{}", quote(&app.home())));
        }
        self.tabs.push(Tab {
            app,
            url: info.at("url").text().to_string(),
            title: info.at("title").text().to_string(),
            target: target.clone(),
            session,
            loading: true,
            back: false,
            forward: false,
        });
        self.pick(&target);
    }

    /// The tabs `which` picks are gone; the last one's place is taken by a new one.
    fn left(&mut self, which: impl Fn(&Tab) -> bool) {
        let before = self.tabs.len();
        let at = self.tabs.iter().filter(|t| t.app == self.app).position(|t| t.target == self.shown()).unwrap_or(0);
        self.tabs.retain(|t| !which(t));
        if self.tabs.len() == before {
            return;
        }
        for app in [App::Web, App::Spotify] {
            let left: Vec<&Tab> = self.tabs.iter().filter(|t| t.app == app).collect();
            if left.iter().any(|t| t.target == self.shown[app as usize]) {
                continue;
            }
            let next = left.get(at.min(left.len().saturating_sub(1))).map(|t| t.target.clone());
            match next {
                Some(next) => self.pick(&next),
                None if app == self.app => {
                    self.page_image = Image::default();
                    self.dirty = true;
                    self.first();
                }
                // (Its first page comes when it is opened.)
                None => self.shown[app as usize].clear(),
            }
        }
        self.state();
    }

    fn picture(&mut self, session: &str, p: &Json) {
        let bars = self.bars.as_ref().is_some_and(|b| b.1 == session);
        let shown = self.page().is_some_and(|t| t.session == session);
        if (bars || shown)
            && let Some(d) = &self.decoder
            && let Some(file) = json::base64(p.at("data").text())
        {
            let into = if bars { &mut self.bars_image } else { &mut self.page_image };
            if d.read(&file, into) {
                self.dirty = true;
                if bars && !READY.swap(true, Ordering::AcqRel) {
                    tracing::info!("browser: its bars are drawn; the pad is the browser's");
                }
            }
        }
        // The next picture is asked for once this one is read, so they never pile up.
        let number = p.at("sessionId").number().unwrap_or(0.0) as u64;
        self.ask(session, "Page.screencastFrameAck", &format!("\"sessionId\":{number}"));
    }

    /// What was done on the bars (`bars.html` `say`).
    fn bars_said(&mut self, said: &str) {
        let (word, rest) = said.split_once('\t').unwrap_or((said, ""));
        let page = self.page_session().unwrap_or_default();
        match word {
            "ready" => {
                if let Ok(kept) = std::fs::read(folder().join("bookmarks.json"))
                    && json::parse(&kept).is_some()
                    && let Ok(kept) = String::from_utf8(kept)
                {
                    self.bars_do(&format!("ui.marks(JSON.parse({}))", quote(&kept)));
                }
                self.state();
            }
            "view" => {
                let mut words = rest.split('\t');
                let mut row = || words.next().and_then(|w| w.parse::<u32>().ok()).unwrap_or(0).min(HIGH);
                self.view = (row(), row());
                let over = match words.next() {
                    Some("keys") => 2,
                    Some("tabs" | "marks") => 1,
                    _ => 0,
                };
                OVER.store(over, Ordering::Release);
                self.dirty = true;
            }
            "go" => self.go(rest),
            "home" => self.go(&home()),
            "back" => self.page_do("history.back()"),
            "forward" => self.page_do("history.forward()"),
            "new" => self.new_tab(),
            "tab" => self.pick(rest),
            "close" if self.tabs.iter().any(|t| t.target == rest) => {
                self.ask("", "Target.closeTarget", &format!("\"targetId\":{}", quote(rest)));
            }
            "type" if !page.is_empty() => {
                self.ask(&page, "Input.insertText", &format!("\"text\":{}", quote(rest)));
            }
            "key" if !page.is_empty() => {
                let (code, down, text) = if rest == "Enter" { (13, "keyDown", ",\"text\":\"\\r\"") } else { (8, "rawKeyDown", "") };
                let key = format!("\"key\":{0},\"code\":{0},\"windowsVirtualKeyCode\":{code},\"nativeVirtualKeyCode\":{code}", quote(rest));
                self.ask(&page, "Input.dispatchKeyEvent", &format!("\"type\":\"{down}\",{key}{text}"));
                self.ask(&page, "Input.dispatchKeyEvent", &format!("\"type\":\"keyUp\",{key}"));
                if rest == "Enter" {
                    self.looks = 0;
                    self.look = Some(Instant::now() + Duration::from_millis(500));
                }
            }
            "keep" if json::parse(rest.as_bytes()).is_some() => {
                let (to, new) = (folder().join("bookmarks.json"), folder().join("bookmarks.new"));
                if let Err(e) = std::fs::write(&new, rest).and_then(|()| std::fs::rename(&new, &to)) {
                    tracing::warn!("browser: the bookmarks could not be kept: {e}");
                }
            }
            _ => {}
        }
    }

    // --- The pad and the picture ---

    /// Whether the pointer is over the page, and not the bars.
    fn on_page(&self) -> bool {
        (self.view.0 as f32..self.view.1 as f32).contains(&self.pointer.1)
    }

    /// A pointer's act where the pointer is.
    fn mouse(&mut self, kind: &str, more: &str) {
        let (x, y) = self.pointer;
        let (session, y) = if self.on_page() { (self.page_session(), y - self.app.rows().0 as f32) } else { (self.bars_session(), y) };
        if let Some(session) = session {
            self.ask(&session, "Input.dispatchMouseEvent", &format!("\"type\":\"{kind}\",\"x\":{x:.1},\"y\":{y:.1}{more}"));
        }
    }

    fn pad_turn(&mut self, now: Instant) {
        let step = (now - self.stepped).as_secs_f32().min(0.05);
        if step < 0.012 {
            return;
        }
        self.stepped = now;
        let pad = {
            let mut p = lock(&PAD);
            let taken = *p;
            p.pressed = 0;
            taken
        };
        if !READY.load(Ordering::Acquire) {
            return;
        }
        let (pressed, over) = (pad.pressed, OVER.load(Ordering::Acquire));
        let [x, y, _, scroll] = pad.sticks;
        // The pointer: slow near the middle of the stick's way, fast at its end.
        if x != 0.0 || y != 0.0 {
            let speed = 60.0 + 460.0 * x.hypot(y).min(1.0).powi(2);
            self.pointer.0 = (self.pointer.0 + x * speed * step).clamp(0.0, WIDE as f32 - 2.0);
            self.pointer.1 = (self.pointer.1 - y * speed * step).clamp(0.0, HIGH as f32 - 2.0);
            (self.pointing, self.dirty) = (true, true);
            self.mouse("mouseMoved", "");
        }
        let cross = pad.held & (UP | DOWN | LEFT | RIGHT);
        let mut wheel = -scroll * scroll.abs() * 1500.0;
        if over == 0 {
            self.repeat = None;
            wheel += 700.0 * f32::from(i8::from(cross & DOWN != 0) - i8::from(cross & UP != 0));
        } else {
            // The cross picks: at the press, then again and again while held.
            let erase = over == 2 && pad.held & THIRD != 0;
            if pressed & (UP | DOWN | LEFT | RIGHT) != 0 || (over == 2 && pressed & THIRD != 0) {
                self.repeat = Some(now + Duration::from_millis(380));
                self.over_turn(pressed & (UP | DOWN | LEFT | RIGHT), over == 2 && pressed & THIRD != 0);
            } else if cross == 0 && !erase {
                self.repeat = None;
            } else if self.repeat.is_some_and(|t| now >= t) {
                self.repeat = Some(now + Duration::from_millis(75));
                self.over_turn(cross, erase);
            }
        }
        self.wheel += wheel * step;
        if self.wheel.abs() >= 2.0 {
            let by = std::mem::take(&mut self.wheel);
            // (Over the page wherever the pointer is, or over the list that is up.)
            let session = if over == 1 { self.bars_session() } else { self.page_session() };
            if let Some(session) = session {
                let (x, y) = (self.pointer.0, (self.pointer.1 - self.app.rows().0 as f32).clamp(100.0, 400.0));
                let at = format!("\"type\":\"mouseWheel\",\"x\":{x:.1},\"y\":{y:.1},\"deltaX\":0,\"deltaY\":{by:.1}");
                self.ask(&session, "Input.dispatchMouseEvent", &at);
            }
        }
        if pressed & CLICK != 0 {
            if over != 0 && !self.pointing {
                self.bars_do("ui.press()");
            } else {
                self.click();
            }
        }
        if pressed & BACK != 0 && over != 0 {
            self.bars_do("ui.hide()");
        }
        if over == 2 {
            for (button, script) in [(FOURTH, "ui.type(' ')"), (SHIFT, "ui.shift()"), (ENTER, "ui.enter()")] {
                if pressed & button != 0 {
                    self.bars_do(script);
                }
            }
            return;
        }
        if pressed & FOURTH != 0 && self.app == App::Web {
            self.bars_do("ui.address()");
            (self.pointing, self.dirty) = (false, true);
        }
        if over != 0 {
            return;
        }
        if self.app == App::Spotify {
            if pressed & FOURTH != 0 {
                self.page_do(SEARCH);
            }
            // With no bars, a page Spotify opened beside its own (a sign-in's) is left by the bumper.
            if pressed & BEFORE != 0
                && let Some(t) = self.page().filter(|t| !t.back)
                && self.tabs.iter().filter(|o| o.app == App::Spotify).count() > 1
            {
                let close = format!("\"targetId\":{}", quote(&t.target));
                self.ask("", "Target.closeTarget", &close);
                return;
            }
        }
        // (Not back to the empty page a tab starts on.)
        let back = self.page().is_some_and(|t| t.back);
        for (button, script) in [(THIRD, "location.reload()"), (BEFORE, "history.back()"), (AFTER, "history.forward()")] {
            if pressed & button != 0 && (button != BEFORE || back) {
                self.page_do(script);
            }
        }
    }

    /// The cross moves what is picked over the page; `erase` takes the last letter away.
    fn over_turn(&mut self, cross: u32, erase: bool) {
        if erase {
            self.bars_do("ui.erase()");
        }
        if cross != 0 {
            let way = |plus: u32, minus: u32| i32::from(cross & plus != 0) - i32::from(cross & minus != 0);
            let (x, y) = (way(RIGHT, LEFT), way(DOWN, UP));
            self.bars_do(&format!("ui.move({x},{})", if x != 0 { 0 } else { y }));
            if std::mem::take(&mut self.pointing) {
                self.dirty = true;
            }
        }
    }

    fn click(&mut self) {
        if !self.pointing {
            (self.pointing, self.dirty) = (true, true);
        }
        self.mouse("mouseMoved", "");
        self.mouse("mousePressed", ",\"button\":\"left\",\"buttons\":1,\"clickCount\":1");
        self.mouse("mouseReleased", ",\"button\":\"left\",\"clickCount\":1");
        if self.on_page() {
            (self.look, self.looks) = (Some(Instant::now() + Duration::from_millis(180)), 4);
        }
    }

    fn show(&mut self, now: Instant) {
        if !self.dirty || now - self.painted < PICTURES_APART || !READY.load(Ordering::Acquire) {
            return;
        }
        self.compose();
        (self.dirty, self.painted) = (false, now);
        larp_gpu::live::frame(WIDTH as u32, HEIGHT as u32, &self.out);
    }

    fn compose(&mut self) {
        let s = SCALE as usize;
        // (An app's ground, and not white, until its page has a picture.)
        let bare = self.app == App::Spotify && self.page_image.bgra.is_empty();
        let rows = if bare { 0..0 } else { self.view.0 as usize * s..self.view.1 as usize * s };
        let pointer = self.pointing.then_some(self.pointer);
        paint::together(&mut self.out, &self.bars_image, &self.page_image, self.app.rows().0 as usize * s, rows, pointer);
    }
}

/// A clear picture: the line of text under it (`crate::phonelayout`) shows.
fn clear() {
    larp_gpu::live::frame(WIDTH as u32, HEIGHT as u32, &vec![0; WIDTH * HEIGHT * 4]);
}

#[cfg(test)]
mod tests;
