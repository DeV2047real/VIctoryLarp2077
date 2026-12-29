//! [nvfix] Blobs of mods' own in the title's story saves, one per name: VISE's script save data
//! (`save_data_get` / `save_data_set`, VISE 1.2.1 `core/include/vise/save_blob.hpp`, MIT),
//! here in the runner's own game saves (`super::xgamesave`).
//!
//! A story save is a container `SARC<n>` whose blob "Save Game Data" the title reads at a load.
//! At each such read every name a mod asked for is read from the same container and a new
//! generation starts ([`loaded`]); at each update of a story save that writes "Save Game Data"
//! each name's payload is written with it, or its blob deleted when it has none ([`writes`]).
//!
//! A mod reads the generation and its name's payload, and replaces the payload only for the
//! generation it has seen, so that a load meanwhile is never overwritten with older data. A
//! name first asked for after a load is read then from the container loaded (its blob is still
//! the load's: no name is written that is not known). A name whose read failed stays unknown
//! for that load. A new story (the pause menu's New Game reads no save) is the mod's to say:
//! [`reset`] drops the payloads and starts a generation.

use std::path::PathBuf;
use std::sync::Mutex;

/// What VISE allows: names of 1 to 64 printable characters, 16 names, 4096 bytes each.
pub const MAX_NAME: usize = 64;
pub const MAX_NAMES: usize = 16;
pub const MAX_BYTES: usize = 4096;
/// The title's own blobs, never a mod's.
const DATA: &str = "Save Game Data";
const HEADER: &str = "Save Game Header";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Entry {
    name: String,
    data: Vec<u8>,
    present: bool,
    /// Read at the current generation's load (or asked for before any load).
    known: bool,
}

#[derive(Default)]
struct State {
    generation: u64,
    entries: Vec<Entry>,
    /// The story save loaded last: its container's name and folder (for a late read).
    last: Option<(String, PathBuf)>,
    /// A story save is being read now.
    reading: bool,
}

static STATE: Mutex<State> = Mutex::new(State { generation: 0, entries: Vec::new(), last: None, reading: false });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Why a call was refused, as VISE's statuses say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    BadName,
    TooMany,
    TooLarge,
    /// Not the current generation, a name not read at its load, or a load under way.
    Stale,
}

pub fn name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && name != DATA && name != HEADER && name.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

/// Whether a container is a story save.
pub fn story(container: &str) -> bool {
    container.starts_with("SARC")
}

/// A read of one blob: its data, `Ok(None)` when the container has none of that name.
pub type ReadOne<'a> = &'a dyn Fn(&str, &std::path::Path, &str) -> Result<Option<Vec<u8>>, ()>;

/// What [`get`] gives: the generation, the payload, and whether it is there (`None`: not read
/// at this load, so the payload says nothing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Got {
    pub generation: u64,
    pub data: Vec<u8>,
    pub present: Option<bool>,
}

/// Name `name`'s payload, the name known from now on.
pub fn get(name: &str, read: ReadOne<'_>) -> Result<Got, Refused> {
    if !name_ok(name) {
        return Err(Refused::BadName);
    }
    let mut s = state();
    if !s.entries.iter().any(|e| e.name == name) {
        if s.entries.len() >= MAX_NAMES {
            return Err(Refused::TooMany);
        }
        let mut entry = Entry { name: name.to_owned(), ..Default::default() };
        match (&s.last, s.reading) {
            // Asked for before any load: set allowed, written from the next save on.
            (None, false) => entry.known = true,
            (Some((container, dir)), false) => {
                if let Ok(data) = read(container, dir, name) {
                    entry.known = true;
                    entry.present = data.is_some();
                    entry.data = data.unwrap_or_default();
                }
            }
            // Asked for during a load: unknown until the next one.
            (_, true) => {}
        }
        s.entries.push(entry);
    }
    let generation = s.generation;
    let e = s.entries.iter().find(|e| e.name == name).expect("just added");
    Ok(Got { generation, data: e.data.clone(), present: e.known.then_some(e.present) })
}

/// Replaces `name`'s payload for the next story save, while `generation` is current.
pub fn set(name: &str, generation: u64, data: &[u8]) -> Result<(), Refused> {
    if !name_ok(name) {
        return Err(Refused::BadName);
    }
    if data.len() > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    let mut s = state();
    if s.reading || generation != s.generation {
        return Err(Refused::Stale);
    }
    let Some(e) = s.entries.iter_mut().find(|e| e.name == name) else { return Err(Refused::Stale) };
    if !e.known {
        return Err(Refused::Stale);
    }
    e.data = data.to_vec();
    e.present = true;
    Ok(())
}

/// A new story: every payload dropped, the late read forgotten, a new generation. Its number.
pub fn reset() -> u64 {
    let mut s = state();
    s.generation += 1;
    s.last = None;
    for e in &mut s.entries {
        *e = Entry { name: std::mem::take(&mut e.name), known: true, ..Default::default() };
    }
    tracing::info!(generation = s.generation, "save blobs: a new story");
    s.generation
}

/// The title starts or ends reading a story save.
pub fn reading(on: bool) {
    state().reading = on;
}

/// The title read story save `container` (in `dir`): a new generation, each known name read from it.
pub fn loaded(container: &str, dir: &std::path::Path, read: ReadOne<'_>) {
    let names: Vec<String> = state().entries.iter().map(|e| e.name.clone()).collect();
    let read: Vec<(String, Result<Option<Vec<u8>>, ()>)> = names.into_iter().map(|n| {
        let r = read(container, dir, &n);
        (n, r)
    }).collect();
    let mut s = state();
    s.generation += 1;
    s.last = Some((container.to_owned(), dir.to_owned()));
    s.reading = false;
    for e in &mut s.entries {
        let got = read.iter().find(|(n, _)| *n == e.name).map(|(_, r)| r.clone());
        *e = match got {
            Some(Ok(data)) => Entry { name: std::mem::take(&mut e.name), present: data.is_some(), data: data.unwrap_or_default(), known: true },
            _ => Entry { name: std::mem::take(&mut e.name), ..Default::default() },
        };
    }
    tracing::info!(container, generation = s.generation, names = s.entries.len(), "save blobs: a story save loaded");
}

/// What an update of a story save writes besides the title's: each known name's payload, or its
/// blob deleted. Nothing for another container, or one that does not write the title's data.
pub fn writes(container: &str, changes: &[(String, Option<Vec<u8>>)]) -> Vec<(String, Option<Vec<u8>>)> {
    if !story(container) || !changes.iter().any(|(n, d)| n == DATA && d.is_some()) {
        return Vec::new();
    }
    let s = state();
    s.entries
        .iter()
        .filter(|e| e.known && !changes.iter().any(|(n, _)| *n == e.name))
        .map(|e| (e.name.clone(), e.present.then(|| e.data.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_follows_the_loads_and_goes_with_the_saves() {
        let dir = std::path::Path::new("x");
        let none: ReadOne<'_> = &|_, _, _| Ok(None);
        // Before any load: known, empty, settable.
        let g = get("Portfolio", none).unwrap();
        assert_eq!((g.present, g.data.len()), (Some(false), 0));
        set("Portfolio", g.generation, b"one").unwrap();
        let data = vec![(DATA.to_owned(), Some(b"title".to_vec()))];
        assert_eq!(writes("SARC0001", &data), vec![("Portfolio".to_owned(), Some(b"one".to_vec()))]);
        assert!(writes("Settings", &data).is_empty());
        assert!(writes("SARC0001", &[]).is_empty());
        // A load: the container's blob, a new generation; the old one can no longer write.
        let some: ReadOne<'_> = &|_, _, n| Ok((n == "Portfolio").then(|| b"two".to_vec()));
        loaded("SARC0002", dir, some);
        assert_eq!(set("Portfolio", g.generation, b"x"), Err(Refused::Stale));
        let h = get("Portfolio", none).unwrap();
        assert_eq!((h.generation, h.data.as_slice(), h.present), (g.generation + 1, &b"two"[..], Some(true)));
        // A late name is read from the container loaded.
        assert_eq!(get("Late", some).unwrap().present, Some(false));
        // A failed read leaves the name unknown for the load.
        loaded("SARC0003", dir, &|_, _, _| Err(()));
        let k = get("Portfolio", none).unwrap();
        assert_eq!(k.present, None);
        assert_eq!(set("Portfolio", k.generation, b"y"), Err(Refused::Stale));
        assert!(writes("SARC0003", &data).is_empty());
        // A new story: known, empty.
        let r = reset();
        assert_eq!(get("Portfolio", none).unwrap(), Got { generation: r, data: Vec::new(), present: Some(false) });
        assert!(!name_ok(DATA) && !name_ok("") && !name_ok("tab\tbed"));
    }
}
