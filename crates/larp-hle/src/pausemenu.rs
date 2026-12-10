//! [nvfix] Rows of our own in the title's pause menu: Options (the settings menu, over the
//! paused title) and Exit Game (the settings menu at its Exit game row, asking once more).
//! After VISE 0.3.2's pause rows (`core/src/game_ui.cpp`, MIT), which were byte-checked
//! there and not run; the addresses are `larp_game::hooks::PauseMenu`, the detours
//! `apps/larp` `hooks.rs` `pause_menu`.
//!
//! - The pause list's layout source has seven children: six rows, the sixth Settings, and a
//!   hidden stack panel. Before it is parsed into widgets ([`parsing`]) two copies of the
//!   Settings row are put after it.
//! - When the widgets are attached ([`attaching`]) the row widgets after Settings get our text
//!   labels ([`OPTIONS`], [`EXIT`]), which the title's text lookup finds here ([`text`]).
//! - Focus messages to a widget ([`message`]) say which row is picked; the A press on one of
//!   ours ([`routing`]) opens the settings menu and is not given to the title (the copies'
//!   Settings bindings never run).
//!
//! Title memory the walks read that might not be there is read through the kernel
//! ([`read`]): a wrong guess about a layout is a failed read, not a fault.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

/// Our text labels: in VISE's reserved range ("LARP" + 1).
pub const OPTIONS: u32 = 0x4C41_5251;
pub const EXIT: u32 = 0x4C41_5252;
/// The title's label of its Settings row.
const SETTINGS_LABEL: u32 = 0x2226_FB22;

/// A layout source element: its first child, the next sibling, the count of its children.
const SOURCE_FIRST_CHILD: usize = 0x48;
const SOURCE_NEXT: usize = 0x30;
const SOURCE_COUNT: usize = 0x60;
/// A widget: its children (count, array); a text widget's label hash and resolved text.
const CHILD_COUNT: usize = 0x16C;
const CHILD_ARRAY: usize = 0x170;
const TEXT_LABEL: usize = 0x198;
const TEXT_RESOLVED: usize = 0x190;
const CHILDREN_LIMIT: u32 = 512;
const DEPTH_LIMIT: usize = 32;
const NODE_LIMIT: usize = 4096;

/// Where the title's pieces are, in the running image.
#[derive(Debug, Clone, Copy)]
pub struct Addresses {
    pub copy_element: usize,
    pub insert_after: usize,
    pub row_vtable: usize,
    pub text_vtables: [usize; 2],
    pub focus_gained: usize,
    pub focus_lost: usize,
    pub press_a: usize,
}

static AT: OnceLock<Addresses> = OnceLock::new();
/// Rows were put in a source and not yet found among widgets.
static PENDING: AtomicBool = AtomicBool::new(false);
/// A walk read something it did not expect: the rows stay out until the next start.
static OFF: AtomicBool = AtomicBool::new(false);
/// Our row widgets (Options, Exit Game), 0 for none.
static WIDGETS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// The row picked: 0 none, 1 Options, 2 Exit Game.
static FOCUSED: AtomicU8 = AtomicU8::new(0);

/// The hooks are in: from now the rows go into the pause list.
pub fn install(at: Addresses) {
    let _ = AT.set(at);
    tracing::info!("pause menu: Options and Exit Game rows on");
}

fn ready() -> Option<&'static Addresses> {
    if OFF.load(Ordering::Relaxed) { None } else { AT.get() }
}

fn turn_off(why: &str) {
    if !OFF.swap(true, Ordering::Relaxed) {
        tracing::warn!("pause menu: {why}; our rows are off until the game restarts");
    }
}

/// `T` at `at`, read through the kernel: `None` where the memory is not readable.
fn read<T: Copy + Default>(at: usize) -> Option<T> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if at == 0 {
        return None;
    }
    let mut value = T::default();
    let mut done = 0usize;
    // SAFETY: into a local of the size read; the kernel checks the source.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), at as *const c_void, (&raw mut value).cast(), size_of::<T>(), &mut done)
    };
    (ok != 0 && done == size_of::<T>()).then_some(value)
}

// --- Text ------------------------------------------------------------------------------------

/// What the title's text lookup returns: an entry whose second method writes the text's
/// address at +0x18 of the record it is given.
#[repr(C)]
struct TextEntry {
    vtable: &'static [usize; 6],
    text: *const u8,
}
// SAFETY: the text is leaked and never written.
unsafe impl Sync for TextEntry {}
unsafe impl Send for TextEntry {}

extern "system" fn entry_get(entry: *const TextEntry, _: i32, record: *mut u8) -> bool {
    if entry.is_null() || record.is_null() {
        return false;
    }
    // SAFETY: the title passes our entry and its record.
    unsafe { record.add(0x18).cast::<*const u8>().write_unaligned((*entry).text) };
    true
}

extern "system" fn entry_other(_: *const TextEntry, _: i32, _: *mut u8) -> bool {
    false
}

static ENTRY_VTABLE: OnceLock<[usize; 6]> = OnceLock::new();
static ENTRIES: OnceLock<[TextEntry; 2]> = OnceLock::new();

fn entries() -> &'static [TextEntry; 2] {
    ENTRIES.get_or_init(|| {
        let other = entry_other as *const () as usize;
        let vtable = ENTRY_VTABLE.get_or_init(|| [other, entry_get as *const () as usize, other, other, other, other]);
        let leak = |key: &str| {
            let text = std::ffi::CString::new(larp_core::i18n::text(key)).unwrap_or_default();
            Box::leak(text.into_boxed_c_str()).as_ptr().cast::<u8>()
        };
        [
            TextEntry { vtable, text: leak("pause.options") },
            TextEntry { vtable, text: leak("pause.exit_game") },
        ]
    })
}

/// The title looks up text label `hash`: ours, or `None` for the title's own.
pub fn text(hash: u32) -> Option<*const c_void> {
    if hash != OPTIONS && hash != EXIT || ready().is_none() {
        return None;
    }
    let entry = &entries()[(hash - OPTIONS) as usize];
    Some(std::ptr::from_ref(entry).cast())
}

// --- The layout source ---------------------------------------------------------------------

/// The pause list's shape: seven children, the first six rows of as many children (three or
/// more), the seventh a stack of three. Its sixth child (Settings) if so.
fn settings_source(element: usize) -> Option<usize> {
    if read::<u32>(element + SOURCE_COUNT)? != 7 {
        return None;
    }
    let mut child = read::<usize>(element + SOURCE_FIRST_CHILD)?;
    let mut first = 0;
    let mut settings = 0;
    for index in 0..7 {
        if child == 0 {
            return None;
        }
        let count = read::<u32>(child + SOURCE_COUNT)?;
        match index {
            0 => first = count,
            1..=5 if count != first => return None,
            6 if count != 3 => return None,
            _ => {}
        }
        if index == 5 {
            settings = child;
        }
        if index < 6 {
            child = read::<usize>(child + SOURCE_NEXT)?;
        }
    }
    (first >= 3).then_some(settings)
}

/// Whether the title's Settings label is among the first bytes of a source element or of its
/// descendants (four levels), as an attribute of the row would be.
fn mentions_settings(node: usize, depth: usize) -> bool {
    if node == 0 || depth > 4 {
        return false;
    }
    if (0..64).any(|i| read::<u32>(node + 4 * i) == Some(SETTINGS_LABEL)) {
        return true;
    }
    let mut child = read::<usize>(node + SOURCE_FIRST_CHILD).unwrap_or(0);
    for _ in 0..16 {
        if child == 0 {
            break;
        }
        if mentions_settings(child, depth + 1) {
            return true;
        }
        child = read::<usize>(child + SOURCE_NEXT).unwrap_or(0);
    }
    false
}

/// At the parse of a layout source element, at `depth` (0 outermost) among the parser's
/// calls: the pause list's gets two copies of its Settings row after it. The pause list is
/// parsed inside its screen's layout, so not only outermost elements are looked at (VISE
/// looked at those only).
///
/// # Safety
/// `element` is the element the title's parser was given, on the parsing thread.
pub unsafe fn parsing(element: usize, depth: u32) {
    let Some(at) = ready() else { return };
    let Some(settings) = settings_source(element) else { return };
    let labelled = mentions_settings(settings, 0);
    type Copy = unsafe extern "system" fn(usize) -> usize;
    type Insert = unsafe extern "system" fn(usize, usize);
    // SAFETY: the title's functions (checked at install), on its parsing thread.
    let (copy, insert) = unsafe {
        (std::mem::transmute::<usize, Copy>(at.copy_element), std::mem::transmute::<usize, Insert>(at.insert_after))
    };
    let mut previous = settings;
    for _ in 0..2 {
        // SAFETY: as above; `settings` is the list's own child.
        let row = unsafe { copy(settings) };
        if row == 0 {
            turn_off("the Settings row could not be copied");
            return;
        }
        // SAFETY: as above.
        unsafe { insert(row, previous) };
        previous = row;
    }
    PENDING.store(true, Ordering::Release);
    tracing::info!(
        element = format!("{element:#x}"),
        children = read::<u32>(element + SOURCE_COUNT).unwrap_or(0),
        depth,
        labelled,
        paused = crate::mousehook::menu_or_paused_cause().unwrap_or("no"),
        "pause menu: our rows went into the pause list's layout"
    );
}

// --- The widgets ---------------------------------------------------------------------------

fn vtable_of(node: usize) -> Option<usize> {
    read::<usize>(node)
}

fn children(node: usize) -> Option<Vec<usize>> {
    let count = read::<u32>(node + CHILD_COUNT)?;
    let array = read::<usize>(node + CHILD_ARRAY)?;
    if array == 0 || count == 0 || count > CHILDREN_LIMIT {
        return None;
    }
    let mut out = vec![0usize; count as usize];
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let len = out.len() * size_of::<usize>();
    let mut done = 0usize;
    // SAFETY: into our vector of that length; the kernel checks the source.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), array as *const c_void, out.as_mut_ptr().cast(), len, &mut done) };
    (ok != 0 && done == len).then_some(out)
}

fn is_text(at: &Addresses, node: usize) -> bool {
    vtable_of(node).is_some_and(|v| at.text_vtables.contains(&v))
}

/// The text widgets under `node` (eight levels at most) labelled `hash`.
fn texts_labelled(at: &Addresses, node: usize, hash: u32, depth: usize, out: &mut Vec<usize>) {
    if node == 0 || depth > 8 {
        return;
    }
    if is_text(at, node) && read::<u32>(node + TEXT_LABEL) == Some(hash) {
        out.push(node);
    }
    for child in children(node).unwrap_or_default() {
        texts_labelled(at, child, hash, depth + 1, out);
    }
}

/// Looks for the pause list under `node`: the rows after its Settings row get our labels.
/// [nvfix] Settings is found among the rows by its label, wherever it is (VISE took the sixth).
fn walk(at: &Addresses, node: usize, depth: usize, nodes: &mut usize) -> bool {
    if node == 0 || depth > DEPTH_LIMIT || *nodes >= NODE_LIMIT {
        return false;
    }
    *nodes += 1;
    let Some(kids) = children(node) else { return false };
    let rows: Vec<usize> = kids.iter().copied().filter(|&c| vtable_of(c) == Some(at.row_vtable)).collect();
    // The rows labelled Settings: the title's and, after it, our two copies.
    let labelled: Vec<(usize, Vec<usize>)> = rows
        .iter()
        .map(|&row| {
            let mut texts = Vec::new();
            texts_labelled(at, row, SETTINGS_LABEL, 0, &mut texts);
            (row, texts)
        })
        .filter(|(_, texts)| !texts.is_empty())
        .collect();
    if labelled.len() >= 3 {
        for (slot, ((row, texts), label)) in labelled[1..3].iter().zip([OPTIONS, EXIT]).enumerate() {
            for &t in texts {
                // SAFETY: a text widget of the title's (its vtable and label just read): our
                // label, and its resolved text cleared so it is looked up again.
                unsafe {
                    ((t + TEXT_LABEL) as *mut u32).write_unaligned(label);
                    ((t + TEXT_RESOLVED) as *mut usize).write_unaligned(0);
                }
            }
            WIDGETS[slot].store(*row, Ordering::Release);
        }
        FOCUSED.store(0, Ordering::Relaxed);
        return true;
    }
    kids.into_iter().any(|c| walk(at, c, depth + 1, nodes))
}

/// At the attach of a widget tree: while our rows wait to be found, the tree is searched for
/// the pause list.
pub fn attaching(root: usize) {
    let Some(at) = ready() else { return };
    if root == 0 || !PENDING.load(Ordering::Acquire) {
        return;
    }
    let mut nodes = 0;
    if walk(at, root, 0, &mut nodes) {
        PENDING.store(false, Ordering::Release);
        tracing::info!(nodes, "pause menu: our rows found in the pause list and labelled");
        return;
    }
    survey(at, root, nodes);
}

/// What a tree holds, for the log while our rows are not found: how many nodes, row widgets,
/// text widgets and Settings labels it has, and the most rows under one node.
#[derive(Default, Debug)]
struct Survey {
    nodes: usize,
    rows: usize,
    most_rows_together: usize,
    texts: usize,
    settings_labels: usize,
    /// The vtables (rvas) of the first few nodes that hold a Settings label anywhere.
    holders: Vec<usize>,
    /// The first text label of each row under the node with the most rows.
    labels: Vec<u32>,
}

/// The first text widget's label under `node` (eight levels at most).
fn first_label(at: &Addresses, node: usize, depth: usize) -> Option<u32> {
    if node == 0 || depth > 8 {
        return None;
    }
    if is_text(at, node) {
        return read::<u32>(node + TEXT_LABEL);
    }
    children(node).unwrap_or_default().into_iter().find_map(|c| first_label(at, c, depth + 1))
}

fn survey_node(at: &Addresses, base: usize, node: usize, depth: usize, s: &mut Survey) {
    if node == 0 || depth > DEPTH_LIMIT || s.nodes >= NODE_LIMIT {
        return;
    }
    s.nodes += 1;
    let vtable = vtable_of(node).unwrap_or(0);
    if vtable == at.row_vtable {
        s.rows += 1;
    }
    if at.text_vtables.contains(&vtable) {
        s.texts += 1;
    }
    if read::<u32>(node + TEXT_LABEL) == Some(SETTINGS_LABEL) {
        s.settings_labels += 1;
        if s.holders.len() < 6 {
            s.holders.push(vtable.wrapping_sub(base));
        }
    }
    let kids = children(node).unwrap_or_default();
    let together = kids.iter().filter(|&&c| vtable_of(c) == Some(at.row_vtable)).count();
    if together > s.most_rows_together {
        s.most_rows_together = together;
        s.labels = kids
            .iter()
            .filter(|&&c| vtable_of(c) == Some(at.row_vtable))
            .map(|&c| first_label(at, c, 0).unwrap_or(0))
            .collect();
    }
    for c in kids {
        survey_node(at, base, c, depth + 1, s);
    }
}

/// Logs (a few times a start) what a tree attached while our rows were not found holds; trees
/// with no rows or Settings labels in them only count.
fn survey(at: &Addresses, root: usize, walked: usize) {
    static LOGGED: AtomicUsize = AtomicUsize::new(0);
    static QUIET: AtomicUsize = AtomicUsize::new(0);
    if LOGGED.load(Ordering::Relaxed) >= 24 {
        return;
    }
    let base = at.row_vtable - ROW_VTABLE_RVA;
    let mut s = Survey::default();
    survey_node(at, base, root, 0, &mut s);
    if s.rows == 0 && s.settings_labels == 0 {
        let n = QUIET.fetch_add(1, Ordering::Relaxed) + 1;
        if [1, 10, 100, 1000, 10_000].contains(&n) {
            tracing::info!(
                trees = n,
                nodes = s.nodes,
                paused = crate::mousehook::menu_or_paused_cause().unwrap_or("no"),
                "pause menu: trees attached while our rows wait hold no rows or Settings labels"
            );
        }
        return;
    }
    LOGGED.fetch_add(1, Ordering::Relaxed);
    let holders: Vec<String> = s.holders.iter().map(|v| format!("{v:#x}")).collect();
    let labels: Vec<String> = s.labels.iter().map(|v| format!("{v:#x}")).collect();
    tracing::info!(
        walked,
        nodes = s.nodes,
        rows = s.rows,
        most_rows_together = s.most_rows_together,
        texts = s.texts,
        settings_labels = s.settings_labels,
        holders = holders.join(" "),
        row_labels = labels.join(" "),
        root_vtable = format!("{:#x}", vtable_of(root).unwrap_or(0).wrapping_sub(base)),
        trees_with_nothing = QUIET.load(Ordering::Relaxed),
        "pause menu: a tree attached while our rows wait, not the pause list as expected"
    );
}

/// The row widget's vtable in the image, to give the log rvas.
const ROW_VTABLE_RVA: usize = 0x631_0470;

/// A message to `widget`: a focus gained or lost by one of our rows says which is picked.
///
/// # Safety
/// `message` is the title's message object (its first field its vtable).
pub unsafe fn message(widget: usize, message: usize) {
    let Some(at) = ready() else { return };
    if widget == 0 || message == 0 {
        return;
    }
    // SAFETY: the caller's message.
    let vtable = unsafe { (message as *const usize).read_unaligned() };
    if vtable != at.focus_gained && vtable != at.focus_lost {
        return;
    }
    let Some(slot) = WIDGETS.iter().position(|w| w.load(Ordering::Acquire) == widget) else {
        return;
    };
    let row = slot as u8 + 1;
    if vtable == at.focus_gained {
        FOCUSED.store(row, Ordering::Relaxed);
    } else {
        let _ = FOCUSED.compare_exchange(row, 0, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// An input event routed: A on one of our rows opens the settings menu, and is ours (true).
///
/// # Safety
/// `event` is the title's event object (its first field its vtable).
pub unsafe fn routing(event: usize) -> bool {
    let Some(at) = ready() else { return false };
    if event == 0 {
        return false;
    }
    // SAFETY: the caller's event.
    if unsafe { (event as *const usize).read_unaligned() } != at.press_a {
        return false;
    }
    match FOCUSED.load(Ordering::Relaxed) {
        1 => {
            tracing::info!("pause menu: Options");
            crate::settings::open_from_pause(false);
            true
        }
        2 => {
            tracing::info!("pause menu: Exit Game");
            crate::settings::open_from_pause(true);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fail_where_nothing_is_mapped() {
        assert_eq!(read::<u64>(0), None);
        assert_eq!(read::<u64>(8), None);
        let x = 0x1234_5678_u32;
        assert_eq!(read::<u32>(std::ptr::from_ref(&x) as usize), Some(x));
    }

    #[test]
    fn our_text_entries_write_their_text_at_0x18() {
        let entry = &entries()[0];
        let mut record = [0u8; 0x20];
        assert!(entry_get(entry, 0, record.as_mut_ptr()));
        let written = usize::from_le_bytes(record[0x18..0x20].try_into().unwrap());
        assert_eq!(written, entry.text as usize);
        assert_eq!(entry.vtable[1], entry_get as *const () as usize);
    }

    #[test]
    fn the_title_s_own_labels_are_not_ours() {
        assert!(text(SETTINGS_LABEL).is_none());
    }
}
