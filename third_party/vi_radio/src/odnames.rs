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
fn each_chunk(mut f: impl FnMut(usize, &[u8])) {
    let mut buf = vec![0u8; CHUNK];
    for (base, size) in regions() {
        let mut off = 0;
        while off < size {
            let n = (size - off).min(CHUNK);
            if read(base + off, &mut buf[..n]) { f(base + off, &buf[..n]); }
            off += CHUNK;
        }
    }
}

/// 4-aligned u32s equal to any of `keys`: key -> where (at most `most` each).
fn find_u32s(keys: &[u32], most: usize) -> HashMap<u32, Vec<usize>> {
    let mut out: HashMap<u32, Vec<usize>> = HashMap::new();
    let set: HashSet<u32> = keys.iter().copied().collect();
    let mut low = vec![false; 1 << 16];
    for &k in keys { low[(k & 0xffff) as usize] = true; }
    each_chunk(|at, b| {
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

pub fn run(_st: usize) {
    let t0 = std::time::Instant::now();
    log("odrec: reading the ON DEMAND episode records (takes a few minutes)");
    let mut keys: Vec<u32> = OD_EPISODES.to_vec();
    keys.extend(SHOW_KEYS);
    let found = find_u32s(&keys, 200);
    log(&format!("odrec: ids searched in {:.0} s", t0.elapsed().as_secs_f32()));
    // records: {type ptr (8-aligned, into the 0x28.. data), show u32, episode u32, text u32, 1}
    let mut types: HashMap<usize, usize> = HashMap::new();
    for e in OD_EPISODES {
        for &a in found.get(&e).map(Vec::as_slice).unwrap_or(&[]) {
            if (a - 4) % 8 != 0 || rd32(a + 8) != Some(1) { continue; }
            let t = rq(a - 12);
            if t > 0x1_0000_0000 && t < 0x100_0000_0000 { *types.entry(t).or_default() += 1; }
        }
    }
    log(&format!("odrec: record types (type ptr: episode records seen): {:x?}", types));
    // maps {key, 0, object}: each episode's and show's object
    for k in &keys {
        for &a in found.get(k).map(Vec::as_slice).unwrap_or(&[]) {
            if a % 8 != 0 || rd32(a + 4) != Some(0) { continue; }
            let o = rq(a + 8);
            if o < 0x1_0000_0000 || o > 0x100_0000_0000 { continue; }
            log(&format!("odrec: map entry {a:#x} key {k:#010x} -> object {o:#x}:{}", hex_around(o, 0, 0x60)));
        }
    }
    // every record of those types
    let type_set: Vec<u64> = types.keys().map(|&t| t as u64).collect();
    let mut records: Vec<usize> = Vec::new();
    if !type_set.is_empty() {
        let (lo, hi) = (*type_set.iter().min().unwrap(), *type_set.iter().max().unwrap());
        each_chunk(|at, b| {
            for (i, q) in b.chunks_exact(8).enumerate() {
                let v = u64::from_le_bytes(q.try_into().unwrap());
                if v >= lo && v <= hi && type_set.contains(&v) && records.len() < 400 { records.push(at + 8 * i); }
            }
        });
    }
    log(&format!("odrec: {} records of those types by {:.0} s", records.len(), t0.elapsed().as_secs_f32()));
    let mut texts: Vec<u32> = Vec::new();
    for &r in &records { for o in [8usize, 12, 16] { if let Some(v) = rd32(r + o) { texts.push(v); } } }
    texts.sort();
    texts.dedup();
    let entries = find_u32s(&texts, 60);
    log(&format!("odrec: {} keys named by {:.0} s", texts.len(), t0.elapsed().as_secs_f32()));
    let name = |k: Option<u32>| k.map(|k| format!("{k:#010x} {:?}", text_of(k, &entries).unwrap_or_default())).unwrap_or_default();
    for &r in &records {
        log(&format!("odrec: record {r:#x} type {:#x}: show {} | id {} | text {} | {:?} {:?}:{}", rq(r), name(rd32(r + 8)),
                     name(rd32(r + 12)), name(rd32(r + 16)), rd32(r + 20), rd32(r + 24), hex_around(r, 0x20, 0x60)));
    }
    // what points at the records
    let mut ranges: Vec<(usize, usize)> = records.iter().map(|&r| (r, r + 0x18)).collect();
    ranges.sort();
    ranges.dedup();
    for (k, at) in find_pointers_into(&ranges) {
        for p in at {
            log(&format!("odrec: {p:#x} ({}) points at {:#x} (record {:#x}):{}", region_text(p), rq(p), ranges[k].0, hex_around(p, 0x40, 0xc0)));
        }
    }
    log(&format!("odrec: done in {:.0} s", t0.elapsed().as_secs_f32()));
}
