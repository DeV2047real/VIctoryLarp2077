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
const MOST_PARENTS: usize = 12;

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
