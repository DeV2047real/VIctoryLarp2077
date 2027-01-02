//! [nvfix] Other pictures for some of the title's textures, one set per phone of the player's,
//! changed while the game runs.
//!
//! A set ([`set`]) pairs textures of the title's (by the name hash its streaming finds them by)
//! with textures a mod added beside them (`apps/larp` `mods::textures`, from a phone's
//! `phone-<id>` folder), which the title streams in as it does its own. While a set is chosen
//! ([`select`]), every view of a title texture in it is a view of its pair instead
//! (`crate::descriptor::host` `make_event_found`), as `crate::live` does with its one picture:
//! the title's textures, their levels and their release are untouched, and choosing another set
//! or none makes their views again ([`again`]), so the change is seen at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use windows::Win32::Graphics::Direct3D12::*;

use crate::mips::Op;
use crate::texevents::{Hosted, Shape};

#[derive(Default)]
struct State {
    /// By set: the title's name hash and the one shown instead.
    sets: HashMap<String, Vec<(u64, u64)>>,
    /// The set chosen, as pairs by the title's name hash.
    chosen: HashMap<u64, u64>,
    /// By name hash: the handles that show it, their host textures and shapes.
    shown: HashMap<u64, Vec<(u64, Weak<Hosted>, Arc<Shape>)>>,
    /// The name hash of each host texture's texture.
    names: HashMap<usize, u64>,
    /// The title textures of the chosen set already said to be left as they are, and why.
    said: std::collections::HashSet<(u64, &'static str)>,
}

/// Says once per title texture and reason why its pair is not shown (the chosen set's pairs
/// that stay the title's).
fn declined(name: u64, pair: u64, why: &'static str, detail: impl FnOnce() -> String) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    if s.said.len() < 512 && s.said.insert((name, why)) {
        let detail = detail();
        tracing::info!(title = format!("{name:#018x}"), ours = format!("{pair:#018x}"), why, detail, "phone pictures: the title's picture kept");
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The sets: (set, the title's name hash, the one shown instead). Call before the title streams.
pub fn set(pairs: Vec<(String, u64, u64)>) {
    let mut g = state();
    let s = g.get_or_insert_with(State::default);
    for (set, title, ours) in pairs {
        s.sets.entry(set).or_default().push((title, ours));
    }
}

/// Chooses the set whose name `set` (or, for `<id>@<colour>`, `<id>`) is among the `+`-separated
/// names of (None: the title's own).
pub fn select(set: Option<&str>) {
    let handles = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        let mut chosen = HashMap::new();
        if let Some(id) = set {
            // A phone `<id>@<colour>` has the pictures of phone `<id>`.
            let phone = id.split('@').next().unwrap_or(id);
            for (name, pairs) in &s.sets {
                if name.split('+').any(|n| n == id || n == phone) {
                    chosen.extend(pairs.iter().copied());
                }
            }
        }
        let touched: Vec<u64> = s.chosen.keys().chain(chosen.keys()).copied().collect();
        if !chosen.is_empty() {
            let theirs = chosen.keys().filter(|n| s.shown.contains_key(n)).count();
            let ours = chosen.values().filter(|n| s.shown.contains_key(n)).count();
            tracing::info!(
                set = set.unwrap_or(""),
                pairs = chosen.len(),
                title_textures_seen = theirs,
                ours_seen = ours,
                "phone pictures: a phone's set chosen"
            );
        }
        s.said.clear();
        s.chosen = chosen;
        handles_of(s, &touched)
    };
    again(handles);
}

fn handles_of(s: &State, names: &[u64]) -> Vec<u64> {
    names.iter().filter_map(|n| s.shown.get(n)).flatten().map(|(h, _, _)| *h).collect()
}

fn again(handles: Vec<u64>) {
    if !handles.is_empty() {
        crate::mips::queue(handles.into_iter().map(|handle| Op::Again { handle }));
    }
}

/// `handle` shows `hosted` (texture `name`) from its next drain on (`crate::mips` `exchange`).
pub(crate) fn shown(name: u64, handle: u64, hosted: &Arc<Hosted>, shape: &Arc<Shape>) {
    if name == 0 {
        return;
    }
    let handles = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        let ours = s.chosen.values().any(|&o| o == name);
        let theirs = s.chosen.contains_key(&name);
        let known = ours || theirs || s.sets.values().flatten().any(|&(t, o)| t == name || o == name);
        if !known {
            return;
        }
        let list = s.shown.entry(name).or_default();
        list.retain(|(h, t, _)| *h != handle && t.strong_count() > 0);
        list.push((handle, Arc::downgrade(hosted), shape.clone()));
        s.names.insert(Arc::as_ptr(hosted) as usize, name);
        // Ours came: the title's views of the texture it stands for are made again.
        if ours {
            let titles: Vec<u64> = s.chosen.iter().filter(|(_, o)| **o == name).map(|(t, _)| *t).collect();
            handles_of(s, &titles)
        } else {
            Vec::new()
        }
    };
    again(handles);
}

/// What a view of `hosted` (the title's description `asked`) shows instead: its pair of the set
/// chosen, once that is in, of the same format.
pub(crate) fn instead(hosted: &Arc<Hosted>, asked: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> Option<(ID3D12Resource, D3D12_SHADER_RESOURCE_VIEW_DESC)> {
    let ((ours, shape), name, pair) = {
        let g = state();
        let s = g.as_ref()?;
        if s.chosen.is_empty() {
            return None;
        }
        let name = *s.names.get(&(Arc::as_ptr(hosted) as usize))?;
        let pair = *s.chosen.get(&name)?;
        let found = s.shown.get(&pair).and_then(|l| l.iter().rev().find(|(_, t, _)| t.strong_count() > 0)).and_then(|(_, t, shape)| Some((t.upgrade()?, shape.clone())));
        drop(g);
        match found {
            Some(f) => (f, name, pair),
            None => {
                declined(name, pair, "ours not streamed in yet", String::new);
                return None;
            }
        }
    };
    if !ours.ready() {
        declined(name, pair, "ours not ready yet", String::new);
        return None;
    }
    if ours.desc().Format != hosted.desc().Format {
        declined(name, pair, "another format", || format!("title {:?}, ours {:?}", hosted.desc().Format, ours.desc().Format));
        return None;
    }
    let texture = ours.made()?.clone();
    let (base, held) = shape.levels();
    let top = held.saturating_sub(base);
    let levels = u32::from(ours.desc().MipLevels);
    if top >= levels {
        declined(name, pair, "fewer levels", || format!("base {base}, held {held}, ours {levels}"));
        return None;
    }
    let mut desc = *asked;
    desc.Anonymous = match asked.ViewDimension {
        D3D12_SRV_DIMENSION_TEXTURE2D => D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: top, MipLevels: levels - top, ..Default::default() },
        },
        D3D12_SRV_DIMENSION_TEXTURE2DARRAY => D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                MostDetailedMip: top,
                MipLevels: levels - top,
                ArraySize: u32::from(ours.desc().DepthOrArraySize),
                ..Default::default()
            },
        },
        _ => return None,
    };
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::info!("phone pictures: the chosen phone's picture shown in the title's texture's place"));
    Some((texture, desc))
}

/// The layer writes `bytes` into title memory at `at` for a phone's own shape of a title model
/// (`apps/larp` `mods::phones`: a screen's vertices while that phone is chosen), as it writes what
/// shaders wrote back: the write watch, the final ranges, the buffer objects and the fed heap are
/// told, so the card takes the new bytes as it takes the title's.
pub fn put(at: usize, bytes: &[u8]) {
    if at == 0 || bytes.is_empty() {
        return;
    }
    crate::watch::our_write(at, bytes.len(), || {
        // SAFETY: title memory the caller found readable and the title's own data for this model;
        // `our_write` opened its guarded blocks for the write.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_is_chosen_by_any_of_its_names() {
        set(vec![("a+b".into(), 1, 2), ("c".into(), 3, 4)]);
        select(Some("b"));
        assert_eq!(state().as_ref().unwrap().chosen.get(&1), Some(&2));
        assert!(!state().as_ref().unwrap().chosen.contains_key(&3));
        select(None);
        assert!(state().as_ref().unwrap().chosen.is_empty());
    }
}
