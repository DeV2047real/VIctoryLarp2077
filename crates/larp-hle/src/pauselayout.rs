//! [nvfix] The pause menu's rows of ours, put in its layout before the title reads it.
//!
//! The pause menu is the UI screen `SCRN_PauseMenu`, a binary layout ([`crate::rbf`]) the title
//! opens from memory as `memory:$<address 16 hex>,<length>,<owned>:` through
//! `rage::fiDevice::GetDevice` and then the memory device, which reads the address and length
//! back out of that same text. Its rows are `rage__fwuiPanel` items named
//! `PREFAB_List_Item_<what>`. When the screen passes [`swap`], two copies of the Settings row go
//! in after it, with icons of their own ([`vector_icon`]), labelled with our text keys
//! ([`OPTIONS_KEY`], [`EXIT_KEY`], whose hashes
//! `crate::pausemenu` answers with our text) and without Settings' flow link, and the path is
//! rewritten in place to the changed copy (same length). `crate::pausemenu` then finds the
//! built rows by their labels and takes A on them.

use std::ffi::c_char;
use std::sync::Mutex;

use crate::rbf::{self, Attr, Element, Node};

/// Our rows' text keys (`crate::pausemenu::OPTIONS` and `EXIT` are their hashes).
pub const OPTIONS_KEY: &str = "LARP_PM_OPTIONS";
pub const EXIT_KEY: &str = "LARP_PM_EXIT";
/// The Achievements row, before Settings: only while Meritline (merged build) is loaded, which
/// opens its page when the row is pressed (`crate::pausemenu`).
pub const ACHIEVEMENTS_KEY: &str = "LARP_PM_ACHIEVEMENTS";
/// The Homestead row, after Settings: only while Homestead 0.4.0 is loaded with rc25's look, which
/// opens its menu when the row is pressed (`crate::pausemenu`). It has the user's house icon.
pub const HOMESTEAD_KEY: &str = "LARP_PM_HOMESTEAD";

/// The screen's row we copy, and what is changed in each copy.
const SETTINGS_ROW: &[u8] = b"PREFAB_List_Item_Settings";
const SETTINGS_LABEL: &[u8] = b"PM_INDX_SET";
/// The screen's name, checked before the file is read in full.
const SCREEN: &[u8] = b"SCRN_PauseMenu";
const PREFIX: &[u8] = b"memory:$";

/// Texts swapped in a copy (without their NULs): the row's name and its label.
fn swaps(key: &str) -> Vec<(&'static [u8], Vec<u8>)> {
    let name: &[u8] = match key {
        OPTIONS_KEY => b"PREFAB_List_Item_LarpOptions",
        ACHIEVEMENTS_KEY => b"PREFAB_List_Item_LarpAchievements",
        HOMESTEAD_KEY => b"PREFAB_List_Item_LarpHomestead",
        _ => b"PREFAB_List_Item_LarpExit",
    };
    vec![(SETTINGS_ROW, name.to_vec()), (SETTINGS_LABEL, key.as_bytes().to_vec())]
}

/// Our rows' icons, as SVG path data in a box of [`ICON_BOX`]: for the title's `UIPath`, so
/// nothing but the commands its own layouts use (M, H, V, C, Z: a slanted line is a flat C) and
/// no longer than the longest there (1,005 characters).
const ICON_BOX: f64 = 128.0;
const OPTIONS_ICON: &str = "M89 52C89 52 94 46 94 46C94 46 82 34 82 34C82 34 76 39 76 39C75 39 74 38 73 38V30H55V38C54 38 5\
     3 39 52 39C52 39 46 34 46 34C46 34 34 46 34 46C34 46 39 52 39 52C39 53 38 54 38 55H30V73H38C38 \
     74 39 75 39 76C39 76 34 82 34 82C34 82 46 94 46 94C46 94 52 89 52 89C53 89 54 90 55 90V98H73V90\
     C74 90 75 89 76 89C76 89 82 94 82 94C82 94 94 82 94 82C94 82 89 76 89 76C89 75 90 74 90 73H98V5\
     5H90C90 54 89 53 89 52ZM64 80C55 80 48 73 48 64C48 55 55 48 64 48C73 48 80 55 80 64C80 73 73 8\
     0 64 80ZM115 39C115 39 119 36 119 36C119 36 100 28 100 28C100 28 104 24 104 24C93 13 79 8 64 8C\
     33 8 8 33 8 64C8 73 10 81 13 89C13 89 9 92 9 92C9 92 28 100 28 100C28 100 24 104 24 104C35 115 \
     49 120 64 120C95 120 120 95 120 64C120 55 118 47 115 39ZM64 110C52 110 40 106 31 97C31 97 28 10\
     0 28 100C28 100 26 80 26 80C26 80 22 83 22 83C19 77 18 71 18 64C18 38 38 18 64 18C76 18 88 22 9\
     7 31C97 31 100 28 100 28C100 28 102 48 102 48C102 48 106 45 106 45C109 51 110 57 110 64C110 90 \
     90 110 64 110Z";
const EXIT_ICON: &str = "M114 51H82C81 51 81 50 81 49V42C81 41 80 41 80 41C79 40 78 40 78 41C78 41 63 53 63 53C62 53 62 \
     53 62 53C62 53 61 53 61 52V30C61 29 61 29 60 28C60 28 36 16 36 16C36 16 36 16 36 15C36 15 36 1\
     5 37 15H84C85 15 86 16 86 16V44C86 45 86 45 87 45H92C93 45 94 45 94 44V8C94 8 93 7 92 7H14C13 \
     7 12 8 12 8V101C12 102 13 103 14 103H24C25 103 25 103 26 103C26 103 59 121 59 121C60 121 60 12\
     1 61 121C61 120 61 120 61 119V105C61 104 62 103 63 103H92C93 103 94 102 94 101V71C94 70 93 69 9\
     2 69H87C86 69 86 70 86 71V93C86 94 85 95 84 95H63C62 95 61 94 61 93V62C61 62 62 62 62 61C62 61 \
     62 61 63 62C63 62 78 74 78 74C78 74 79 74 80 74C80 74 81 73 81 73V65C81 64 81 64 82 64H114C115 \
     64 116 63 116 62V52C116 52 115 51 114 51Z";
/// The user's trophy (achievement.svg), fitted to the box.
const ACHIEVEMENTS_ICON: &str = "M80 106V101C80 99 78 98 77 98H51C50 98 48 99 48 101V106H80ZM113 23C113 19 110 16 106 16H98C98 1\
     5 98 15 99 14C100 11 100 8 96 8H32C28 8 28 11 29 14C30 15 30 15 30 16H22C18 16 15 19 15 23V42C1\
     5 48 17 54 21 57C25 61 30 64 36 64H37C40 73 46 79 57 81C57 81 56 95 56 95H72C72 95 71 81 71 81C8\
     2 79 88 73 91 64H92C98 64 103 61 107 57C111 54 113 48 113 42V23ZM35 57C31 57 28 56 25 53C22 50 2\
     1 47 21 42V23C21 22 21 22 22 22H32C32 26 32 29 33 36C33 44 33 51 35 57ZM82 34C83 34 83 35 83 35C\
     83 35 74 44 74 44C74 44 76 56 76 56C76 56 76 57 75 57C75 57 64 51 64 51C64 51 53 57 53 57C53 5\
     7 52 56 52 56C52 56 54 44 54 44C54 44 45 35 45 35C45 35 45 34 46 34C46 34 58 32 58 32C58 32 63 2\
     1 63 21C64 20 64 20 65 21C65 21 70 32 70 32C70 32 82 34 82 34ZM107 23V42C107 47 106 50 103 53C10\
     0 56 97 57 93 57C95 51 95 44 95 36C96 29 96 26 96 22H106C107 22 107 22 107 23ZM92 114V113C92 11\
     1 91 109 89 109H39C37 109 36 111 36 113V114C36 115 35 117 34 119V120H35H93H94V119C93 117 92 11\
     5 92 114Z";
/// The user's house (Home.svg), fitted to the box: Homestead's row, in place of its own icon.
const HOME_ICON: &str = "M82 112H98C101 112 103 110 103 107V64C103 64 64 36 64 36C64 36 25 64 25 64V107C25 110 27 112 3\
     0 112H46C48 112 49 110 49 109V85C49 84 50 82 52 82H76C77 82 79 84 79 85V109C79 110 80 112 82 112\
     ZM117 53C117 53 106 46 106 46V29C106 27 105 25 103 25H93C91 25 89 27 89 29V33C89 33 67 17 67 17C\
     65 16 62 16 60 17C60 17 11 53 11 53C9 55 8 58 9 60C11 64 15 65 18 63C18 63 64 30 64 30C64 30 11\
     0 63 110 63C111 64 112 64 113 64C115 64 117 63 118 61C120 58 119 55 117 53Z";
/// The colour of an icon on the picked row.
const FOCUSED_COLOUR: &str = "COLOR_TEXT_DARK_EMPHASIS_HIGH";
/// Homestead's row.
const HOMESTEAD_ROW: &[u8] = b"Homestead_Properties";
/// An icon's side in the row (the title's own are in a panel of this size).
const ICON_SIZE: f64 = 64.0;

/// Elements as the title's files have them: a text (with its NUL), a number, a structure.
fn with_text(name: &[u8], text: &str) -> Node {
    let mut t = text.as_bytes().to_vec();
    t.push(0);
    structure(name, Vec::new(), vec![Node::Text(t)])
}

fn number(name: &[u8], value: f64) -> Node {
    let value = value.to_le_bytes().to_vec();
    Node::Element(Element { name: name.to_vec(), kind: 4, value, a: 0, b: 0, attrs: Vec::new(), kids: Vec::new() })
}

fn structure(name: &[u8], attrs: Vec<Attr>, kids: Vec<Node>) -> Node {
    Node::Element(Element { name: name.to_vec(), kind: 0, value: Vec::new(), a: 0, b: 0, attrs, kids })
}

/// The row's picture `e` (the Settings icon's `UIImage`, or the one shown while the row is
/// picked) made a `UIPath` of `data`, as the title's weapon wheel has them. Its name and
/// bindings stay: by those the row shows one or the other and colours it like its label. False
/// for any other element, which is left alone.
fn vector_icon(e: &mut Element, data: &str) -> bool {
    // the Settings row's pictures (by texture), or another mod's (Homestead's, drawn of rectangles) by name
    let focused = match (e.child(b"Texture").and_then(Element::text), e.child(b"Name").and_then(Element::text)) {
        (Some(b"index_settings"), _) => false,
        (Some(b"index_settings_focus"), _) => true,
        (None, Some(b"IMG_Icon")) => false,
        (None, Some(b"IMG_Icon_Focused")) => true,
        _ => return false,
    };
    // On the picked row the title's own icons and labels are #20202C, not black: the palette's dark text of high
    // emphasis (the one its styles use most), not of extra high (black).
    let colour = if focused { FOCUSED_COLOUR } else { "COLOR_TEXT_LIGHT_EMPHASIS_XHIGH" };
    let Some(class) = e.attrs.iter_mut().find(|a| a.name == b"type") else { return false };
    let nul = match class.value.as_slice() {
        b"UIImage" | b"rage__fwuiPanel" => &b""[..],
        b"UIImage\0" | b"rage__fwuiPanel\0" => b"\0",
        _ => return false,
    };
    class.value = [b"UIPath", nul].concat();
    e.kids.retain(|k| {
        !matches!(k, Node::Element(c) if [&b"LayoutParams"[..], b"TextureDictionary", b"Texture", b"Color", b"Children", b"Alpha"].contains(&c.name.as_slice()))
    });
    if e.child(b"SpecializedLayoutParams").is_none() {
        let class = Attr { name: b"type".to_vec(), kind: 6, value: [&b"rage__fwuiStretchParams"[..], nul].concat() };
        e.kids.push(structure(b"SpecializedLayoutParams", vec![class], Vec::new()));
    }
    let layout = vec![
        number(b"width", ICON_SIZE),
        number(b"height", ICON_SIZE),
        with_text(b"widthContentMode", "CONTENT_MODE_RAW"),
        with_text(b"heightContentMode", "CONTENT_MODE_RAW"),
        with_text(b"horizontalAlignment", "HALIGN_CENTER"),
        with_text(b"verticalAlignment", "VALIGN_CENTER"),
    ];
    e.kids.insert(0, structure(b"LayoutParams", Vec::new(), layout));
    // The path scaled to that size, as there.
    for k in &mut e.kids {
        if let Node::Element(c) = k
            && c.name == b"SpecializedLayoutParams"
            && c.child(b"Stretch").is_none()
        {
            c.kids.push(with_text(b"Stretch", "FILL"));
        }
    }
    let side = |name: &[u8]| Attr { name: name.to_vec(), kind: 4, value: ICON_BOX.to_le_bytes().to_vec() };
    e.kids.extend([
        with_text(b"Color", colour),
        with_text(b"Data", data),
        structure(b"ContentSize", vec![side(b"x"), side(b"y")], Vec::new()),
    ]);
    true
}

/// [`vector_icon`] on every picture in `e` and below; how many were.
fn vector_icons(e: &mut Element, data: &str) -> usize {
    if vector_icon(e, data) {
        return 1;
    }
    e.kids.iter_mut().map(|k| if let Node::Element(c) = k { vector_icons(c, data) } else { 0 }).sum()
}

/// In `e` and below: texts swapped as `swaps` gives, and every `FlowOp` (where Settings goes on
/// A) taken out.
fn rework(e: &mut Element, swaps: &[(&[u8], Vec<u8>)]) {
    e.kids.retain(|k| !matches!(k, Node::Element(c) if c.name == b"FlowOp"));
    for k in &mut e.kids {
        match k {
            Node::Text(t) => {
                let bare = t.strip_suffix(&[0]).unwrap_or(t);
                if let Some((_, to)) = swaps.iter().find(|(from, _)| *from == bare) {
                    let mut new = to.clone();
                    new.push(0);
                    *t = new;
                }
            }
            Node::Element(c) => rework(c, swaps),
        }
    }
}

/// Whether `e` is the Settings row: an item named [`SETTINGS_ROW`].
fn is_settings_row(e: &Element) -> bool {
    e.name == b"Item" && e.child(b"Name").and_then(Element::text) == Some(SETTINGS_ROW)
}

/// Whether `node` is a row another mod added: an item whose name is none of the title's
/// (`PREFAB_...`, `PRE_...`), as Homestead's `Homestead_Properties`.
fn is_added_row(node: &Node) -> bool {
    let Node::Element(e) = node else { return false };
    e.name == b"Item"
        && e.child(b"Name").and_then(Element::text).is_some_and(|n| !n.starts_with(b"PREFAB_") && !n.starts_with(b"PRE_"))
}

/// A copy of the Settings row `e` as ours for `key`, with `icon`.
fn our_row(e: &Element, key: &str, icon: &str) -> Node {
    let mut row = e.clone();
    rework(&mut row, &swaps(key));
    if vector_icons(&mut row, icon) != 2 {
        tracing::warn!(key, "pause menu: the row's pictures are not as expected; an icon may be the title's");
    }
    Node::Element(row)
}

/// Puts our two rows after the Settings row (and rows other mods put after it) in the list
/// holding it, with `achievements` the Achievements row before it and with `homestead` the
/// Homestead row first after it; how many lists had one.
fn insert(kids: &mut Vec<Node>, achievements: bool, homestead: bool) -> usize {
    let mut done = 0;
    let mut i = 0;
    while i < kids.len() {
        if let Node::Element(e) = &kids[i]
            && is_settings_row(e)
        {
            let mut rows = vec![our_row(e, OPTIONS_KEY, OPTIONS_ICON), our_row(e, EXIT_KEY, EXIT_ICON)];
            if homestead {
                rows.insert(0, our_row(e, HOMESTEAD_KEY, HOME_ICON));
            }
            let added = rows.len();
            if achievements {
                let row = our_row(e, ACHIEVEMENTS_KEY, ACHIEVEMENTS_ICON);
                kids.insert(i, row);
                i += 1;
            }
            // after the rows other mods put after Settings (Homestead's), so theirs keep their place
            let mut at = i + 1;
            while kids.get(at).is_some_and(is_added_row) {
                if let Node::Element(row) = &mut kids[at]
                    && row.child(b"Name").and_then(Element::text) == Some(HOMESTEAD_ROW)
                    && vector_icons(row, HOME_ICON) != 2
                {
                    tracing::warn!("pause menu: Homestead's row pictures are not as expected; its icon may be its own");
                }
                at += 1;
            }
            kids.splice(at..at, rows);
            done += 1;
            i = at + added;
            continue;
        }
        if let Node::Element(e) = &mut kids[i] {
            done += insert(&mut e.kids, achievements, homestead);
        }
        i += 1;
    }
    done
}

/// The pause screen `bytes` with our rows in it; `None` for any other file, or a pause screen
/// not as expected (no Settings row, or more than one).
pub fn edit(bytes: &[u8]) -> Option<Vec<u8>> {
    edit_with(bytes, crate::pausemenu::achievements_ready(), crate::pausemenu::homestead_ready())
}

fn edit_with(bytes: &[u8], achievements: bool, homestead: bool) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"RBF0") || !bytes.windows(SCREEN.len()).any(|w| w == SCREEN) {
        return None;
    }
    let mut doc = rbf::parse(bytes)?;
    if insert(&mut doc.kids, achievements, homestead) != 1 {
        return None;
    }
    rbf::write(&doc)
}

/// The address, length and owned flag in a memory path.
fn memory_path(path: &[u8]) -> Option<(usize, usize, &[u8])> {
    let rest = std::str::from_utf8(path.strip_prefix(PREFIX)?).ok()?;
    let mut parts = rest.splitn(3, ',');
    let at = parts.next()?;
    if at.len() != 16 {
        return None;
    }
    let at = usize::from_str_radix(at, 16).ok()?;
    let len = parts.next()?.parse::<usize>().ok()?;
    let owned = parts.next()?.as_bytes();
    (at != 0 && len != 0).then_some((at, len, owned))
}

/// Our copy of a screen, kept for the run: the title's bytes it was made from and the changed
/// bytes (never freed: the title reads it while the screen is open).
struct Made {
    from: Vec<u8>,
    to: &'static [u8],
}

static MADE: Mutex<Vec<Made>> = Mutex::new(Vec::new());
/// The most different screens made in a run (the pause menu's, the phone's, the map's and the weapon wheel's are expected).
const MADE_LIMIT: usize = 8;
/// The largest file looked at.
const LARGEST: usize = 4 << 20;

/// `len` bytes at `at`, read through the kernel; `None` where any is unreadable.
fn copy(at: usize, len: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out = vec![0u8; len];
    let mut done = 0usize;
    // SAFETY: into our vector of that length; the kernel checks the source.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const std::ffi::c_void, out.as_mut_ptr().cast(), len, &mut done) };
    (ok != 0 && done == len).then_some(out)
}

/// Whether `len` bytes at `at` are in memory we may write.
fn writable(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualQuery,
    };
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: into our struct of its size.
    let n = unsafe { VirtualQuery(at as *const std::ffi::c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    n != 0
        && info.State == MEM_COMMIT
        && info.Protect & (PAGE_READWRITE | PAGE_EXECUTE_READWRITE) != 0
        && at + len <= info.BaseAddress as usize + info.RegionSize
}

/// The changed screen for the title's `bytes`, made once by `change`.
fn made_for(bytes: Vec<u8>, change: fn(&[u8]) -> Option<Vec<u8>>) -> Option<&'static [u8]> {
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = made.iter().find(|m| m.from == bytes) {
        return Some(m.to);
    }
    if made.len() >= MADE_LIMIT {
        return None;
    }
    let to: &'static [u8] = Box::leak(change(&bytes)?.into_boxed_slice());
    made.push(Made { from: bytes, to });
    Some(to)
}

/// The path our copy is opened by, as the title writes them: the address in 16 capital hex
/// digits.
fn path_for(to: &[u8], owned: &[u8]) -> Vec<u8> {
    let mut p = format!("memory:${:016X},{},", to.as_ptr() as usize, to.len()).into_bytes();
    p.extend_from_slice(owned);
    p
}

/// Whether `at` is on this thread's stack, not far above us: a buffer of a function that called
/// us. A name kept elsewhere may be read again as a name, so it is never written over.
fn on_stack(at: usize) -> bool {
    let here = 0u8;
    (0..0x1_0000).contains(&at.wrapping_sub(&raw const here as usize))
}

/// Writes the memory path of `to` over the file name `path` (`len` long), which must have room for it.
fn rename(path: *const c_char, len: usize, to: &[u8]) -> bool {
    let mut new = path_for(to, b"0:");
    if new.len() > len || !writable(path as usize, len + 1) {
        tracing::warn!(old = len, new = new.len(), "a file's name cannot take the path of ours; the title's stays");
        return false;
    }
    new.push(0);
    // SAFETY: writable, and no longer than the name and its NUL.
    unsafe { std::ptr::copy_nonoverlapping(new.as_ptr(), path as *mut u8, new.len()) };
    tracing::info!(bytes = to.len(), "weapon wheel: the style catalog given with its colours in it");
    true
}

/// The title asks for the device of `path`: the pause screen's, or the phone's home screen's
/// (`crate::phonelayout`), the big map's (`crate::maplayout`) or the weapon wheel's
/// (`crate::weaponwheel`, and the style catalog with its colours), is pointed at our copy.
/// True when it was. Call only while `crate::pausemenu::on()`: our rows do nothing otherwise.
///
/// # Safety
/// `path` is null or a NUL-terminated string the title passed.
/// [nvfix] With `LARP_DUMP_LAYOUTS=1`, each layout the title opens from memory, once, to
/// `%LOCALAPPDATA%\larp\logs\layouts\<length>-<hash>.rbf` (to see what a layout of the title's has).
fn dump(bytes: &[u8]) {
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let Some(dir) = DIR.get_or_init(|| {
        std::env::var("LARP_DUMP_LAYOUTS").is_ok_and(|v| v.trim() == "1").then_some(())?;
        let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("larp").join("logs").join("layouts");
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    }) else {
        return;
    };
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    let path = dir.join(format!("{}-{hash:016x}.rbf", bytes.len()));
    if !path.exists() {
        let _ = std::fs::write(path, bytes);
    }
}

pub unsafe fn swap(path: *const c_char) -> bool {
    if path.is_null() {
        return false;
    }
    // SAFETY: the title's NUL-terminated path.
    let text = unsafe { std::ffi::CStr::from_ptr(path) }.to_bytes();
    if crate::weaponwheel::is_catalog(text) {
        return on_stack(path as usize) && crate::weaponwheel::catalog().is_some_and(|to| rename(path, text.len(), to));
    }
    let Some((at, len, owned)) = memory_path(text) else { return false };
    // Only memory the title keeps owning: ours must never be freed by it.
    if owned != b"0:" || len > LARGEST || copy(at, 4).as_deref() != Some(b"RBF0") {
        return false;
    }
    let Some(bytes) = copy(at, len) else { return false };
    dump(&bytes);
    let has = |name: &[u8]| bytes.windows(name.len()).any(|w| w == name);
    let (what, change): (_, fn(&[u8]) -> Option<Vec<u8>>) = if has(SCREEN) {
        ("pause menu", edit)
    } else if crate::phonelayout::is_home(&bytes) && crate::phonelayout::on() {
        ("phone", crate::phonelayout::edit)
    } else if crate::phonelayout::is_tile(&bytes) && crate::phonelayout::on() {
        ("phone app tile", crate::phonelayout::round_tiles)
    } else if has(crate::maplayout::MARK) && crate::maplayout::on() {
        ("pause map", crate::maplayout::edit)
    } else if len == crate::weaponwheel::LAYOUT_SIZE && crate::weaponwheel::style().is_some() {
        ("weapon wheel", crate::weaponwheel::edit)
    } else {
        return false;
    };
    let Some(to) = made_for(bytes, change) else {
        tracing::warn!(len, "{what}: its layout is not as expected; nothing of ours in it");
        return false;
    };
    let new = path_for(to, owned);
    if new.len() != text.len() || !writable(path as usize, new.len()) {
        tracing::warn!(old = text.len(), new = new.len(), "{what}: its layout's path cannot take ours; nothing of ours in it");
        return false;
    }
    // SAFETY: the title's path, writable and as long as ours (its NUL stays).
    unsafe { std::ptr::copy_nonoverlapping(new.as_ptr(), path as *mut u8, new.len()) };
    tracing::info!(from = len, to = to.len(), "{what}: its layout given with ours in it");
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbf::{Doc, write};

    fn text(t: &str) -> Node {
        let mut b = t.as_bytes().to_vec();
        b.push(0);
        Node::Text(b)
    }

    fn el(name: &str, kids: Vec<Node>) -> Element {
        Element { name: name.as_bytes().to_vec(), kind: 0, value: Vec::new(), a: 0, b: 0, attrs: Vec::new(), kids }
    }

    fn picture(name: &str, texture: &str) -> Node {
        let mut e = el(
            "Picture",
            vec![
                Node::Element(el("LayoutParams", vec![Node::Element(el("widthContentMode", vec![text("CONTENT_MODE_AUTO")]))])),
                Node::Element(el("BindingSet", vec![text("bound")])),
                Node::Element(el("SpecializedLayoutParams", vec![])),
                Node::Element(el("Name", vec![text(name)])),
                Node::Element(el("TextureDictionary", vec![text("pausemenu_textures")])),
                Node::Element(el("Texture", vec![text(texture)])),
            ],
        );
        e.attrs.push(Attr { name: b"type".to_vec(), kind: 6, value: b"UIImage".to_vec() });
        Node::Element(e)
    }

    fn row(name: &str, label: &str, link: &str) -> Node {
        Node::Element(el(
            "Item",
            vec![
                Node::Element(el(
                    "Behaviors",
                    vec![Node::Element(el("FlowOp", vec![Node::Element(el("Link", vec![text(link)]))])), Node::Element(el("HintText", vec![text("IB_SELECT")]))],
                )),
                Node::Element(el("Name", vec![text(name)])),
                picture("IMG_Icon", "index_settings"),
                picture("IMG_Icon_Focused", "index_settings_focus"),
                Node::Element(el("Text", vec![text(label)])),
            ],
        ))
    }

    fn screen() -> Vec<u8> {
        let list = el(
            "Children",
            vec![
                row("PREFAB_List_Item_Map", "PM_INDX_MAP", "to_map"),
                row("PREFAB_List_Item_Settings", "PM_INDX_SET", "to_settings"),
            ],
        );
        let screen = el("UIScreen", vec![Node::Element(el("Name", vec![text("SCRN_PauseMenu")])), Node::Element(list)]);
        write(&Doc { version: Some(1), kids: vec![Node::Element(screen)] }).unwrap()
    }

    fn rows(bytes: &[u8]) -> Vec<Element> {
        let doc = rbf::parse(bytes).unwrap();
        let Node::Element(s) = &doc.kids[0] else { panic!() };
        s.child(b"Children").unwrap().kids.iter().map(|k| if let Node::Element(e) = k { e.clone() } else { panic!() }).collect()
    }

    #[test]
    fn our_rows_go_after_a_row_another_mod_put_after_settings() {
        let list = el(
            "Children",
            vec![
                row("PREFAB_List_Item_Settings", "PM_INDX_SET", "to_settings"),
                row("Homestead_Properties", "HS_ROW", "to_settings"),
                row("PRE_Item_Counter_Narration", "", ""),
            ],
        );
        let screen = el("UIScreen", vec![Node::Element(el("Name", vec![text("SCRN_PauseMenu")])), Node::Element(list)]);
        let out = edit_with(&write(&Doc { version: Some(1), kids: vec![Node::Element(screen)] }).unwrap(), false, false).unwrap();
        let names: Vec<_> = rows(&out).iter().map(|r| r.child(b"Name").unwrap().text().unwrap().to_vec()).collect();
        assert_eq!(
            names,
            [
                &b"PREFAB_List_Item_Settings"[..],
                b"Homestead_Properties",
                b"PREFAB_List_Item_LarpOptions",
                b"PREFAB_List_Item_LarpExit",
                b"PRE_Item_Counter_Narration"
            ]
        );
    }

    #[test]
    fn homestead_s_row_takes_the_house() {
        let panel = |name: &str| {
            let rect = el("Item", vec![Node::Element(el("FillProperties", vec![]))]);
            let mut e = el("Picture", vec![Node::Element(el("Name", vec![text(name)])), Node::Element(el("Children", vec![Node::Element(rect)]))]);
            e.attrs.push(Attr { name: b"type".to_vec(), kind: 6, value: b"rage__fwuiPanel".to_vec() });
            Node::Element(e)
        };
        let homestead = Node::Element(el(
            "Item",
            vec![Node::Element(el("Name", vec![text("Homestead_Properties")])), panel("IMG_Icon"), panel("IMG_Icon_Focused")],
        ));
        let list = el("Children", vec![row("PREFAB_List_Item_Settings", "PM_INDX_SET", "to_settings"), homestead]);
        let screen = el("UIScreen", vec![Node::Element(el("Name", vec![text("SCRN_PauseMenu")])), Node::Element(list)]);
        let out = edit_with(&write(&Doc { version: Some(1), kids: vec![Node::Element(screen)] }).unwrap(), false, false).unwrap();
        let rows = rows(&out);
        let icons: Vec<&Element> = rows[1].kids.iter().filter_map(|k| if let Node::Element(e) = k && e.name == b"Picture" { Some(e) } else { None }).collect();
        assert_eq!(icons.len(), 2);
        for (icon, focused) in icons.iter().zip([false, true]) {
            assert_eq!(icon.attrs[0].value, b"UIPath");
            assert_eq!(icon.child(b"Data").unwrap().text(), Some(HOME_ICON.as_bytes()));
            assert!(icon.child(b"Children").is_none() && icon.child(b"SpecializedLayoutParams").is_some());
            assert!(icon.child(b"Alpha").is_none());
            assert_eq!(icon.child(b"Color").unwrap().text().is_some_and(|c| c.starts_with(b"COLOR_TEXT_DARK")), focused);
        }
    }

    #[test]
    fn the_achievements_row_goes_before_settings_with_the_trophy() {
        let out = edit_with(&screen(), true, false).unwrap();
        let rows = rows(&out);
        let names: Vec<_> = rows.iter().map(|r| r.child(b"Name").unwrap().text().unwrap().to_vec()).collect();
        assert_eq!(
            names,
            [
                &b"PREFAB_List_Item_Map"[..],
                b"PREFAB_List_Item_LarpAchievements",
                b"PREFAB_List_Item_Settings",
                b"PREFAB_List_Item_LarpOptions",
                b"PREFAB_List_Item_LarpExit"
            ]
        );
        assert_eq!(rows[1].child(b"Text").unwrap().text(), Some(ACHIEVEMENTS_KEY.as_bytes()));
        assert!(rows[1].child(b"Behaviors").unwrap().child(b"FlowOp").is_none());
        assert!(rows[2].child(b"Behaviors").unwrap().child(b"FlowOp").is_some());
    }

    #[test]
    fn the_homestead_row_goes_first_after_settings_with_the_house() {
        let out = edit_with(&screen(), false, true).unwrap();
        let rows = rows(&out);
        let names: Vec<_> = rows.iter().map(|r| r.child(b"Name").unwrap().text().unwrap().to_vec()).collect();
        assert_eq!(
            names,
            [
                &b"PREFAB_List_Item_Map"[..],
                b"PREFAB_List_Item_Settings",
                b"PREFAB_List_Item_LarpHomestead",
                b"PREFAB_List_Item_LarpOptions",
                b"PREFAB_List_Item_LarpExit"
            ]
        );
        assert_eq!(rows[2].child(b"Text").unwrap().text(), Some(HOMESTEAD_KEY.as_bytes()));
        assert!(rows[2].child(b"Behaviors").unwrap().child(b"FlowOp").is_none());
        let icons: Vec<&Element> = rows[2].kids.iter().filter_map(|k| if let Node::Element(e) = k && e.name == b"Picture" { Some(e) } else { None }).collect();
        assert_eq!(icons.len(), 2);
        for (icon, colour) in icons.iter().zip(["COLOR_TEXT_LIGHT_EMPHASIS_XHIGH", FOCUSED_COLOUR]) {
            assert_eq!(icon.child(b"Data").unwrap().text(), Some(HOME_ICON.as_bytes()));
            assert_eq!(icon.child(b"Color").unwrap().text(), Some(colour.as_bytes()));
        }
    }

    #[test]
    fn our_rows_go_after_settings_labelled_and_without_its_link() {
        let out = edit_with(&screen(), false, false).unwrap();
        let rows = rows(&out);
        let names: Vec<_> = rows.iter().map(|r| r.child(b"Name").unwrap().text().unwrap().to_vec()).collect();
        assert_eq!(
            names,
            [&b"PREFAB_List_Item_Map"[..], b"PREFAB_List_Item_Settings", b"PREFAB_List_Item_LarpOptions", b"PREFAB_List_Item_LarpExit"]
        );
        assert_eq!(rows[2].child(b"Text").unwrap().text(), Some(OPTIONS_KEY.as_bytes()));
        assert_eq!(rows[3].child(b"Text").unwrap().text(), Some(EXIT_KEY.as_bytes()));
        for (row, data) in [(&rows[2], OPTIONS_ICON), (&rows[3], EXIT_ICON)] {
            let icons: Vec<&Element> = row
                .kids
                .iter()
                .filter_map(|k| match k {
                    Node::Element(e) if e.name == b"Picture" => Some(e),
                    _ => None,
                })
                .collect();
            assert_eq!(icons.len(), 2);
            for (icon, colour) in icons.iter().zip(["COLOR_TEXT_LIGHT_EMPHASIS_XHIGH", FOCUSED_COLOUR]) {
                assert_eq!(icon.attrs[0].value, b"UIPath");
                assert_eq!(icon.child(b"Data").unwrap().text(), Some(data.as_bytes()));
                assert_eq!(icon.child(b"Color").unwrap().text(), Some(colour.as_bytes()));
                assert!(icon.child(b"Texture").is_none() && icon.child(b"TextureDictionary").is_none());
                // Which of the two shows, and its colour, are the row's doing: by binding and name.
                assert_eq!(icon.child(b"BindingSet").unwrap().text(), Some(&b"bound"[..]));
                assert!(icon.child(b"Name").unwrap().text().unwrap().starts_with(b"IMG_Icon"));
            }
        }
        let behaviors = rows[2].child(b"Behaviors").unwrap();
        assert!(behaviors.child(b"FlowOp").is_none() && behaviors.child(b"HintText").is_some());
        // Settings itself is untouched.
        assert!(rows[1].child(b"Behaviors").unwrap().child(b"FlowOp").is_some());
    }

    #[test]
    fn icons_use_only_what_the_title_s_own_paths_do() {
        for data in [OPTIONS_ICON, EXIT_ICON, ACHIEVEMENTS_ICON, HOME_ICON] {
            assert!(data.len() <= 1005, "{}", data.len());
            assert!(data.starts_with('M') && data.ends_with('Z'));
            assert!(data.chars().all(|c| "MHVCZ 0123456789".contains(c)), "{data}");
            let numbers = data.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty());
            assert!(numbers.map(|n| n.parse::<f64>().unwrap()).all(|n| n <= ICON_BOX));
        }
    }

    #[test]
    fn a_file_name_on_the_stack_takes_a_memory_path() {
        let data = vec![7u8; 595_480];
        let mut name = *b"platform:/data/ui/styles_catalog.zmt\0";
        let len = name.len() - 1;
        assert!(on_stack(name.as_ptr() as usize));
        assert!(rename(name.as_mut_ptr().cast(), len, &data));
        let text = std::ffi::CStr::from_bytes_until_nul(&name).unwrap().to_bytes();
        assert_eq!(memory_path(text), Some((data.as_ptr() as usize, data.len(), &b"0:"[..])));
        // One too short is left as it is, and so is a name kept elsewhere.
        let mut short = *b"common:/x.zmt\0";
        assert!(!rename(short.as_mut_ptr().cast(), 13, &data));
        assert_eq!(&short, b"common:/x.zmt\0");
        assert!(!on_stack(data.as_ptr() as usize));
    }

    #[test]
    fn other_files_are_left_alone() {
        assert_eq!(edit(b"RBF0"), None);
        let other = screen().iter().map(|&b| if b == b'P' { b'Q' } else { b }).collect::<Vec<_>>();
        assert_eq!(edit(&other), None, "not the pause screen");
    }

    #[test]
    fn memory_paths_read_and_ours_keep_their_length() {
        let p = b"memory:$0000000EBC9EB000,106766,0:";
        assert_eq!(memory_path(p), Some((0xE_BC9E_B000, 106_766, &b"0:"[..])));
        assert_eq!(memory_path(b"memory:$EBC9EB000,10,0:"), None, "not 16 digits");
        assert_eq!(memory_path(b"common:/data/x"), None);
        let ours = vec![0u8; 111_111];
        assert_eq!(path_for(&ours, b"0:").len(), p.len());
    }

    #[test]
    fn the_title_path_is_pointed_at_our_copy() {
        let screen = screen();
        let mut path = path_for(&screen, b"0:");
        path.push(0);
        // SAFETY: our NUL-terminated path, writable.
        assert!(unsafe { swap(path.as_ptr().cast()) });
        let (at, len, _) = memory_path(&path[..path.len() - 1]).unwrap();
        // SAFETY: the copy `swap` made, kept for the run.
        let ours = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
        assert_eq!(rows(ours).len(), 4);
        // A path the title owns (freed on close) is never pointed at ours.
        let mut owned = path_for(&screen, b"1:");
        owned.push(0);
        // SAFETY: as above.
        assert!(!unsafe { swap(owned.as_ptr().cast()) });
    }
    /// The title's own pause screen, captured by `crate::filelog` (`LARP_PAUSE_LAYOUT` names
    /// it; game data, so never in the repository): our rows go in, and the result is written to
    /// `LARP_PAUSE_LAYOUT_OUT` when set.
    #[test]
    #[ignore = "needs a captured pause screen"]
    fn the_title_s_pause_screen_takes_our_rows() {
        let path = std::env::var_os("LARP_PAUSE_LAYOUT").expect("LARP_PAUSE_LAYOUT");
        let bytes = std::fs::read(path).unwrap();
        let doc = rbf::parse(&bytes).unwrap();
        assert_eq!(write(&doc).unwrap(), bytes, "read and written back the same");
        let out = edit(&bytes).unwrap();
        assert_eq!(path_for(&out, b"0:").len(), path_for(&bytes, b"0:").len(), "a path of the same length");
        let again = rbf::parse(&out).unwrap();
        let mut found = Vec::new();
        fn names(kids: &[Node], out: &mut Vec<Vec<u8>>) {
            for k in kids {
                if let Node::Element(e) = k {
                    if e.name == b"Item" && let Some(n) = e.child(b"Name").and_then(Element::text) && n.starts_with(b"PREFAB_List_Item_") {
                        out.push(n.to_vec());
                    }
                    names(&e.kids, out);
                }
            }
        }
        names(&again.kids, &mut found);
        let at = found.iter().position(|n| n == SETTINGS_ROW).unwrap();
        assert_eq!(found[at + 1], b"PREFAB_List_Item_LarpOptions");
        assert_eq!(found[at + 2], b"PREFAB_List_Item_LarpExit");
        let count = |t: &[u8]| out.windows(t.len()).filter(|w| *w == t).count();
        assert_eq!((count(OPTIONS_ICON.as_bytes()), count(EXIT_ICON.as_bytes())), (2, 2), "both pictures of both rows");
        if let Some(o) = std::env::var_os("LARP_PAUSE_LAYOUT_OUT") {
            std::fs::write(o, &out).unwrap();
        }
    }
}
