//! [nvfix] Text labels of the title's shown with a text of ours: the place, brand and app names of
//! Real Florida Overhaul (`apps/larp` `mods::florida`), without VISE. VISE 1.1.0 (MIT) gives mods a
//! store of 1,024 such labels (`core/src/text_labels.cpp`, `VISE::_SET_TEXT_LABEL`); here there is
//! no limit, and the title's text lookup asks this table first (`apps/larp` `hooks.rs`
//! `text_lookup_detour`, the hook of the pause menu's rows).
//!
//! An entry is what the title's lookup returns: an object whose second method writes the text's
//! address at +0x18 of the record it is given (`crate::pausemenu`'s entries are the same). Entries
//! and their texts are never freed: a label set again gets a new entry, and the title may still
//! hold the old one.

use std::collections::HashMap;
use std::ffi::{CString, c_void};
use std::sync::{OnceLock, RwLock};

#[repr(C)]
struct Entry {
    vtable: &'static [usize; 6],
    text: *const u8,
}
// SAFETY: the text is leaked and never written.
unsafe impl Sync for Entry {}
unsafe impl Send for Entry {}

extern "system" fn entry_get(entry: *const Entry, _: i32, record: *mut u8) -> bool {
    if entry.is_null() || record.is_null() {
        return false;
    }
    // SAFETY: the title passes our entry and its record.
    unsafe { record.add(0x18).cast::<*const u8>().write_unaligned((*entry).text) };
    true
}

extern "system" fn entry_other(_: *const Entry, _: i32, _: *mut u8) -> bool {
    false
}

fn vtable() -> &'static [usize; 6] {
    static VTABLE: OnceLock<[usize; 6]> = OnceLock::new();
    VTABLE.get_or_init(|| {
        let other = entry_other as *const () as usize;
        [other, entry_get as *const () as usize, other, other, other, other]
    })
}

/// Entry addresses by label (`usize`, so the map is `Send`).
fn table() -> &'static RwLock<HashMap<u32, usize>> {
    static TABLE: OnceLock<RwLock<HashMap<u32, usize>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// [nvfix] The title's words shown as others wherever its text lookup gives them: the phone's
/// Contacts app is "Phone", as on an iPhone.
const RENAMED: [(&str, &str); 1] = [("Contacts", "Phone")];

/// What the title's `words` are shown as, where they are renamed ([`RENAMED`]).
pub fn renamed(words: &[u8]) -> Option<&'static str> {
    RENAMED.iter().find(|(from, _)| from.as_bytes() == words).map(|r| r.1)
}

/// The longest text a label takes, as VISE's store (`text_label_max`).
pub const MAX_TEXT: usize = 255;

/// Shows `text` for label `hash` from now on. `false` for label 0, an empty or too long text, or
/// one with a NUL in it.
pub fn set(hash: u32, text: &str) -> bool {
    if hash == 0 || text.is_empty() || text.len() > MAX_TEXT {
        return false;
    }
    let Ok(text) = CString::new(text) else {
        return false;
    };
    let text = Box::leak(text.into_boxed_c_str()).as_ptr().cast::<u8>();
    let entry: &'static Entry = Box::leak(Box::new(Entry { vtable: vtable(), text }));
    let at = std::ptr::from_ref(entry) as usize;
    match table().write() {
        Ok(mut t) => {
            t.insert(hash, at);
            true
        }
        Err(_) => false,
    }
}

/// The title's own text again for label `hash`.
pub fn clear(hash: u32) -> bool {
    table().write().is_ok_and(|mut t| t.remove(&hash).is_some())
}

/// How many labels show a text of ours.
pub fn count() -> usize {
    table().read().map_or(0, |t| t.len())
}

/// The title looks up label `hash`: our entry, or `None` for the title's own.
pub fn lookup(hash: u32) -> Option<*const c_void> {
    let t = table().read().ok()?;
    t.get(&hash).map(|&at| at as *const c_void)
}

/// The text of ours for label `hash` (for tests and logs).
pub fn text(hash: u32) -> Option<String> {
    let at = lookup(hash)? as *const Entry;
    // SAFETY: a leaked entry of ours with a leaked NUL-terminated text.
    unsafe { Some(std::ffi::CStr::from_ptr((*at).text.cast()).to_string_lossy().into_owned()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_lookup_and_clear() {
        assert!(set(0x1234_5678, "Kaseya Center"));
        assert_eq!(text(0x1234_5678).as_deref(), Some("Kaseya Center"));
        let entry = lookup(0x1234_5678).unwrap();
        let mut record = [0u8; 0x20];
        // SAFETY: our entry; its vtable's second method writes at +0x18.
        let wrote = unsafe {
            let e = &*(entry as *const Entry);
            let get: extern "system" fn(*const Entry, i32, *mut u8) -> bool = std::mem::transmute(e.vtable[1]);
            get(entry.cast(), 0, record.as_mut_ptr())
        };
        assert!(wrote);
        let ptr = usize::from_le_bytes(record[0x18..0x20].try_into().unwrap());
        // SAFETY: the text pointer just written.
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(ptr as *const _) }.to_str().unwrap(), "Kaseya Center");
        assert!(set(0x1234_5678, "Kaseya"));
        assert_eq!(text(0x1234_5678).as_deref(), Some("Kaseya"));
        assert!(clear(0x1234_5678));
        assert!(lookup(0x1234_5678).is_none());
    }

    #[test]
    fn refuses_bad_texts() {
        assert!(!set(0, "x"));
        assert!(!set(1, ""));
        assert!(!set(2, &"a".repeat(MAX_TEXT + 1)));
        assert!(!set(3, "a\0b"));
    }
}
