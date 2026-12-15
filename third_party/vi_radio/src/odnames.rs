//! Research (read-only, part of `dump_on_demand`): where the ON DEMAND shows and episodes are listed, once, 15 s after
//! the ON DEMAND station first plays. The fourth log (2026-12-15) gave the text keys of a show and its episodes; the
//! menu's script copies them into script values, and the game's own data holds them in records like
//! {show key, episode key, u32, 1, ptr, ptr}. This pass:
//! 1. finds every 4-aligned copy of those keys in all readable memory, with its region (base, size, kind) and the bytes
//!    around it;
//! 2. for regions holding several of the keys (the catalog, not one script value), the qwords pointing at or just
//!    before each copy: the array or object that lists the shows and episodes, and its count;
//! 3. dumps what the station's +0x5f8 object (changes per show) and +0x360 asset point at, with their regions.
//! All reads go through ReadProcessMemory on our own process, so memory freed meanwhile fails the read instead of the
//! game.
use crate::log;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, PAGE_GUARD, PAGE_NOACCESS};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// As the radio menu and the episode list showed them (2026-12-15 screenshots).
/// Text keys from the fourth log, and two keys stored beside the show's in the game's data.
const KEYS: [(u32, &str); 9] = [(0x167d345f, "show Vice City True Stories"), (0xd95e4942, "episode Fatal Incursion"),
    (0xa4aa3661, "episode Drunk Kings"), (0x0e4dacc7, "episode The Safe Trap"), (0x83b15aab, "Camila Fuentes"),
    (0x75787adf, "Camila Fuentes"), (0xedbd5cf7, "beside the show"), (0xe7c61ca5, "beside the show"),
    (0x48548c26, "ON DEMAND station")];
const MOST_KEY_HITS: usize = 60;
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

/// 4-aligned u32s equal to any of `keys`: key -> where (at most MOST_KEY_HITS each).
fn find_u32s(keys: &[u32]) -> HashMap<u32, Vec<usize>> {
    let mut out: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut low = vec![false; 1 << 16];
    for &k in keys { low[(k & 0xffff) as usize] = true; }
    each_chunk(|at, b| {
        for (i, q) in b.chunks_exact(4).enumerate() {
            let v = u32::from_le_bytes(q.try_into().unwrap());
            if low[(v & 0xffff) as usize] && keys.contains(&v) {
                let e = out.entry(v).or_default();
                if e.len() < MOST_KEY_HITS { e.push(at + 4 * i); }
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

fn dump_ptr(what: &str, p: usize, len: usize) {
    if p == 0 { log(&format!("odcat: {what}: null")); return; }
    log(&format!("odcat: {what} -> {p:#x} ({}):{}", region_text(p), hex_around(p, 0, len)));
}

pub fn run(st: usize) {
    let t0 = std::time::Instant::now();
    log("odcat: looking for the ON DEMAND catalog: the shows' and episodes' keys, the records holding them and what points at those (takes a few minutes)");
    // 3 first, while the episode plays
    let asset = rq(st + 0x360);
    dump_ptr("station +0x360 (asset)", asset, 0x200);
    let cur = rq(st + 0x5f8);
    dump_ptr("station +0x5f8 (playing)", cur, 0x100);
    if cur != 0 {
        for o in [0usize, 8, 0x18] { dump_ptr(&format!("station +0x5f8 object +{o:#x}"), rq(cur + o), 0x200); }
    }
    let keys: Vec<u32> = KEYS.iter().map(|k| k.0).collect();
    let found = find_u32s(&keys);
    log(&format!("odcat: keys searched in {:.0} s", t0.elapsed().as_secs_f32()));
    // which regions hold several different keys
    let mut per_region: HashMap<usize, HashSet<u32>> = HashMap::new();
    for (k, at) in &found { for &a in at { per_region.entry(region_of(a).0).or_default().insert(*k); } }
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for &(key, what) in &KEYS {
        let at = found.get(&key).cloned().unwrap_or_default();
        log(&format!("odcat: key {key:#010x} ({what}) at {} places", at.len()));
        for a in at {
            let (base, ..) = region_of(a);
            let several = per_region.get(&base).map_or(0, HashSet::len);
            log(&format!("  {a:#x} ({}, {several} keys there):{}", region_text(a), hex_around(a, 0x40, 0xc0)));
            if several >= 2 && ranges.len() < 400 { ranges.push(((a & !7).saturating_sub(0x80), a + 4)); }
        }
    }
    ranges.sort();
    ranges.dedup();
    let parents = find_pointers_into(&ranges);
    log(&format!("odcat: pointers searched by {:.0} s", t0.elapsed().as_secs_f32()));
    let mut shown = HashSet::new();
    for (k, at) in &parents {
        let (lo, hi) = ranges[*k];
        for &p in at {
            let target = rq(p);
            log(&format!("odcat: {p:#x} ({}) points at {target:#x} (in {lo:#x}..{hi:#x})", region_text(p)));
            if shown.insert(p & !0x3f) { log(&format!("  around it:{}", hex_around(p, 0x60, 0x100))); }
        }
    }
    log(&format!("odcat: done in {:.0} s", t0.elapsed().as_secs_f32()));
}
