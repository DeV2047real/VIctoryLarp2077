//! [nvfix] Homestead classic: Homestead 0.4.0's menu shown with rc25's look. This part reads 0.4.0's
//! page (the third argument of its painter, `hs040`) into a `Page`, through a reader of the title's
//! memory, so the same code reads the game and a snapshot written while recording (`state-NNNN.bin`).
//!
//! The page, as 0.4.0 (sha256 95d7ec30…) lays it out; each text a Rust `String` (capacity, pointer,
//! length), each list a `Vec` (capacity, pointer, length):
//! - +0x18 title, +0x30 status, +0x50 tabs (0x30 each), +0x68 the chosen row's label, +0x80 its help,
//!   +0xa0 actions (0x58 each: label, its key as a `&str` at +0x48), +0xb8 money.
//! - The card: +0x100 name, +0x118 its lines, +0x148 facts (0x38 each: label, value), +0x190 picture.
//! - +0x1b0 the body: `0x8000000000000000` vehicles (groups at +0x1b8, 0x50 each: name, count, cars at
//!   +0x30, 0x?? each: name, status); `0x8000000000000001` a quick wheel (choices at +0x1b8, laid out
//!   as rows); else a list: notes at +0x1b0, rows at +0x1c8 (0xd0 each: label, line at +0x18, picture
//!   at +0x38, value at +0x68 or, behind a tag there, at +0x70) in the order shown; the chosen row is
//!   the one labelled as +0x68 or as the card, else +0x1e8 (Settings); +0x248 the chosen tab.

#[cfg(windows)]
pub mod paint;
#[cfg(windows)]
pub mod pad;
#[cfg(windows)]
pub mod live;

/// The rc25 tabs across the top, and which 0.4.0 page each stands for.
pub const TABS: [&str; 5] = ["Listings", "My homes", "Garages", "Vehicles", "Settings"];

/// Where a page belongs among rc25's tabs.
pub fn top_tab(p: &Page) -> Option<usize> {
    match p.title.as_str() {
        "Properties" | "Nearby" => match p.tab.and_then(|t| p.tabs.get(t)).map(String::as_str) {
            Some("Owned") => Some(1),
            Some("Garages") => Some(2),
            _ => Some(0),
        },
        "Vehicles" => Some(3),
        "Settings" => Some(4),
        _ if p.status == "For sale" => Some(0),
        _ if p.card.is_some() => Some(1),
        _ => None,
    }
}

/// Properties and Nearby: rc25's listing cards.
pub fn is_grid(p: &Page) -> bool {
    matches!(p.title.as_str(), "Properties" | "Nearby")
}


/// Reads `len` bytes at an address of the title's memory, `None` where not all are readable.
pub type Read<'a> = &'a dyn Fn(usize, usize) -> Option<Vec<u8>>;

/// One page of 0.4.0's menu.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Page {
    pub title: String,
    pub status: String,
    pub tabs: Vec<String>,
    pub tab: Option<usize>,
    /// The chosen row's label and its help.
    pub chosen: String,
    pub help: String,
    pub actions: Vec<Action>,
    pub money: String,
    pub card: Option<Card>,
    pub body: Body,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Action {
    pub label: String,
    /// The key or button 0.4.0 shows for it ("A", "Y"), where it has one.
    pub key: String,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Card {
    pub name: String,
    pub lines: Vec<String>,
    pub facts: Vec<(String, String)>,
    pub picture: String,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Row {
    pub label: String,
    pub line: String,
    pub value: String,
    pub picture: String,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub count: String,
    pub cars: Vec<(String, String)>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub enum Body {
    #[default]
    Unknown,
    Wheel(Vec<Row>),
    Vehicles(Vec<Group>),
    List { notes: Vec<String>, rows: Vec<Row>, chosen: Option<usize> },
}

const VEHICLES: u64 = 0x8000_0000_0000_0000;
const BORROWED: u64 = 0x8000_0000_0000_0000;
const WHEEL: u64 = 0x8000_0000_0000_0001;
/// The most elements a list of the page is read with.
const MOST: usize = 512;

fn q(read: Read, at: usize) -> Option<u64> {
    read(at, 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()))
}

/// The `String` at `at`, if it is one, or the `Cow<str>` there, whose borrowed form marks the
/// capacity `BORROWED`.
pub fn text(read: Read, at: usize) -> Option<String> {
    let (cap, ptr, len) = (q(read, at)?, q(read, at + 8)? as usize, q(read, at + 16)?);
    let cap = if cap == BORROWED && len < 1 << 20 { len } else { cap };
    // No text of the page is near this long: a longer one is not a `String` (or is being changed).
    if len > cap || len > 1 << 16 || cap >= 1 << 40 {
        return None;
    }
    if len == 0 {
        return Some(String::new());
    }
    String::from_utf8(read(ptr, len as usize)?).ok()
}

/// The `&str` at `at` (pointer, length), or nothing.
fn static_text(read: Read, at: usize) -> String {
    let (Some(ptr), Some(len)) = (q(read, at), q(read, at + 8)) else { return String::new() };
    if ptr == 0 || len == 0 || len > 64 {
        return String::new();
    }
    read(ptr as usize, len as usize).and_then(|b| String::from_utf8(b).ok()).unwrap_or_default()
}

/// The `String` at `at`, or nothing.
fn text_or(read: Read, at: usize) -> String {
    text(read, at).unwrap_or_default()
}

/// The elements of the `Vec` at `at`, `size` bytes each: their addresses.
fn elements(read: Read, at: usize, size: usize) -> Vec<usize> {
    let (Some(cap), Some(ptr), Some(len)) = (q(read, at), q(read, at + 8), q(read, at + 16)) else { return Vec::new() };
    if len > cap || len as usize > MOST || cap >= 1 << 40 {
        return Vec::new();
    }
    (0..len as usize).map(|i| ptr as usize + i * size).collect()
}

fn texts(read: Read, at: usize) -> Vec<String> {
    elements(read, at, 0x18).into_iter().filter_map(|e| text(read, e)).collect()
}

/// A value 0.4.0 keeps as an enum: the text itself, or a tag with the text after it.
fn value(read: Read, at: usize) -> String {
    match q(read, at) {
        Some(tag) if tag >= VEHICLES => text_or(read, at + 8),
        _ => text_or(read, at),
    }
}

/// The rows of the `Vec` at `at`.
fn rows(read: Read, at: usize) -> Vec<Row> {
    elements(read, at, 0xd0)
        .into_iter()
        .map(|r| Row { label: text_or(read, r), line: text_or(read, r + 0x18), picture: text_or(read, r + 0x38), value: value(read, r + 0x68) })
        .collect()
}

/// The page at `at`.
pub fn page(read: Read, at: usize) -> Page {
    let mut p = Page {
        title: text_or(read, at + 0x18),
        status: text_or(read, at + 0x30),
        tabs: elements(read, at + 0x50, 0x30).into_iter().filter_map(|e| text(read, e)).collect(),
        chosen: text_or(read, at + 0x68),
        help: text_or(read, at + 0x80),
        actions: elements(read, at + 0xa0, 0x58)
            .into_iter()
            .map(|e| Action { label: text_or(read, e), key: static_text(read, e + 0x48) })
            .collect(),
        money: text_or(read, at + 0xb8),
        ..Page::default()
    };
    let card = || Card {
        name: text_or(read, at + 0x100),
        lines: texts(read, at + 0x118),
        facts: elements(read, at + 0x148, 0x38).into_iter().map(|e| (text_or(read, e), text_or(read, e + 0x18))).collect(),
        picture: text_or(read, at + 0x190),
    };
    match q(read, at + 0x1b0) {
        Some(WHEEL) => p.body = Body::Wheel(rows(read, at + 0x1b8)),
        Some(VEHICLES) => {
            p.card = Some(card());
            p.body = Body::Vehicles(
                elements(read, at + 0x1b8, 0x50)
                    .into_iter()
                    .map(|g| Group {
                        name: text_or(read, g),
                        count: text_or(read, g + 0x18),
                        cars: elements(read, g + 0x30, 0x30).into_iter().map(|c| (text_or(read, c), text_or(read, c + 0x18))).collect(),
                    })
                    .collect(),
            );
        }
        Some(_) => {
            p.card = Some(card());
            let rows = rows(read, at + 0x1c8);
            let chosen = rows
                .iter()
                .position(|r| !r.label.is_empty() && r.label == p.chosen)
                // Lists of homes: rows in the order shown, the highlighted one on the card.
                .or_else(|| {
                    let name = p.card.as_ref().map(|k| k.name.as_str()).unwrap_or("");
                    rows.iter().position(|r| !name.is_empty() && r.label == name)
                })
                .or_else(|| q(read, at + 0x1e8).map(|i| i as usize).filter(|i| *i < rows.len()));
            p.body = Body::List { notes: texts(read, at + 0x1b0), rows, chosen };
            if !p.tabs.is_empty() {
                p.tab = q(read, at + 0x248).map(|t| t as usize).filter(|t| *t < p.tabs.len());
            }
        }
        None => {}
    }
    if p.card.as_ref().is_some_and(|c| c.name.is_empty() && c.facts.is_empty()) {
        p.card = None;
    }
    p
}

#[cfg(test)]
/// The regions of a snapshot file (`LARPSNAP`, then address, length and bytes for each).
pub fn regions(file: &[u8]) -> Option<Vec<(usize, Vec<u8>)>> {
    let mut rest = file.strip_prefix(b"LARPSNAP")?;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let at = u64::from_le_bytes(rest.get(..8)?.try_into().ok()?) as usize;
        let len = u64::from_le_bytes(rest.get(8..16)?.try_into().ok()?) as usize;
        out.push((at, rest.get(16..16 + len)?.to_vec()));
        rest = &rest[16 + len..];
    }
    out.sort_by_key(|r| r.0);
    Some(out)
}

#[cfg(test)]
/// A reader of a snapshot's regions.
pub fn reader(regions: &[(usize, Vec<u8>)]) -> impl Fn(usize, usize) -> Option<Vec<u8>> + '_ {
    move |at, len| {
        let i = regions.partition_point(|r| r.0 <= at);
        regions[..i].iter().rev().take(64).find_map(|(base, bytes)| {
            let from = at - base;
            bytes.get(from..from + len).map(<[u8]>::to_vec)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A little memory: words and texts placed at addresses.
    #[derive(Default)]
    struct Memory(HashMap<usize, u8>, usize);

    impl Memory {
        fn put(&mut self, at: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
        fn word(&mut self, at: usize, v: u64) {
            self.put(at, &v.to_le_bytes());
        }
        /// A `String` at `at` holding `s`, its bytes kept on a heap above 0x90_0000.
        fn string(&mut self, at: usize, s: &str) {
            let heap = 0x90_0000 + self.1;
            self.1 += s.len() + 16;
            self.put(heap, s.as_bytes());
            self.word(at, s.len() as u64);
            self.word(at + 8, heap as u64);
            self.word(at + 16, s.len() as u64);
        }
        fn vec(&mut self, at: usize, ptr: usize, len: usize) {
            self.word(at, len as u64);
            self.word(at + 8, ptr as u64);
            self.word(at + 16, len as u64);
        }
        fn read(&self, at: usize, len: usize) -> Option<Vec<u8>> {
            (at..at + len).map(|a| self.0.get(&a).copied()).collect()
        }
    }

    const AT: usize = 0x10_0000;

    fn settings() -> Memory {
        let mut m = Memory::default();
        for o in (0..0x300).step_by(8) {
            m.word(AT + o, 0);
        }
        m.string(AT + 0x18, "Settings");
        m.vec(AT + 0x50, 0x20_0000, 2);
        m.string(0x20_0000, "General");
        m.string(0x20_0030, "Parking");
        m.string(AT + 0x68, "Quick warp");
        m.string(AT + 0x80, "Go to a home from its page.");
        m.vec(AT + 0xa0, 0x21_0000, 1);
        m.string(0x21_0000, "Select");
        m.put(0x95_0000, b"A");
        m.word(0x21_0048, 0x95_0000);
        m.word(0x21_0050, 1);
        m.string(AT + 0xb8, "$0");
        m.vec(AT + 0x1b0, 8, 0);
        m.vec(AT + 0x1c8, 0x22_0000, 2);
        m.string(0x22_0000, "Homestead key");
        m.word(0x22_0068, 0x8000_0000_0000_0004);
        m.string(0x22_0070, "H");
        m.string(0x22_00d0, "Quick warp");
        m.string(0x22_00d0 + 0x68, "Off");
        m.vec(AT + 0x1c8, 0x22_0000, 3);
        m.put(0x96_0000, b"Map icons");
        m.word(0x22_01a0, BORROWED);
        m.word(0x22_01a8, 0x96_0000);
        m.word(0x22_01b0, 9);
        m.word(AT + 0x248, 1);
        m
    }

    #[test]
    fn a_settings_page_reads_with_its_rows_values_and_tab() {
        let m = settings();
        let p = page(&|a, l| m.read(a, l), AT);
        assert_eq!(p.title, "Settings");
        assert_eq!(p.tabs, ["General", "Parking"]);
        assert_eq!(p.tab, Some(1));
        assert_eq!(p.actions, [Action { label: "Select".into(), key: "A".into() }]);
        assert_eq!(p.money, "$0");
        let Body::List { rows, chosen, .. } = p.body else { panic!("{:?}", p.body) };
        assert_eq!(rows.iter().map(|r| (r.label.as_str(), r.value.as_str())).collect::<Vec<_>>(), [("Homestead key", "H"), ("Quick warp", "Off"), ("Map icons", "")]);
        assert_eq!(chosen, Some(1));
    }

    #[test]
    fn the_quick_wheel_reads_its_choices() {
        let mut m = settings();
        m.string(AT + 0x18, "Homestead");
        m.word(AT + 0x1b0, WHEEL);
        m.vec(AT + 0x1b8, 0x23_0000, 2);
        m.string(0x23_0000, "Hamlet Cottage");
        m.string(0x23_0068, "2.5 km");
        m.string(0x23_00d0, "Properties");
        m.string(0x23_00d0 + 0x68, "");
        let p = page(&|a, l| m.read(a, l), AT);
        let Body::Wheel(choices) = &p.body else { panic!("{:?}", p.body) };
        assert_eq!(choices.iter().map(|r| (r.label.as_str(), r.value.as_str())).collect::<Vec<_>>(), [("Hamlet Cottage", "2.5 km"), ("Properties", "")]);
        assert_eq!(p.card, None);
    }

    #[test]
    fn a_snapshot_file_reads_back() {
        let mut file = b"LARPSNAP".to_vec();
        for (at, bytes) in [(0x2000usize, b"world".to_vec()), (0x1000, b"hello".to_vec())] {
            file.extend_from_slice(&(at as u64).to_le_bytes());
            file.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            file.extend_from_slice(&bytes);
        }
        let r = regions(&file).unwrap();
        let read = reader(&r);
        assert_eq!(read(0x1001, 3).as_deref(), Some(&b"ell"[..]));
        assert_eq!(read(0x2000, 5).as_deref(), Some(&b"world"[..]));
        assert_eq!(read(0x1003, 5), None);
    }

    /// The pages of a recorded run, printed: `HS040_SNAPS=<larp-draws run folder>`.
    #[test]
    #[ignore]
    fn recorded_pages() {
        let dir = std::env::var("HS040_SNAPS").expect("HS040_SNAPS");
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bin")).collect();
        names.sort();
        for bin in names {
            let head = std::fs::read_to_string(bin.with_extension("txt")).unwrap_or_default();
            let Some(at) = head.split("@ 0x").nth(1).and_then(|s| usize::from_str_radix(s.split(',').next()?, 16).ok()) else { continue };
            let r = regions(&std::fs::read(&bin).unwrap()).unwrap();
            let read = reader(&r);
            let p = page(&read, at);
            if std::env::var_os("HS040_BRIEF").is_some() {
                let kind = match &p.body { Body::Wheel(_) => "wheel", Body::Vehicles(_) => "vehicles", Body::List { .. } => "list", Body::Unknown => "?" };
                println!("{} {:?} status {:?} tab {:?} {:?} chosen {:?} {} -> {:?}", bin.file_name().unwrap().to_string_lossy(), p.title, p.status, p.tab, p.tabs, p.chosen, kind, top_tab(&p));
            } else {
                println!("{} {:#?}", bin.file_name().unwrap().to_string_lossy(), p);
            }
        }
    }
}
