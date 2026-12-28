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
//! - On Vehicles, what is chosen (+0x1e0): its first byte 0x23 for a car (0.4.0's own index at
//!   +0x1e8), 0x24 or 0x25 for a home's free space (the home's id, a u32 at +0x1e8, the space at
//!   +0x1f0). A home's cars are not in its group (their list holds something else): the chosen
//!   car's help names its home ("Waits in its space  ·  Southside House  ·  02"), and the ones
//!   seen are kept (`parked`).

#[cfg(windows)]
pub mod paint;
#[cfg(windows)]
pub mod pad;
#[cfg(windows)]
pub mod live;

/// The rc25 tabs across the top, and which 0.4.0 page each stands for.
pub const TABS: [&str; 5] = ["Listings", "My homes", "Garages", "Vehicles", "Settings"];

/// The list of things for sale shown last (Listings 0 or Garages 2): a page of one of them is
/// under it.
static FOR_SALE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Where a page belongs among rc25's tabs.
pub fn top_tab(p: &Page) -> Option<usize> {
    match p.title.as_str() {
        "Properties" | "Nearby" => {
            let t = match p.tab.and_then(|t| p.tabs.get(t)).map(String::as_str) {
                Some("Owned") => 1,
                Some("Garages") => 2,
                _ => 0,
            };
            if t != 1 {
                FOR_SALE.store(t, std::sync::atomic::Ordering::Relaxed);
            }
            Some(t)
        }
        "Vehicles" => Some(3),
        "Settings" => Some(4),
        _ if p.status == "For sale" => Some(FOR_SALE.load(std::sync::atomic::Ordering::Relaxed)),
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
    /// What is chosen on Vehicles.
    pub pick: Option<Pick>,
}

/// What 0.4.0 has chosen on its Vehicles page.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    /// A car, by 0.4.0's own index.
    Car(u64),
    /// A free space of the home with this id.
    Space { home: u32, space: u32 },
}

/// The homes' names by id (`listings.tsv` beside 0.4.0: id first, name last).
static HOMES: std::sync::OnceLock<std::collections::HashMap<u32, String>> = std::sync::OnceLock::new();

/// Reads the homes' names from `listings` (once).
pub fn homes_from(listings: &std::path::Path) {
    let text = std::fs::read_to_string(listings).unwrap_or_default();
    let _ = HOMES.set(homes(&text));
}

fn homes(text: &str) -> std::collections::HashMap<u32, String> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            let id = u32::from_str_radix(f.next()?.trim(), 16).ok()?;
            let name = f.next_back()?.trim();
            (!name.is_empty()).then(|| (id, name.to_string()))
        })
        .collect()
}

/// One choice of the Vehicles page as drawn: its home (group) and what it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub group: usize,
    /// The car's name, or `None` for the home's free space.
    pub car: Option<String>,
    pub line: String,
}

/// The cars seen parked at a home (home, car, their line), as the chosen car's help names it.
static PARKED: std::sync::Mutex<Vec<(String, String, String)>> = std::sync::Mutex::new(Vec::new());

/// The home a car's help names (its middle part), where it is one of `groups`.
fn home_in_help(help: &str, groups: &[Group]) -> Option<usize> {
    help.split('·').map(str::trim).find_map(|part| groups.iter().position(|g| g.name == part))
}

/// The Vehicles page's choices in the order drawn: by home, each one's cars, then its free space.
/// The chosen car's home is noted (`PARKED`).
pub fn vehicle_spots(p: &Page) -> Vec<Spot> {
    let Body::Vehicles(groups) = &p.body else { return Vec::new() };
    let mut parked = PARKED.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(p.pick, Some(Pick::Car(_))) && !p.chosen.is_empty() {
        parked.retain(|(_, car, _)| *car != p.chosen);
        if let Some(g) = home_in_help(&p.help, groups) {
            parked.push((groups[g].name.clone(), p.chosen.clone(), p.help.clone()));
        }
    }
    let mut out = Vec::new();
    for (g, group) in groups.iter().enumerate() {
        let mut cars: Vec<(String, String)> = group.cars.iter().filter(|(n, _)| !n.is_empty()).cloned().collect();
        for (_, car, line) in parked.iter().filter(|(home, _, _)| *home == group.name) {
            if !cars.iter().any(|(n, _)| n == car) {
                cars.push((car.clone(), line.clone()));
            }
        }
        let free = match group.count.split_once('/') {
            Some((a, b)) => a.trim().parse::<u32>().ok() < b.trim().parse::<u32>().ok(),
            None => false,
        };
        let picked_here = matches!(&p.pick, Some(Pick::Space { home, .. }) if HOMES.get().and_then(|h| h.get(home)) == Some(&group.name));
        out.extend(cars.into_iter().map(|(name, line)| Spot { group: g, car: Some(name), line }));
        if free || picked_here {
            out.push(Spot { group: g, car: None, line: String::new() });
        }
    }
    out
}

/// Which of `spots` 0.4.0 has chosen.
pub fn vehicle_chosen(p: &Page, spots: &[Spot]) -> Option<usize> {
    let Body::Vehicles(groups) = &p.body else { return None };
    match &p.pick {
        Some(Pick::Space { home, .. }) => {
            let name = HOMES.get().and_then(|h| h.get(home))?;
            let g = groups.iter().position(|g| g.name == *name)?;
            spots.iter().position(|s| s.group == g && s.car.is_none())
        }
        _ if !p.chosen.is_empty() => spots.iter().position(|s| s.car.as_deref() == Some(p.chosen.as_str())),
        _ => None,
    }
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
/// 0.4.0's choice that goes back to the list a home's page came from (Back does the same).
pub const GO_BACK: &str = "Go back";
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
            p.pick = match q(read, at + 0x1e0).map(|t| t as u8) {
                Some(0x23) => q(read, at + 0x1e8).map(Pick::Car),
                Some(0x24 | 0x25) => match (q(read, at + 0x1e8), q(read, at + 0x1f0)) {
                    (Some(home), Some(space)) => Some(Pick::Space { home: home as u32, space: space as u32 }),
                    _ => None,
                },
                _ => None,
            };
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
                .or_else(|| q(read, at + 0x1e8).map(|i| i as usize).filter(|i| *i < rows.len()))
                // Its "Go back" (to the list) is chosen with no label or help of its own.
                .or_else(|| (p.chosen.is_empty() && p.help.is_empty()).then(|| rows.iter().position(|r| r.label == GO_BACK)).flatten());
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

    #[test]
    fn the_homes_names_read_by_id() {
        let h = homes("# homestead listings 1\n28f9b969\t5\t00000000\t-1874.5\t-2074.7\t5.8\t40000\tSouthside House\nbad\n");
        assert_eq!(h.get(&0x28f9_b969).map(String::as_str), Some("Southside House"));
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn vehicles_go_by_home_with_the_car_s_home_from_its_help() {
        let group = |name: &str, count: &str, cars: Vec<(String, String)>| Group { name: name.into(), count: count.into(), cars };
        let p = Page {
            title: "Vehicles".into(),
            chosen: "'72 XL250 01".into(),
            help: "Waits in its space  ·  Southside House  ·  02".into(),
            pick: Some(Pick::Car(0)),
            body: Body::Vehicles(vec![
                group("Southside House", "1 / 2", vec![(String::new(), String::new()); 2]),
                group("Elsewhere", "1", vec![("'70 Ganado".into(), "Impounded".into())]),
                group("Hamlet Cottage", "0 / 1", vec![(String::new(), String::new())]),
            ]),
            ..Page::default()
        };
        let spots = vehicle_spots(&p);
        let shown: Vec<(usize, Option<&str>)> = spots.iter().map(|s| (s.group, s.car.as_deref())).collect();
        assert_eq!(shown, [(0, Some("'72 XL250 01")), (0, None), (1, Some("'70 Ganado")), (2, None)]);
        assert_eq!(vehicle_chosen(&p, &spots), Some(0));
        let ganado = Page { chosen: "'70 Ganado".into(), help: "Impounded  ·  Impound lot".into(), pick: Some(Pick::Car(1)), ..p.clone() };
        // The XL250 stays at Southside once seen there.
        let spots = vehicle_spots(&ganado);
        assert_eq!(spots.len(), 4);
        assert_eq!(vehicle_chosen(&ganado, &spots), Some(2));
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
