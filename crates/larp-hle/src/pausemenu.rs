//! [nvfix] Rows of our own in the title's pause menu: Options (the settings menu, over the
//! paused title) and Exit Game (the game closed at once, its shader cache written first, as
//! the settings menu's Exit game does).
//! The rows are put in the pause menu's layout before the title reads it
//! (`crate::pauselayout`); here they get their text and their A press. The addresses are
//! `larp_game::hooks::PauseMenu` (from VISE 0.3.2, MIT), the detours `apps/larp` `hooks.rs`
//! `pause_menu`.
//!
//! - The title looks text labels up by hash: ours ([`OPTIONS`], [`EXIT`], the hashes of
//!   `pauselayout`'s keys) are answered here ([`text`]).
//! - A focus gained by a widget ([`message`]) whose text below is labelled with one of ours says
//!   that row is picked; a focus lost by it, that none is.
//! - The phone's apps of ours (`crate::phonelayout`) are told apart the same way: the focus on
//!   one's screen opens it, the focus lost closes it (`crate::browser::focus`).
//! - The A press while one of ours is picked ([`routing`]) opens the settings menu or closes
//!   the game, and is not given to the title (our rows have no flow link of their own).
//!
//! Title memory that might not be there is read through the kernel ([`read`]): a wrong guess
//! about a widget is a failed read, not a fault.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// The title's text-key hash (Jenkins one-at-a-time over the key in lower case).
pub const fn joaat(key: &str) -> u32 {
    let b = key.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < b.len() {
        h = h.wrapping_add(b[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Our rows' text labels.
pub const OPTIONS: u32 = joaat(crate::pauselayout::OPTIONS_KEY);
pub const EXIT: u32 = joaat(crate::pauselayout::EXIT_KEY);
pub const ACHIEVEMENTS: u32 = joaat(crate::pauselayout::ACHIEVEMENTS_KEY);

/// Meritline's (merged build) "open the full page" export, once found.
static MERITLINE: OnceLock<usize> = OnceLock::new();
type OpenHub = unsafe extern "system" fn() -> i32;

/// Meritline's page opener: from the loaded `Achievements.dll` that exports `meritline_open_hub`.
fn meritline() -> Option<OpenHub> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let at = match MERITLINE.get() {
        Some(&at) => at,
        None => {
            let name: Vec<u16> = "Achievements.dll".encode_utf16().chain([0]).collect();
            // SAFETY: a terminated name; the module, when loaded, stays for the process.
            let module = unsafe { GetModuleHandleW(name.as_ptr()) };
            if module.is_null() {
                return None;
            }
            // SAFETY: a loaded module and a terminated name.
            let at = unsafe { GetProcAddress(module, b"meritline_open_hub\0".as_ptr()) }? as usize;
            *MERITLINE.get_or_init(|| at)
        }
    };
    // SAFETY: the export's address, a function taking nothing and returning an i32.
    Some(unsafe { std::mem::transmute::<usize, OpenHub>(at) })
}

/// Whether the pause menu gets the Achievements row: Meritline's merged build is loaded.
pub fn achievements_ready() -> bool {
    on() && meritline().is_some()
}

/// A text widget's label hash.
const TEXT_LABEL: usize = 0x198;
/// A widget's children (count, array).
const CHILD_COUNT: usize = 0x16C;
const CHILD_ARRAY: usize = 0x170;
const CHILDREN_LIMIT: u32 = 512;
/// How far below a focused widget its label is looked for.
const LABEL_DEPTH: usize = 8;

/// Where the title's pieces are, in the running image.
#[derive(Debug, Clone, Copy)]
pub struct Addresses {
    pub text_vtables: [usize; 2],
    pub focus_gained: usize,
    pub focus_lost: usize,
    pub press_a: usize,
}

static AT: OnceLock<Addresses> = OnceLock::new();
/// The text on the browser's screen, and on Spotify's.
const BROWSER: u32 = joaat(crate::phonelayout::BROWSER.opening_key);
const SPOTIFY: u32 = joaat(crate::phonelayout::SPOTIFY.opening_key);
/// A mod's app (`crate::modapp`): its name under the dock, and the text on its screen.
const MODAPP_NAME: u32 = joaat(crate::phonelayout::MODAPP.name_key);
const MODAPP: u32 = joaat(crate::phonelayout::MODAPP.opening_key);

/// The widget of ours picked, and which: 0 none, 1 Options, 2 Exit Game, 3 the browser's screen,
/// 4 Spotify's, 6 a mod's app's.
static FOCUSED_WIDGET: AtomicUsize = AtomicUsize::new(0);
static FOCUSED: AtomicU8 = AtomicU8::new(0);

/// The hooks are in: the layout gets our rows from now.
pub fn install(at: Addresses) {
    let _ = AT.set(at);
    tracing::info!("pause menu: Runner Options and Exit Game rows on");
}

/// Whether our rows' text, focus and press are handled (the layout gets them only then).
pub fn on() -> bool {
    AT.get().is_some()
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
static ENTRIES: OnceLock<[TextEntry; TEXTS.len()]> = OnceLock::new();

/// Our texts in the title's screens: their label, and their key in our catalogs.
const TEXTS: [(u32, &str); 7] = [
    (OPTIONS, "pause.options"),
    (ACHIEVEMENTS, "pause.achievements"),
    (EXIT, "pause.exit_game"),
    (joaat(crate::phonelayout::BROWSER.name_key), "phone.browser"),
    (BROWSER, "phone.opening"),
    (joaat(crate::phonelayout::SPOTIFY.name_key), "phone.spotify"),
    (SPOTIFY, "phone.opening_spotify"),
];

fn entries() -> &'static [TextEntry; TEXTS.len()] {
    ENTRIES.get_or_init(|| {
        let other = entry_other as *const () as usize;
        let vtable = ENTRY_VTABLE.get_or_init(|| [other, entry_get as *const () as usize, other, other, other, other]);
        let leak = |key: &str| {
            let text = std::ffi::CString::new(larp_core::i18n::text(key)).unwrap_or_default();
            Box::leak(text.into_boxed_c_str()).as_ptr().cast::<u8>()
        };
        TEXTS.map(|(_, key)| TextEntry { vtable, text: leak(key) })
    })
}

/// The title looks up text label `hash`: ours, or `None` for the title's own.
pub fn text(hash: u32) -> Option<*const c_void> {
    if (hash == MODAPP_NAME || hash == MODAPP) && on() {
        return Some(std::ptr::from_ref(modapp_entry()).cast());
    }
    let slot = TEXTS.iter().position(|t| t.0 == hash)?;
    if !on() {
        return None;
    }
    Some(std::ptr::from_ref(&entries()[slot]).cast())
}

/// The mod's app's name, as the mod registered it (`crate::modapp::label`), read at each lookup.
extern "system" fn modapp_get(_: *const TextEntry, _: i32, record: *mut u8) -> bool {
    if record.is_null() {
        return false;
    }
    // SAFETY: the title passes its record; the text is leaked by `crate::modapp`.
    unsafe { record.add(0x18).cast::<*const u8>().write_unaligned(crate::modapp::label()) };
    true
}

fn modapp_entry() -> &'static TextEntry {
    static VTABLE: OnceLock<[usize; 6]> = OnceLock::new();
    static ENTRY: OnceLock<TextEntry> = OnceLock::new();
    ENTRY.get_or_init(|| {
        let other = entry_other as *const () as usize;
        let vtable = VTABLE.get_or_init(|| [other, modapp_get as *const () as usize, other, other, other, other]);
        TextEntry { vtable, text: std::ptr::null() }
    })
}

// --- Focus and press -------------------------------------------------------------------------

fn children(node: usize) -> Option<Vec<usize>> {
    let count = read::<u32>(node + CHILD_COUNT)?;
    let array = read::<usize>(node + CHILD_ARRAY)?;
    if array == 0 || count == 0 || count > CHILDREN_LIMIT {
        return None;
    }
    (0..count as usize).map(|i| read::<usize>(array + i * size_of::<usize>())).collect()
}

/// Which of our labels the text widgets under `node` carry: 1 Options, 2 Exit Game, 3 the
/// browser's screen, 4 Spotify's, 5 Achievements, 6 a mod's app's screen, 0 none (or several, as
/// a list holding both rows would).
fn ours_below(at: &Addresses, node: usize) -> u8 {
    fn visit(at: &Addresses, node: usize, depth: usize, found: &mut [bool; 6], texts: &mut usize) {
        if node == 0 || depth > LABEL_DEPTH {
            return;
        }
        if read::<usize>(node).is_some_and(|v| at.text_vtables.contains(&v)) {
            *texts += 1;
            match read::<u32>(node + TEXT_LABEL) {
                Some(OPTIONS) => found[0] = true,
                Some(EXIT) => found[1] = true,
                Some(BROWSER) => found[2] = true,
                Some(SPOTIFY) => found[3] = true,
                Some(ACHIEVEMENTS) => found[4] = true,
                Some(MODAPP) => found[5] = true,
                _ => {}
            }
        }
        for c in children(node).unwrap_or_default() {
            visit(at, c, depth + 1, found, texts);
        }
    }
    let (mut found, mut texts) = ([false; 6], 0);
    visit(at, node, 0, &mut found, &mut texts);
    match found {
        [true, false, false, false, false, false] => 1,
        [false, true, false, false, false, false] => 2,
        // (The only text there: the whole phone screen holds it too, open or not.)
        [false, false, true, false, false, false] if texts == 1 => 3,
        [false, false, false, true, false, false] if texts == 1 => 4,
        [false, false, false, false, true, false] => 5,
        [false, false, false, false, false, true] if texts == 1 => 6,
        _ => 0,
    }
}

/// Which of ours is picked, or 0, with the widget it is.
fn picked(widget: usize, row: u8) {
    FOCUSED_WIDGET.store(widget, Ordering::Release);
    let was = FOCUSED.swap(row, Ordering::AcqRel);
    // (The mod's app first lets the live picture go, then the browser takes it, or the app.)
    if was == 6 && row != 6 {
        crate::modapp::focus(false);
    }
    if app(was) != app(row) {
        crate::browser::focus(app(row));
    }
    if row == 6 && was != 6 {
        crate::modapp::focus(true);
    }
}

/// The app whose screen is `row`.
fn app(row: u8) -> Option<crate::browser::App> {
    match row {
        3 => Some(crate::browser::App::Web),
        4 => Some(crate::browser::App::Spotify),
        _ => None,
    }
}

/// The app whose screen is still the one picked, by its widget as it is now: one taken down
/// without its focus lost is not.
pub fn app_there() -> Option<crate::browser::App> {
    let row = FOCUSED.load(Ordering::Acquire);
    let there = AT.get().is_some_and(|at| ours_below(at, FOCUSED_WIDGET.load(Ordering::Acquire)) == row);
    app(row).filter(|_| there)
}

/// A message to `widget`: a focus gained by one of our rows picks it; a focus lost by the one
/// picked, none.
///
/// # Safety
/// `message` is the title's message object (its first field its vtable).
pub unsafe fn message(widget: usize, message: usize) {
    let Some(at) = AT.get() else { return };
    if widget == 0 || message == 0 {
        return;
    }
    // SAFETY: the caller's message.
    let vtable = unsafe { (message as *const usize).read_unaligned() };
    if vtable == at.focus_lost {
        if FOCUSED_WIDGET.load(Ordering::Acquire) == widget {
            picked(0, 0);
        }
        return;
    }
    if vtable != at.focus_gained {
        return;
    }
    let row = ours_below(at, widget);
    if row != 0 {
        static SEEN: AtomicUsize = AtomicUsize::new(0);
        if SEEN.fetch_add(1, Ordering::Relaxed) < 4 {
            tracing::info!(row, "pause menu: a row of ours (3: the phone's browser, 4: its Spotify, 6: a mod's app) has the focus");
        }
        picked(widget, row);
    } else if FOCUSED.load(Ordering::Acquire) != 0 && ours_below(at, FOCUSED_WIDGET.load(Ordering::Acquire)) == 0 {
        // Ours was taken down without its focus lost (the menu closed): nothing is picked.
        picked(0, 0);
    }
}

/// An input event routed: A on one of our rows opens what it stands for. The press still goes on to the title
/// (false): the row keeps the Settings row's selectable behaviour without its
/// link, so the title plays its select sound and the pad's rumble and goes nowhere. Always false: whether the title
/// sees the event is never ours to take.
///
/// # Safety
/// `event` is the title's event object (its first field its vtable).
pub unsafe fn routing(event: usize) -> bool {
    let Some(at) = AT.get() else { return false };
    if event == 0 {
        return false;
    }
    // SAFETY: the caller's event.
    if unsafe { (event as *const usize).read_unaligned() } != at.press_a {
        return false;
    }
    let row = FOCUSED.load(Ordering::Acquire);
    // The row picked must still be ours (its widget not reused for another since).
    if !matches!(row, 1 | 2 | 5) || ours_below(at, FOCUSED_WIDGET.load(Ordering::Acquire)) != row {
        return false;
    }
    if row == 5 {
        // Meritline opens its full page over the pause menu on its next frame.
        let taken = meritline().is_some_and(|open| unsafe { open() } != 0);
        tracing::info!(taken, "pause menu: Achievements pressed");
    } else if row == 2 {
        tracing::info!("pause menu: Exit Game pressed; closing the game");
        static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !CLOSING.swap(true, Ordering::AcqRel) {
            // Off the input thread: the shader cache is written, then the process ends.
            std::thread::spawn(crate::modules::lifecycle::exit_game);
        }
    } else {
        tracing::info!("pause menu: Runner Options pressed");
        crate::settings::open_from_pause(false);
    }
    false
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
    fn keys_hash_as_the_title_s_do() {
        // The pause menu's own rows, as its layout names them and its widgets carry them.
        assert_eq!(joaat("PM_INDX_SET"), 0x2226_FB22);
        assert_eq!(joaat("PM_INDX_MAP"), 0x8860_E613);
        assert_eq!((OPTIONS, EXIT), (0xF5D1_FAEB, 0x16FC_27ED));
    }

    #[test]
    fn the_title_s_own_labels_are_not_ours() {
        assert!(text(joaat("PM_INDX_SET")).is_none());
    }
}
