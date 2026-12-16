//! Research (read-only, part of `dump_on_demand`): where the ON DEMAND shows and episodes are listed, once, 15 s after
//! the ON DEMAND station first plays. The fourth log (2026-12-15) gave the text keys of a show and its episodes; the
//! menu's script copies them into script values, and the game's own data holds them in records like
//! {show key, episode key, u32, 1, ptr, ptr}. This pass:
//! 1. finds every 4-aligned copy of those keys in all readable memory, with its region (base, size, kind) and the bytes
//!    around it;
//! 2. for regions holding several of the keys (the catalog, not one script value), the qwords pointing at or just
//!    before each copy: the array or object that lists the shows and episodes, and its count;
//! 3. dumps what the station's +0x5f8 object (changes per show) and +0x360 asset point at, with their regions.
//! Sixth pass (the fifth log found a table of {parent u32, child u32, flag u32} rows, 12 bytes each, behind an object
//! with a vtable, where the ON DEMAND station 0x48548c26 has 7 children): the whole table, the owner and vtable
//! (image-relative, for Ghidra), every child's and parent's text (text-table entries {key, 0, object}, object+8 ->
//! UTF-8) and the records holding each ON DEMAND child.
//! Seventh pass (the sixth log: the table is {station, episode, flag} for several stations; the ON DEMAND station has 7
//! episode ids; episode records {type ptr, show text key, episode id, episode text key, 1} sit in the game's data):
//! every record of that type with its show's and episode's names, every map entry {key, 0, object} for the episodes
//! and shows with the object's bytes, and what points at the records (the list the menu reads).
//! All reads go through ReadProcessMemory on our own process, so memory freed meanwhile fails the read instead of the
//! game.
#![allow(dead_code)] // research helpers kept for the next pass
use crate::log;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, PAGE_GUARD, PAGE_NOACCESS};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// As the radio menu and the episode list showed them (2026-12-15 screenshots).
const CHUNK: usize = 16 << 20;
const MOST_PARENTS: usize = 24;

/// Region of `a`: (base, size, kind, protect).
fn region_of(a: usize) -> (usize, usize, &'static str, u32) {
    unsafe {
        let mut m: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        if VirtualQuery(a as *const _, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) == 0 { return (0, 0, "?", 0); }
        let kind = match m.Type { MEM_IMAGE => "image", MEM_MAPPED => "mapped", MEM_PRIVATE => "private", _ => "?" };
        (m.BaseAddress as usize, m.RegionSize, kind, m.Protect)
    }
}

/// Readable committed regions up to 2 GB, game image included, ours left out.
fn regions() -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut a = 0x10000usize;
    unsafe {
        let mut m: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        VirtualQuery(regions as *const core::ffi::c_void, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>());
        let ours = m.AllocationBase as usize;
        while a < 0x7fff_ffff_0000 && VirtualQuery(a as *const _, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) != 0 {
            let (base, size) = (m.BaseAddress as usize, m.RegionSize);
            if m.State == MEM_COMMIT && m.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0 && m.Protect != 0 && size <= 1 << 31
                && m.AllocationBase as usize != ours {
                out.push((base, size));
            }
            a = base + size.max(0x1000);
        }
    }
    out
}

fn read(a: usize, buf: &mut [u8]) -> bool {
    let mut got = 0usize;
    unsafe { ReadProcessMemory(GetCurrentProcess(), a as *const _, buf.as_mut_ptr().cast(), buf.len(), &mut got) != 0 && got == buf.len() }
}

fn rq(a: usize) -> usize {
    let mut b = [0u8; 8];
    if read(a, &mut b) { u64::from_le_bytes(b) as usize } else { 0 }
}

/// Every region in chunks: (address of chunk, bytes).
fn each_chunk(f: impl FnMut(usize, &[u8])) { each_chunk_in(0, usize::MAX, f) }

fn each_chunk_in(lo: usize, hi: usize, mut f: impl FnMut(usize, &[u8])) {
    let mut buf = vec![0u8; CHUNK];
    for (base, size) in regions() {
        if base + size <= lo || base >= hi { continue; }
        let mut off = 0;
        while off < size {
            let n = (size - off).min(CHUNK);
            if read(base + off, &mut buf[..n]) { f(base + off, &buf[..n]); }
            off += CHUNK;
        }
    }
}

/// 4-aligned u32s equal to any of `keys`: key -> where (at most `most` each).
fn find_u32s(keys: &[u32], most: usize) -> HashMap<u32, Vec<usize>> { find_u32s_in(keys, most, 0, usize::MAX) }

fn find_u32s_in(keys: &[u32], most: usize, lo: usize, hi: usize) -> HashMap<u32, Vec<usize>> {
    let mut out: HashMap<u32, Vec<usize>> = HashMap::new();
    let set: HashSet<u32> = keys.iter().copied().collect();
    let mut low = vec![false; 1 << 16];
    for &k in keys { low[(k & 0xffff) as usize] = true; }
    each_chunk_in(lo, hi, |at, b| {
        for (i, q) in b.chunks_exact(4).enumerate() {
            let v = u32::from_le_bytes(q.try_into().unwrap());
            if low[(v & 0xffff) as usize] && set.contains(&v) {
                let e = out.entry(v).or_default();
                if e.len() < most { e.push(at + 4 * i); }
            }
        }
    });
    out
}

/// 8-aligned qwords inside any of `ranges` (inclusive, sorted by start): range index -> where.
fn find_pointers_into(ranges: &[(usize, usize)]) -> HashMap<usize, Vec<usize>> {
    let mut out: HashMap<usize, Vec<usize>> = HashMap::new();
    if ranges.is_empty() { return out; }
    let (lo, hi) = (ranges[0].0, ranges.iter().map(|r| r.1).max().unwrap());
    each_chunk(|at, b| {
        for (i, q) in b.chunks_exact(8).enumerate() {
            let v = u64::from_le_bytes(q.try_into().unwrap()) as usize;
            if v < lo || v > hi { continue; }
            let k = ranges.partition_point(|r| r.0 <= v);
            if k > 0 && v <= ranges[k - 1].1 {
                let e = out.entry(k - 1).or_default();
                if e.len() < MOST_PARENTS { e.push(at + 8 * i); }
            }
        }
    });
    out
}

fn hex_around(a: usize, before: usize, len: usize) -> String {
    let mut b = vec![0u8; len];
    if !read(a - before, &mut b) { return "(unreadable)".into(); }
    let mut s = String::new();
    for (i, c) in b.iter().enumerate() { if i % 16 == 0 { let _ = write!(s, "\n      {:#x}:", a - before + i); } let _ = write!(s, " {c:02x}"); }
    s
}

fn region_text(a: usize) -> String {
    let (base, size, kind, prot) = region_of(a);
    format!("region {base:#x} +{size:#x} {kind} prot {prot:#x}")
}

fn rd32(a: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    read(a, &mut b).then(|| u32::from_le_bytes(b))
}

/// Printable UTF-8 at `p` (3..=120 bytes, ending in a 0).
fn text_at(p: usize) -> Option<String> {
    let mut b = [0u8; 128];
    if p < 0x10000 || !read(p, &mut b) { return None; }
    let n = b.iter().position(|&c| c == 0)?;
    if n < 3 || n > 120 { return None; }
    let s = std::str::from_utf8(&b[..n]).ok()?;
    s.chars().all(|c| !c.is_control()).then(|| s.to_string())
}

fn text_of(key: u32, entries: &HashMap<u32, Vec<usize>>) -> Option<String> {
    for &a in entries.get(&key)? {
        if rd32(a + 4) != Some(0) { continue; }
        let o = rq(a + 8);
        if let Some(t) = text_at(rq(o + 8)) { return Some(t); }
    }
    None
}

const OD_EPISODES: [u32; 7] = [0x4ab68b88, 0x89b9a10b, 0x5c7cc68e, 0x10162c39, 0xedbd5cf7, 0xa36c4852, 0x6478a208];
const SHOW_KEYS: [u32; 3] = [0x167d345f, 0xe7c61ca5, 0x7a9bf852];

fn enabled() -> bool {
    let toml = std::fs::read_to_string(crate::our_dir().join("vi_radio.toml")).unwrap_or_default();
    crate::link::toml_bool(&toml, "od_experiment").unwrap_or(false)
}

/// The type's bytes, and any text its qwords (or what they point at) lead to.
fn describe(what: &str, p: usize) {
    log(&format!("odexp: {what} {p:#x} ({}):{}", region_text(p), hex_around(p, 0x20, 0x120)));
    for i in 0..0x24usize {
        let q = rq(p - 0x20 + 8 * i);
        if let Some(t) = text_at(q) { log(&format!("  +{:#x} -> {q:#x} \"{t}\"", 8 * i as isize - 0x20)); }
        else if let Some(t) = text_at(rq(q)) { log(&format!("  +{:#x} -> {q:#x} -> \"{t}\"", 8 * i as isize - 0x20)); }
    }
}

/// Episode id, its show key, its title key, which of the two to change (true = title), the new value, what it tests.
const CHANGES: [(u32, u32, u32, bool, u32, &str); 2] = [
    (0x6478a208, 0x4229204a, 0x38485e07, true, 0x94934b51, "A: Drunk Kings' episode gets the title of Vice City True Stories #047"),
    (0x10162c39, 0xe7c61ca5, 0xdc1b415b, false, 0x8ed8dc4e, "B: The Safe Trap's episode moves to Final Act"),
];

/// Every copy of each {show, id, title} triple (any layout around it): change it. Returns how many changed.
fn change_all(full: bool, round: u32) -> usize {
    let ids: Vec<u32> = CHANGES.iter().map(|c| c.0).collect();
    let found = if full { find_u32s(&ids, 400) } else { find_u32s_in(&ids, 400, 0x2_0000_0000, 0x3_0000_0000) };
    let mut changed = 0;
    for &(id, show, title, set_title, new, what) in &CHANGES {
        let mut copies = 0;
        for &a in found.get(&id).map(Vec::as_slice).unwrap_or(&[]) {
            if rd32(a - 4) != Some(show) && !(rd32(a - 4) == Some(new) && !set_title) { continue; }
            if rd32(a + 4) != Some(title) && !(rd32(a + 4) == Some(new) && set_title) { continue; }
            copies += 1;
            let at = if set_title { a + 4 } else { a - 4 };
            if rd32(at) == Some(new) { continue; }
            let (_, _, kind, prot) = region_of(at);
            if prot & 0x04 == 0 { log(&format!("odexp: round {round}: {what}: copy {a:#x} not writable ({kind} {prot:#x})")); continue; }
            unsafe { core::ptr::write_volatile(at as *mut u32, new); }
            changed += 1;
            log(&format!("odexp: round {round}: {what}: changed the copy at {a:#x} ({}):{}", region_text(a), hex_around(a, 0x20, 0x40)));
        }
        log(&format!("odexp: round {round}{}: {what}: {copies} copies", if full { " (all memory)" } else { "" }));
    }
    changed
}

pub fn experiment() {
    if !enabled() { return; }
    let t0 = std::time::Instant::now();
    log("odexp: od_experiment = true: changing every copy of two ON DEMAND episode records, again and again for 8 minutes (restart the game to undo)");
    let mut round = 0;
    for wait in [15u64, 30, 45, 60, 60, 90, 180] {
        std::thread::sleep(std::time::Duration::from_secs(wait));
        if crate::QUIT.load(std::sync::atomic::Ordering::SeqCst) { return; }
        round += 1;
        let n = change_all(round == 2 || round == 5, round);
        log(&format!("odexp: round {round} at {:.0} s: {n} changed", t0.elapsed().as_secs_f32()));
    }
    log("odexp: done: open ON DEMAND and look at Drunk Kings' episode title, Final Act's episodes and The Safe Trap");
}

fn catalog_enabled() -> bool {
    let toml = std::fs::read_to_string(crate::our_dir().join("vi_radio.toml")).unwrap_or_default();
    crate::link::toml_bool(&toml, "od_catalog").unwrap_or(false)
}

/// (episode id, show key, title key, name)
const EPISODES: [(u32, u32, u32, &str); 7] = [
    (0xedbd5cf7, 0x167d345f, 0x94934b51, "VCTS #047 Camila Fuentes"),
    (0xa36c4852, 0x167d345f, 0x00339f40, "VCTS #048 The Last Frontier"),
    (0x10162c39, 0xe7c61ca5, 0xdc1b415b, "Safe Trap #021"),
    (0x4ab68b88, 0x52f89b7a, 0xb1e2c9e9, "FMM Eddie Low"),
    (0x89b9a10b, 0x8ed8dc4e, 0x2d329083, "Final Act Titty Bar"),
    (0x5c7cc68e, 0x8ed8dc4e, 0x397e2a72, "Final Act Dog Turds"),
    (0x6478a208, 0x4229204a, 0x38485e07, "Drunk Kings #402"),
];

/// A sorted {hash, offset} index around `hit`: (start, count).
fn index_around(hit: usize) -> (usize, usize) {
    let mut s = hit;
    while let (Some(a), Some(b)) = (rd32(s - 8), rd32(s)) { if a >= b || s < hit - 8 * 200_000 { break; } s -= 8; }
    let mut e = hit;
    while let (Some(a), Some(b)) = (rd32(e), rd32(e + 8)) { if b <= a || e > hit + 8 * 200_000 { break; } e += 8; }
    (s, (e - s) / 8 + 1)
}

/// The offset an index gives `id`, by binary search.
fn offset_in(start: usize, count: usize, id: u32) -> Option<u32> {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let m = (lo + hi) / 2;
        let h = rd32(start + 8 * m)?;
        if h == id { return rd32(start + 8 * m + 4); }
        if h < id { lo = m + 1; } else { hi = m; }
    }
    None
}

fn contains_u32(at: usize, len: usize, v: u32) -> Option<usize> {
    let mut b = vec![0u8; len];
    if !read(at, &mut b) { return None; }
    b.chunks_exact(4).position(|c| u32::from_le_bytes(c.try_into().unwrap()) == v).map(|i| 4 * i)
}

fn unlock_enabled() -> bool {
    let toml = std::fs::read_to_string(crate::our_dir().join("vi_radio.toml")).unwrap_or_default();
    crate::link::toml_bool(&toml, "od_unlock").unwrap_or(false)
}

/// Fourteenth log: the ON DEMAND episodes are 0x50-byte records {u32 number, type 0x11, flag, 0x80, aa aa, .., u32 parent
/// (+0xc)}, numbered in a row under one parent; the 7 the menu shows have flag 0, the 14 others flag 1. `od_unlock = true`
/// sets every flag-1 record of that run to 0 (in memory; restarting the game undoes it): do more episodes show up?
fn unlock_locked(dk: usize) -> usize {
    let is_rec = |r: usize, parent: u32| {
        let mut b = [0u8; 16];
        read(r, &mut b) && b[4] == 0x11 && b[6] == 0x80 && b[7] == 0xaa && b[8] == 0xaa
            && u32::from_le_bytes(b[12..16].try_into().unwrap()) == parent
    };
    let Some(parent) = rd32(dk + 0xc) else { return 0 };
    if !is_rec(dk, parent) { log(&format!("odunlock: {dk:#x} is not an episode record; nothing changed:{}", hex_around(dk, 0x10, 0x30))); return 0; }
    let mut first = dk;
    while is_rec(first - 0x50, parent) { first -= 0x50; }
    let mut r = first;
    let mut changed = 0;
    while is_rec(r, parent) {
        let flag = r + 5;
        let mut b = [0u8; 1];
        if read(flag, &mut b) && b[0] == 1 {
            unsafe { core::ptr::write_volatile(flag as *mut u8, 0) };
            changed += 1;
            log(&format!("odunlock: record {:#x} (number {:#x}) flag 1 -> 0", r, rd32(r).unwrap_or(0)));
        }
        r += 0x50;
    }
    log(&format!("odunlock: {} records under parent {parent:#x} from {first:#x}; {changed} unlocked", (r - first) / 0x50));
    let _ = refs; // done in tests 16-17
    first
}

/// Fifteenth test: clearing the flag showed the hidden episodes, so these records are what the menu lists. What else
/// holds their numbers (their show, title and audio must be linked somewhere), and what the parent is.
fn refs(first: usize, end: usize, parent: u32) {
    let mut nums: Vec<u32> = (first..end).step_by(0x50).filter_map(rd32).collect();
    nums.push(parent);
    let found = find_u32s_in(&nums, 12, 0x1_0000_0000, 0x1_8000_0000);
    for n in &nums {
        for &a in found.get(n).map(Vec::as_slice).unwrap_or(&[]) {
            if a >= first && a < end { continue; }
            log(&format!("odrefs: {n:#x} at {a:#x}:{}", hex_around(a, 0x40, 0xa0)));
        }
    }
    log(&format!("odrefs: done ({} numbers)", nums.len()));
    // Sixteenth log: lists {u32 id, 0, type 0x02, aa aa aa aa, 0 0 0, u32 count, count episode numbers} (one a show?),
    // each followed by type 0x0f objects {0x0f, aa*4, 0 0 0, u32 hash, u32 id, -1}. The whole stretch, what refers to
    // the lists' ids and the 0x0f ids, and the 0x0f hashes' text.
    let lists: Vec<usize> = found.iter().flat_map(|(n, at)| at.iter().map(move |&a| (*n, a)))
        .filter(|&(_, a)| rd32(a - 0xc).map(|t| t & 0xff) == Some(2) && rd32(a - 4).is_some_and(|c| c >= 1 && c < 400))
        .map(|(_, a)| a).collect();
    let (Some(&lo), Some(&hi)) = (lists.iter().min(), lists.iter().max()) else { log("odshows: no lists"); return; };
    log(&format!("odshows: {} lists; stretch {:#x}..{:#x}:{}", lists.len(), lo - 0x40, hi + 0x100, hex_around(lo, 0x40, hi - lo + 0x140)));
    let mut ids: Vec<u32> = Vec::new();
    let mut hashes: Vec<u32> = Vec::new();
    let mut a = lo - 0x40;
    while a < hi + 0x100 {
        let mut b = [0u8; 16];
        if read(a, &mut b) && b[0] == 0x0f && b[1..5] == [0xaa; 4] {
            hashes.push(u32::from_le_bytes(b[8..12].try_into().unwrap()));
            ids.push(u32::from_le_bytes(b[12..16].try_into().unwrap()));
            a += 16;
        } else { a += 4; }
    }
    for &l in &lists { if let Some(id) = rd32(l - 0x14) { ids.push(id); } }
    log(&format!("odshows: list ids and 0x0f ids {:x?}; 0x0f hashes {:x?}", ids, hashes));
    let found = find_u32s_in(&ids, 12, 0x1_0000_0000, 0x1_8000_0000);
    for n in &ids {
        for &a in found.get(n).map(Vec::as_slice).unwrap_or(&[]) {
            if a >= lo - 0x40 && a < hi + 0x100 { continue; }
            log(&format!("odshows: id {n:#x} at {a:#x}:{}", hex_around(a, 0x40, 0xa0)));
        }
    }
    let entries = find_u32s(&hashes, 60);
    for h in &hashes {
        let name = text_of(*h, &entries);
        let at: Vec<String> = entries.get(h).map(|v| v.iter().take(6).map(|a| format!("{a:#x}")).collect()).unwrap_or_default();
        log(&format!("odshows: hash {h:#010x}: text {name:?}; copies at {at:?}"));
    }
    log("odshows: done");
}

/// Seventeenth log: the five shows are lists {id, 0, type 0x02, aa*4, count, record numbers} (ids 0x2176bd.. stable
/// across sessions) and nothing holds their ids, so the game finds objects by number some other way. Adding a show needs
/// that: (1) a table that turns a number into an object's place: the episode records 0x20222f..0x202241 sit 0x50 apart,
/// so it shows as a run of 19 values 0x50 apart (u32 offsets or u64 pointers); (2) what lists the shows: the station and
/// the show keys looked up in the hash index.
fn links(start: usize, count: usize, base: usize) {
    let t0 = std::time::Instant::now();
    // (1) runs of 18 steps of exactly 0x50, as u32 or as u64
    let mut runs = 0;
    each_chunk_in(0x1_0000_0000, 0x1_8000_0000, |at, b| {
        for w in [4usize, 8] {
            let v = |i: usize| -> u64 { if w == 4 { u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as u64 } else { u64::from_le_bytes(b[i..i + 8].try_into().unwrap()) } };
            let mut i = 0;
            while i + w * 20 <= b.len() {
                if v(i + w).wrapping_sub(v(i)) == 0x50 && (1..18).all(|k| v(i + w * (k + 1)).wrapping_sub(v(i + w * k)) == 0x50) && runs < 20 {
                    runs += 1;
                    let a = at + i;
                    log(&format!("odlink: run of 0x50 steps ({w}-byte) at {a:#x} first {:#x}; table start if this is 0x20222f: {:#x}:{}",
                        v(i), a.wrapping_sub(w * 0x20222f), hex_around(a, 0x40, 0x100)));
                    i += w * 18;
                } else { i += w; }
            }
        }
    });
    log(&format!("odlink: {runs} runs in {:.0} s", t0.elapsed().as_secs_f32()));
    // (2) the station, shows, episodes and titles by hash
    let keys: [(u32, &str); 13] = [(0x48548c26, "On Demand station"), (0x167d345f, "show VCTS"), (0xe7c61ca5, "show Safe Trap"),
        (0x52f89b7a, "show FMM"), (0x8ed8dc4e, "show Final Act"), (0x4229204a, "show Drunk Kings"), (0x94934b51, "title VCTS 47"),
        (0xdc1b415b, "title Safe Trap 21"), (0x035291c5, "0x0f hash of show list 0x2176bd"), (0x3de641db, "0x0f hash 2"),
        (0xedbd5cf7, "episode VCTS 47"), (0x6c585bec, "Emotion 98.3"), (0xa7e557a1, "VCRR")];
    for (k, what) in keys {
        match offset_in(start, count, k) {
            Some(o) => log(&format!("odlink: {what} {k:#010x} -> +{o:#x}:{}", hex_around(base + o as usize, 0x30, 0x120))),
            None => log(&format!("odlink: {what} {k:#010x} not in the index")),
        }
    }
    // the show lists by id, as hashes
    for id in [0x2176bdu32, 0x2176c3, 0x2176c8, 0x2176cf, 0x2176d3, 0x20222e, 0x20222f] {
        log(&format!("odlink: number {id:#x} in the index: {:?}", offset_in(start, count, id)));
    }
    log("odlink: done");
}

/// Eighteenth log: the hash index holds the episodes but no show, station or title keys, and no run of 0x50-step
/// pointers led to the records. Every object is preceded by its own number (0x202240 then type 0x11; 0x2176bd then the
/// show list), so the game may find numbers through sorted {number, offset} pairs: look for 0x20222f, 0x202230, 0x202231
/// 8 bytes apart. And which hash-index entries land on the show lists and on object 0x20222e (the episodes' parent).
fn links2(start: usize, count: usize, base: usize) {
    let t0 = std::time::Instant::now();
    let found = find_u32s(&[0x202230, 0x2176c3, 0x20222e, 0x2176bd], 400);
    log(&format!("odlink2: numbers searched in {:.0} s", t0.elapsed().as_secs_f32()));
    let mut lists = Vec::new();
    for (&n, at) in &found {
        for &a in at {
            let (p, q) = (rd32(a - 8), rd32(a + 8));
            if p == Some(n - 1) && q == Some(n + 1) {
                log(&format!("odlink2: {n:#x} in sorted pairs at {a:#x} ({}):{}", region_text(a), hex_around(a, 0x40, 0xa0)));
            }
            if p == Some(n - 2) && q == Some(n + 2) || rd32(a - 4) == Some(n - 1) && rd32(a + 4) == Some(n + 1) {
                log(&format!("odlink2: {n:#x} in a sorted u32 run at {a:#x} ({}):{}", region_text(a), hex_around(a, 0x40, 0xa0)));
            }
            // an object's own number: followed by 0 or a type byte with aa flags
            let mut b = [0u8; 12];
            if read(a, &mut b) && (b[5..9] == [0xaa; 4] || b[9..12] == [0xaa; 3] || b[6..8] == [0xaa; 2]) {
                log(&format!("odlink2: object {n:#x} at {a:#x} (+{:#x} from data start):{}", a.wrapping_sub(base), hex_around(a, 0x40, 0x100)));
                if n == 0x2176bd || n == 0x2176c3 { lists.push(a); }
                if n == 0x20222e { lists.push(a); }
            }
        }
    }
    // hash-index entries whose offset lands within 0x20 of those objects
    let mut hits = 0;
    for i in 0..count {
        let (Some(h), Some(o)) = (rd32(start + 8 * i), rd32(start + 8 * i + 4)) else { continue };
        let at = base + o as usize;
        if let Some(&l) = lists.iter().find(|&&l| at + 0x20 >= l && at <= l + 0x20) {
            hits += 1;
            log(&format!("odlink2: index entry {h:#010x} -> +{o:#x} lands {} bytes from object at {l:#x}", at as isize - l as isize));
        }
    }
    log(&format!("odlink2: {hits} index entries land on them; index {count} entries; done in {:.0} s", t0.elapsed().as_secs_f32()));
}

/// Nineteenth log: no sorted number table and no index entry leads to the show lists (the hash index has only 493
/// entries, the episodes among them). The list of show 0x2176bd sits at data start +0x5ec994, and a second copy of that
/// stretch lives in a 16 MB heap block. The game must hold pointers to what it uses: which 8-byte pointers lead into
/// the five show lists and the episode records, and what surrounds them (a station object, a number map...)?
fn links3(base: usize) {
    let t0 = std::time::Instant::now();
    let first = base + 0x5ec994;
    if rd32(first) != Some(0x2176bd) { log(&format!("odlink3: show list 0x2176bd is not at {first:#x}:{}", hex_around(first, 0x20, 0x40))); return; }
    // the five lists: "{number} 0 02 aa aa aa aa" within 0x400 of each other
    let mut lists = vec![first];
    let mut a = first + 4;
    while a < first + 0x400 && lists.len() < 5 {
        let mut b = [0u8; 13];
        if read(a, &mut b) && b[4..8] == [0; 4] && b[8] == 2 && b[9..13] == [0xaa; 4] { lists.push(a); }
        a += 4;
    }
    log(&format!("odlink3: show lists {:x?} numbers {:x?}", lists, lists.iter().map(|&l| rd32(l).unwrap_or(0)).collect::<Vec<_>>()));
    // the episode records: the run of type 0x11 records 0x50 apart near the episode offsets
    let rec = base + 0xfe414; // Drunk Kings #402's offset: a record a little after it
    let mut ranges: Vec<(usize, usize)> = lists.iter().map(|&l| (l, l + 0x7f)).collect();
    ranges.push((rec - 0x600, rec + 0x600));
    ranges.push((base + 0x5ec994 - 0x100, base + 0x5ec994 - 1));
    ranges.sort();
    let found = find_pointers_into(&ranges);
    log(&format!("odlink3: pointers searched in {:.0} s", t0.elapsed().as_secs_f32()));
    for (i, r) in ranges.iter().enumerate() {
        for &w in found.get(&i).map(Vec::as_slice).unwrap_or(&[]) {
            let v = rq(w);
            log(&format!("odlink3: pointer at {w:#x} ({}) -> {v:#x} (+{:#x} into {:#x}..):{}", region_text(w), v - r.0, r.0, hex_around(w, 0x60, 0x100)));
        }
    }
    log(&format!("odlink3: done in {:.0} s", t0.elapsed().as_secs_f32()));
}

/// Twentieth log: nothing in memory points at the show lists (the game finds them by number when it needs them), so
/// catch the code that reads them: hardware read watchpoints (watch.rs) on Safe Trap's and VCTS's list counts, Safe
/// Trap #021's record header and its 0x0f object, for 8 minutes while the user browses ON DEMAND. The readers' addresses
/// and stacks go to Ghidra: that code shows how a number becomes an object and where the station's shows come from.
#[cfg(feature = "dev")]
fn watch_shows(base: usize, first_record: usize) {
    let lists: Vec<usize> = { let first = base + 0x5ec994; let mut v = vec![first]; let mut a = first + 4;
        while a < first + 0x400 && v.len() < 5 { let mut b = [0u8; 13];
            if read(a, &mut b) && b[4..8] == [0; 4] && b[8] == 2 && b[9..13] == [0xaa; 4] { v.push(a); } a += 4; } v };
    let st = lists.iter().copied().find(|&l| rd32(l) == Some(0x2176cf));
    let vc = lists.iter().copied().find(|&l| rd32(l) == Some(0x2176bd));
    let rec = (first_record != 0).then(|| first_record + 16 * 0x50).filter(|&r| rd32(r) == Some(0x20223e));
    let (Some(st), Some(vc), Some(rec)) = (st, vc, rec) else {
        log(&format!("odwatch: not found: Safe Trap list {st:x?}, VCTS list {vc:x?}, record 0x20223e {:x?} (first record {first_record:#x})", rec)); return; };
    log(&format!("odwatch: Safe Trap list {st:#x}:{}", hex_around(st, 0, 0x60)));
    log(&format!("odwatch: record 0x20223e {rec:#x}:{}", hex_around(rec, 0, 0x50)));
    for a in [st + 0x10, vc + 0x10, rec, st + 0x28] {
        let v = a as u64;
        unsafe { crate::watch::vi_watch_set(&v); }
    }
    log("odwatch: watching for 8 minutes: open ON DEMAND, look at the shows and their episodes, play one");
    for m in 1..=16 {
        std::thread::sleep(std::time::Duration::from_secs(30));
        let n = crate::watch::reapply();
        if m % 2 == 0 { log(&format!("odwatch: {} min ({n} threads)", m / 2)); unsafe { crate::watch::vi_watch_dump(std::ptr::null()); } }
    }
    unsafe { crate::watch::vi_watch_clear(std::ptr::null()); }
    log("odwatch: done");
}
#[cfg(not(feature = "dev"))]
fn watch_shows(_: usize, _: usize) { log("odwatch: needs the dev build"); }

/// Twenty-first log: the episode record is read by image+0x2461d10 {station, episode hash} -> available?, called only
/// from script native image+0x4bf66f0: the ON DEMAND menu is a script that asks natives for its shows and episodes. Log
/// those natives (natlog.rs ON DEMAND mode, 10 minutes) while the user browses ON DEMAND.
#[cfg(feature = "dev")]
fn od_natives() {
    crate::natlog::OD_MODE.store(true, std::sync::atomic::Ordering::SeqCst);
    let r = unsafe { crate::natlog::vi_natlog_on(std::ptr::null()) };
    log(&format!("odnat: native logging on ({r}; 0 = ok) for 10 minutes: open ON DEMAND, step through the shows, open View Episodes on each, play one"));
}
#[cfg(not(feature = "dev"))]
fn od_natives() { log("odnat: needs the dev build"); }

/// Twenty-second log: the menu script asks native image+0x4bf66f0 about 21 episode hashes it already holds, show by
/// show (DK 5, Final Act 5, FMM 6, Safe Trap 3, VCTS 2): the shows and episodes are the script's own data. Find that
/// data: 8-byte-aligned copies of the hashes, show keys and title keys, grouped by 64 KB block; dump blocks with 5+.
const OD_ALL: [u32; 33] = [0x6478a208, 0x8b857015, 0x41c6dc99, 0x2f13b733, 0x634e9fb4, 0x89b9a10b, 0x5c7cc68e, 0xf647fa26,
    0xc90e1fb3, 0xf86c6b86, 0x4ab68b88, 0x5824a664, 0x666e42f7, 0xb1e9d9ed, 0xa2203a5a, 0x4cf79006, 0x10162c39, 0xe1d74fbc,
    0xf34f72ac, 0xedbd5cf7, 0xa36c4852, 0x167d345f, 0xe7c61ca5, 0x52f89b7a, 0x8ed8dc4e, 0x4229204a, 0x94934b51, 0x00339f40,
    0xdc1b415b, 0xb1e2c9e9, 0x2d329083, 0x397e2a72, 0x38485e07];
fn script_lists() {
    let t0 = std::time::Instant::now();
    let found = find_u32s(&OD_ALL, 60);
    let mut blocks: HashMap<usize, Vec<(usize, u32)>> = HashMap::new();
    for (&k, at) in &found { for &a in at { if a % 8 == 0 { blocks.entry(a >> 16).or_default().push((a, k)); } } }
    log(&format!("odscript: searched in {:.0} s; {} blocks", t0.elapsed().as_secs_f32(), blocks.len()));
    let mut list: Vec<_> = blocks.into_iter().collect();
    list.sort_by_key(|(_, v)| std::cmp::Reverse(v.iter().map(|x| x.1).collect::<HashSet<_>>().len()));
    for (b, mut v) in list.into_iter().take(12) {
        let kinds = v.iter().map(|x| x.1).collect::<HashSet<_>>().len();
        v.sort();
        log(&format!("odscript: block {:#x}: {} copies of {kinds} keys ({}): {:x?}", b << 16, v.len(), region_text(b << 16), v.iter().take(60).collect::<Vec<_>>()));
        if kinds < 5 { continue; }
        let (lo, hi) = (v[0].0, v[v.len() - 1].0);
        log(&format!("odscript: dump {:#x}..:{}", lo - 0x100, hex_around(lo, 0x100, (hi - lo + 0x200).min(0x3000))));
    }
    log("odscript: done");
}

/// Twenty-fourth log: no native hands the menu its episode hashes; it holds them itself, so they are constants in the
/// menu script's bytecode (pushes of 4-byte values, not 8-aligned). Find every byte-aligned copy of the 21 episode hashes;
/// places with 10+ of them within 64 KB are the script code: dump it (bytes before the first to after the last).
fn script_code() {
    let t0 = std::time::Instant::now();
    let keys: HashSet<u32> = OD_ALL[..21].iter().copied().collect();
    let mut low = vec![false; 1 << 16];
    for &k in &keys { low[(k & 0xffff) as usize] = true; }
    let mut hits: Vec<(usize, u32)> = Vec::new();
    each_chunk(|at, b| {
        for i in 0..b.len().saturating_sub(4) {
            let v = u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
            if low[(v & 0xffff) as usize] && keys.contains(&v) && i % 8 != 0 && hits.len() < 4000 { hits.push((at + i, v)); }
        }
    });
    log(&format!("odcode: {} unaligned copies in {:.0} s", hits.len(), t0.elapsed().as_secs_f32()));
    hits.sort();
    let mut i = 0;
    let mut shown = 0;
    while i < hits.len() {
        let mut j = i;
        while j + 1 < hits.len() && hits[j + 1].0 - hits[j].0 < 0x4000 { j += 1; }
        let kinds = hits[i..=j].iter().map(|h| h.1).collect::<HashSet<_>>().len();
        if kinds >= 10 && shown < 6 {
            shown += 1;
            let (lo, hi) = (hits[i].0, hits[j].0);
            log(&format!("odcode: {kinds} hashes in {lo:#x}..{hi:#x} ({}); at {:x?}", region_text(lo), hits[i..=j].iter().take(40).collect::<Vec<_>>()));
            log(&format!("odcode: dump:{}", hex_around(lo, 0x200, (hi - lo + 0x300).min(0x4000))));
        }
        i = j + 1;
    }
    log("odcode: done");
}

/// Twenty-fifth log: no bytecode holds the hashes; the places with many of them are game data: (A) an array of
/// 0x1c-byte entries {show text key, episode hash, flag, f32 position, f32 position, f32 length, flags} (20 entries), (B) an
/// array of 0x18-byte entries {ptr, u32 episode hash, u32 flag, f32} (21 entries), (C) a sorted {episode hash, u32 key}
/// table. Watch the Drunk Kings #402 entry of each while the user opens ON DEMAND: whoever reads them builds the menu.
#[cfg(feature = "dev")]
fn watch_lists() {
    let found = find_u32s(&[0x6478a208], 200);
    let mut a = None; let mut b = None; let mut c = None;
    for &p in found.get(&0x6478a208).map(Vec::as_slice).unwrap_or(&[]) {
        if a.is_none() && rd32(p - 4) == Some(0x4229204a) { a = Some(p - 4); }
        else if b.is_none() && p % 8 == 0 && rq(p - 8) > 0x1_0000_0000 && rq(p - 8) < 0x8000_0000_0000 && rd32(p + 4).is_some_and(|f| f <= 1) { b = Some(p); }
        else if c.is_none() && rd32(p + 4).is_some_and(|k| k == 0x06d90cdf) { c = Some(p); }
    }
    log(&format!("odwatch2: A {a:x?} B {b:x?} C {c:x?}"));
    A_AT.store(a.unwrap_or(0), std::sync::atomic::Ordering::Relaxed); B_AT.store(b.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
    for (n, x) in [("A", a), ("B", b), ("C", c)] {
        let Some(x) = x else { continue };
        log(&format!("odwatch2: {n} at {x:#x} ({}):{}", region_text(x), hex_around(x, 0x40, 0xc0)));
        let v = x as u64; unsafe { crate::watch::vi_watch_set(&v); }
    }
    // twenty-sixth log: A and B are script memory (only the script VM reads them); B's entries start with a pointer
    // shared by all of them: what it points at, and the text in the script area around the bytecode (0x28118...)
    if let Some(b) = b {
        let p = rq(b - 8);
        log(&format!("odwatch2: B's pointer {p:#x} ({}):{}", region_text(p), hex_around(p, 0x40, 0x100)));
        log(&format!("odwatch2: B from its start:{}", hex_around(b - 0x188, 0x80, 0x280)));
    }
    log("odwatch2: watching for 8 minutes: open ON DEMAND now, step through the shows, open View Episodes, play one");
    let mut dumped = false;
    for m in 1..=16 {
        std::thread::sleep(std::time::Duration::from_secs(30));
        if !dumped { dumped = dump_script(); }
        let n = crate::watch::reapply();
        if m % 2 == 0 { log(&format!("odwatch2: {} min ({n} threads)", m / 2)); unsafe { crate::watch::vi_watch_dump(std::ptr::null()); } }
    }
    unsafe { crate::watch::vi_watch_clear(std::ptr::null()); }
    log("odwatch2: done");
}
#[cfg(not(feature = "dev"))]
fn watch_lists() { log("odwatch2: needs the dev build"); }

/// Twenty-eighth test: the script VM's opcodes and operands are decoded now (opcode word * 0x3315, operand bytes
/// xor key then * 0x6d), so save the whole menu script: its code, its program object and the script's data areas,
/// as od_dump_<address>.bin files next to the log. Returns true once saved.
static A_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static B_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "dev")]
fn dump_script() -> bool {
    use std::sync::atomic::Ordering;
    let rbp = crate::watch::VM_CTX[0].load(Ordering::Acquire);
    if rbp == 0 { return false; }
    let rsp = crate::watch::VM_CTX[1].load(Ordering::Relaxed); let rsi = crate::watch::VM_CTX[2].load(Ordering::Relaxed);
    let s = rq(rbp + 0x48); let prog = rq(rsp + 0x50); let prog2 = rq(s + 8); let code = rq(prog + 0xe8);
    log(&format!("odscript: thread {rbp:#x} state {s:#x} program {prog:#x} (state+8 {prog2:#x}) code {code:#x} pc {rsi:#x}"));
    log(&format!("odscript: thread:{}", hex_around(rbp, 0, 0x200)));
    log(&format!("odscript: state:{}", hex_around(s, 0, 0x80)));
    log(&format!("odscript: program:{}", hex_around(prog, 0, 0x200)));
    // every pointer in the program object and the state: the start of what it points at
    for base in [prog, s] {
        for i in 0..0x40 { let v = rq(base + 8 * i);
            if v > 0x10000 && v < 0x8000_0000_0000 && v % 4 == 0 && rq(v) != 0 {
                log(&format!("odscript: [{base:#x}+{:#x}] -> {v:#x} ({}):{}", 8 * i, region_text(v), hex_around(v, 0, 0x60)));
            } }
    }
    // test 28: the code (pc) sits in one 85 MB block; also every area the state points at, and the blocks of A and B
    let mut targets: Vec<(usize, usize)> = vec![(rsi, 256 << 20)];
    if code != 0 { targets.push((code, 256 << 20)); }
    for i in 0..0x40 { let v = rq(s + 8 * i); if v > 0x10000 && v < 0x8000_0000_0000 { targets.push((v, 64 << 20)); } }
    let dir = std::path::Path::new(&std::env::var("LOCALAPPDATA").unwrap_or_default()).join("larp").join("mods");
    let all = regions();
    let mut saved: Vec<usize> = Vec::new(); let mut any = false;
    for (t, cap) in targets {
        let Some(&(rb, rs)) = all.iter().find(|&&(b, n)| t >= b && t < b + n) else { continue };
        if saved.contains(&rb) { continue; }
        saved.push(rb);
        if rs > cap { log(&format!("odscript: skip region {rb:#x} +{rs:#x}")); continue; }
        let mut buf = vec![0u8; rs];
        if !read(rb, &mut buf) { log(&format!("odscript: can't read {rb:#x}")); continue; }
        let f = dir.join(format!("od_dump_{rb:x}.bin"));
        match std::fs::write(&f, &buf) { Ok(()) => { any = true; log(&format!("odscript: saved {rb:#x} +{rs:#x} to {}", f.display())) } Err(e) => log(&format!("odscript: {e}")) }
    }
    // A and B (1 MB around each; A's block is too big to save whole)
    for (n, x) in [("A", A_AT.load(Ordering::Relaxed)), ("B", B_AT.load(Ordering::Relaxed))] {
        if x == 0 { continue; }
        let lo = (x & !0xfff).saturating_sub(0x80000); let mut buf = vec![0u8; 0x100000];
        if read(lo, &mut buf) { let f = dir.join(format!("od_dump_{lo:x}.bin")); if std::fs::write(&f, &buf).is_ok() { log(&format!("odscript: saved {n} area {lo:#x} +0x100000")); } }
    }
    any

}

pub fn catalog() {
    if !catalog_enabled() { return; }
    std::thread::sleep(std::time::Duration::from_secs(60));
    let t0 = std::time::Instant::now();
    log("odcat2: looking for the audio metadata index holding the ON DEMAND episode ids (read-only)");
    let ids: Vec<u32> = EPISODES.iter().map(|e| e.0).collect();
    // the metadata lives in one large block (twelfth log: 0x10e6e0000 +0x3af20000); search the big blocks first
    let found = find_u32s_in(&ids, 400, 0x1_0000_0000, 0x1_8000_0000);
    log(&format!("odcat2: ids searched in {:.0} s", t0.elapsed().as_secs_f32()));
    // index hits: the id, then an offset below 16 MB, with sorted neighbours
    let mut indexes: Vec<(usize, usize)> = Vec::new();
    for (&id, at) in &found {
        for &a in at {
            let (Some(off), Some(prev), Some(next)) = (rd32(a + 4), rd32(a - 8), rd32(a + 8)) else { continue };
            if off >= 0x0100_0000 || prev >= id || next <= id { continue; }
            let (s, n) = index_around(a);
            if n < 50 || indexes.iter().any(|&(x, _)| x == s) { continue; }
            indexes.push((s, n));
            log(&format!("odcat2: index at {s:#x}, {n} entries ({}); header:{}", region_text(s), hex_around(s, 0x40, 0x60)));
        }
    }
    for &(start, count) in &indexes {
        if EPISODES.iter().any(|e| offset_in(start, count, e.0).is_none()) { continue; }
        let offs: Vec<Option<u32>> = EPISODES.iter().map(|e| offset_in(start, count, e.0)).collect();
        log(&format!("odcat2: index {start:#x}: episode offsets {:x?}", offs));
        // the data's start (thirteenth log: the episode objects hold no text keys, so they cannot point the way): RAGE
        // metadata objects start with a type byte and then flags, unset ones 0xaaaaaaaa. Every place in the 128 MB before
        // the index with "?? aa aa aa aa" proposes a start for one sample entry; the start most other samples agree with
        // wins. The index's own count sits just before it (u32 at -8).
        let total = rd32(start - 8).unwrap_or(0) as usize;
        let n = if total > count && total < 2_000_000 { total } else { count };
        log(&format!("odcat2: index {start:#x}: count before it {total} (sorted run {count})"));
        let span = 0x0800_0000usize;
        let lo = start.saturating_sub(span);
        let mut buf = vec![0u8; span + 0x0100_0000];
        let got = (0..buf.len() / 0x1000).filter(|i| read(lo + i * 0x1000, &mut buf[i * 0x1000..(i + 1) * 0x1000])).count();
        let flagged = |a: usize| a >= lo && a + 5 <= lo + buf.len() && buf[a - lo + 1..a - lo + 5] == [0xaa; 4];
        let samples: Vec<usize> = (0..64).filter_map(|k| rd32(start + 8 * (k * n / 64) + 4)).map(|o| o as usize).collect();
        let mut best = (0usize, 0usize);
        for &o0 in samples.iter().take(4) {
            for p in 0..buf.len().saturating_sub(5) {
                if buf[p + 1..p + 5] != [0xaa; 4] { continue; }
                let Some(b) = (lo + p).checked_sub(o0) else { continue };
                let score = samples.iter().filter(|&&o| flagged(b + o)).count();
                if score > best.1 { best = (b, score); }
            }
        }
        log(&format!("odcat2: index {start:#x}: {got} pages read; best start {:#x} with {} of {} samples flagged", best.0, best.1, samples.len()));
        let mut bases = HashSet::new();
        if best.1 >= 8 { bases.insert(best.0); }
        log(&format!("odcat2: index {start:#x}: data starts at {:x?}", bases));
        if bases.is_empty() {
            // a guess to look at: the data right after a header at the start of the index's allocation
            let (rb, ..) = region_of(start);
            for b in [rb, rb + 8, rb + 0x10] { bases.insert(b); }
            log(&format!("odcat2: index {start:#x}: no start found by the keys; trying the region start {rb:#x}"));
        }
        for &base in bases.iter().take(3) {
            log(&format!("odcat2: data {base:#x} ({}); before it:{}", region_text(base), hex_around(base, 0x40, 0x80)));
            // everything from just before the first episode to past the last: the shows' objects may sit between
            let (lo, hi) = (offs.iter().flatten().min().copied().unwrap_or(0) as usize, offs.iter().flatten().max().copied().unwrap_or(0) as usize);
            log(&format!("odcat2: data +{lo:#x}..+{:#x}:{}", hi + 0x80, hex_around(base + lo, 0x100, hi - lo + 0x180)));
            let first_record = if unlock_enabled() { unlock_locked(base + offs[6].unwrap_or(0) as usize + 0x10) } else { 0 };
            let _ = first_record; let _ = script_lists; let _ = od_natives; let _ = script_code; watch_lists();
            for (e, off) in EPISODES.iter().zip(&offs) {
                let Some(off) = off else { continue };
                let o = base + *off as usize;
                log(&format!("odcat2: {} (id {:#010x}) object at +{off:#x} = {o:#x}:{}", e.3, e.0, hex_around(o, 0x20, 0x140)));
            }
        }
    }
    log(&format!("odcat2: done in {:.0} s", t0.elapsed().as_secs_f32()));
}
