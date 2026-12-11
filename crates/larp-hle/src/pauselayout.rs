//! [nvfix] The pause menu's rows of ours, put in its layout before the title reads it.
//!
//! The pause menu is the UI screen `SCRN_PauseMenu`, a binary layout ([`crate::rbf`]) the title
//! opens from memory as `memory:$<address 16 hex>,<length>,<owned>:` through
//! `rage::fiDevice::GetDevice` and then the memory device, which reads the address and length
//! back out of that same text. Its rows are `rage__fwuiPanel` items named
//! `PREFAB_List_Item_<what>`. When the screen passes [`swap`], two copies of the Settings row go
//! in after it, labelled with our text keys ([`OPTIONS_KEY`], [`EXIT_KEY`], whose hashes
//! `crate::pausemenu` answers with our text) and without Settings' flow link, and the path is
//! rewritten in place to the changed copy (same length). `crate::pausemenu` then finds the
//! built rows by their labels and takes A on them.

use std::ffi::c_char;
use std::sync::Mutex;

use crate::rbf::{self, Element, Node};

/// Our rows' text keys (`crate::pausemenu::OPTIONS` and `EXIT` are their hashes).
pub const OPTIONS_KEY: &str = "LARP_PM_OPTIONS";
pub const EXIT_KEY: &str = "LARP_PM_EXIT";

/// The screen's row we copy, and what is changed in each copy.
const SETTINGS_ROW: &[u8] = b"PREFAB_List_Item_Settings";
const SETTINGS_LABEL: &[u8] = b"PM_INDX_SET";
/// The screen's name, checked before the file is read in full.
const SCREEN: &[u8] = b"SCRN_PauseMenu";
const PREFIX: &[u8] = b"memory:$";

/// Texts swapped in a copy (without their NULs): the row's name, its label and its icon.
fn swaps(key: &str) -> Vec<(&'static [u8], Vec<u8>)> {
    let (name, icon): (&[u8], &[u8]) =
        if key == OPTIONS_KEY { (b"PREFAB_List_Item_LarpOptions", b"index_settings") } else { (b"PREFAB_List_Item_LarpExit", b"index_game") };
    vec![
        (SETTINGS_ROW, name.to_vec()),
        (SETTINGS_LABEL, key.as_bytes().to_vec()),
        (b"index_settings", icon.to_vec()),
        (b"index_settings_focus", [icon, b"_focus"].concat()),
    ]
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

/// Puts our two rows after the Settings row in the list holding it; how many lists had one.
fn insert(kids: &mut Vec<Node>) -> usize {
    let mut done = 0;
    let mut i = 0;
    while i < kids.len() {
        if let Node::Element(e) = &kids[i]
            && is_settings_row(e)
        {
            let rows: Vec<Node> = [OPTIONS_KEY, EXIT_KEY]
                .iter()
                .map(|key| {
                    let mut row = e.clone();
                    rework(&mut row, &swaps(key));
                    Node::Element(row)
                })
                .collect();
            kids.splice(i + 1..i + 1, rows);
            done += 1;
            i += 3;
            continue;
        }
        if let Node::Element(e) = &mut kids[i] {
            done += insert(&mut e.kids);
        }
        i += 1;
    }
    done
}

/// The pause screen `bytes` with our rows in it; `None` for any other file, or a pause screen
/// not as expected (no Settings row, or more than one).
pub fn edit(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"RBF0") || !bytes.windows(SCREEN.len()).any(|w| w == SCREEN) {
        return None;
    }
    let mut doc = rbf::parse(bytes)?;
    if insert(&mut doc.kids) != 1 {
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

/// Our copy of the pause screen, kept for the run: the title's bytes it was made from and the
/// changed bytes (never freed: the title reads it while the menu is open).
struct Made {
    from: Vec<u8>,
    to: &'static [u8],
}

static MADE: Mutex<Vec<Made>> = Mutex::new(Vec::new());
/// The most different pause screens made in a run (one is expected).
const MADE_LIMIT: usize = 4;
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

/// The changed pause screen for the title's `bytes`, made once.
fn made_for(bytes: Vec<u8>) -> Option<&'static [u8]> {
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = made.iter().find(|m| m.from == bytes) {
        return Some(m.to);
    }
    if made.len() >= MADE_LIMIT {
        return None;
    }
    let to: &'static [u8] = Box::leak(edit(&bytes)?.into_boxed_slice());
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

/// The title asks for the device of `path`: the pause screen's path is pointed at our copy.
/// True when it was. Call only while `crate::pausemenu::on()`: our rows do nothing otherwise.
///
/// # Safety
/// `path` is null or a NUL-terminated string the title passed.
pub unsafe fn swap(path: *const c_char) -> bool {
    if path.is_null() {
        return false;
    }
    // SAFETY: the title's NUL-terminated path.
    let text = unsafe { std::ffi::CStr::from_ptr(path) }.to_bytes();
    let Some((at, len, owned)) = memory_path(text) else { return false };
    // Only memory the title keeps owning: ours must never be freed by it.
    if owned != b"0:" || len > LARGEST || copy(at, 4).as_deref() != Some(b"RBF0") {
        return false;
    }
    let Some(bytes) = copy(at, len) else { return false };
    if !bytes.windows(SCREEN.len()).any(|w| w == SCREEN) {
        return false;
    }
    let Some(to) = made_for(bytes) else {
        tracing::warn!(len, "pause menu: its layout is not as expected; no rows of ours");
        return false;
    };
    let new = path_for(to, owned);
    if new.len() != text.len() || !writable(path as usize, new.len()) {
        tracing::warn!(old = text.len(), new = new.len(), "pause menu: its layout's path cannot take ours; no rows of ours");
        return false;
    }
    // SAFETY: the title's path, writable and as long as ours (its NUL stays).
    unsafe { std::ptr::copy_nonoverlapping(new.as_ptr(), path as *mut u8, new.len()) };
    tracing::info!(from = len, to = to.len(), "pause menu: its layout given with our rows");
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

    fn row(name: &str, label: &str, link: &str) -> Node {
        Node::Element(el(
            "Item",
            vec![
                Node::Element(el(
                    "Behaviors",
                    vec![Node::Element(el("FlowOp", vec![Node::Element(el("Link", vec![text(link)]))])), Node::Element(el("HintText", vec![text("IB_SELECT")]))],
                )),
                Node::Element(el("Name", vec![text(name)])),
                Node::Element(el("Texture", vec![text("index_settings")])),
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
    fn our_rows_go_after_settings_labelled_and_without_its_link() {
        let out = edit(&screen()).unwrap();
        let rows = rows(&out);
        let names: Vec<_> = rows.iter().map(|r| r.child(b"Name").unwrap().text().unwrap().to_vec()).collect();
        assert_eq!(
            names,
            [&b"PREFAB_List_Item_Map"[..], b"PREFAB_List_Item_Settings", b"PREFAB_List_Item_LarpOptions", b"PREFAB_List_Item_LarpExit"]
        );
        assert_eq!(rows[2].child(b"Text").unwrap().text(), Some(OPTIONS_KEY.as_bytes()));
        assert_eq!(rows[3].child(b"Text").unwrap().text(), Some(EXIT_KEY.as_bytes()));
        assert_eq!(rows[3].child(b"Texture").unwrap().text(), Some(&b"index_game"[..]));
        let behaviors = rows[2].child(b"Behaviors").unwrap();
        assert!(behaviors.child(b"FlowOp").is_none() && behaviors.child(b"HintText").is_some());
        // Settings itself is untouched.
        assert!(rows[1].child(b"Behaviors").unwrap().child(b"FlowOp").is_some());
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
        if let Some(o) = std::env::var_os("LARP_PAUSE_LAYOUT_OUT") {
            std::fs::write(o, &out).unwrap();
        }
    }
}
