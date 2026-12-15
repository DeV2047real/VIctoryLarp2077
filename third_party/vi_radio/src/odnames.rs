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

fn image_base() -> usize { unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as usize } }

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

fn ptr_note(p: usize, img: usize) -> String {
    if p >= img && p < img + 0x2000_0000 { format!("image+{:#x}", p - img) } else { format!("{p:#x}") }
}

pub fn run(_st: usize) {
    let t0 = std::time::Instant::now();
    let img = image_base();
    log(&format!("odtree: reading the ON DEMAND parent/child table and naming its keys (image {img:#x}; takes a few minutes)"));
    // 1. the table: rows {0x48548c26, child, 0|1} 12 bytes apart
    let hits = find_u32s(&[crate::ondemand::ON_DEMAND_HASH], 200).remove(&crate::ondemand::ON_DEMAND_HASH).unwrap_or_default();
    let row = |a: usize| -> Option<(u32, u32, u32)> { Some((rd32(a)?, rd32(a + 4)?, rd32(a + 8)?)) };
    let mut tables = Vec::new();
    let mut headers: Vec<(usize, usize)> = Vec::new();
    for &a in &hits {
        let (Some(r0), Some(r1)) = (row(a), row(a + 12)) else { continue };
        if r0.2 <= 1 && r1.0 == r0.0 && r1.2 <= 1 && !tables.iter().any(|&(s, e)| a >= s && a <= e) {
            // back to the vtable: the first 8-aligned qword before the rows that points into the image
            let mut h = a & !7;
            let mut found = 0;
            while h > (a & !7) - 0x2000 { h -= 8; let q = rq(h); if q >= img && q < img + 0x2000_0000 { found = h; break; } }
            tables.push((a, a + 12 * 200));
            log(&format!("odtree: rows at {a:#x}, header at {found:#x} ({}):{}", region_text(a),
                         if found != 0 { hex_around(found, 0x20, 0x60) } else { String::new() }));
            if found != 0 {
                headers.push((found, found + 0x28));
                log(&format!("odtree: vtable {}", ptr_note(rq(found), img)));
                let rows_start = found + 0x28;
                let n = rd32(found + 0x18).unwrap_or(0).min(400) as usize;
                log(&format!("odtree: {n} rows from {rows_start:#x} (count read at header+0x18; check it against the dump)"));
            }
        }
    }
    // walk each table's rows both ways from the first ON DEMAND row while they look like rows (flag 0/1)
    let mut all: Vec<(u32, u32, u32)> = Vec::new();
    for &(a, _) in &tables {
        let mut s = a;
        while let Some(r) = row(s - 12) { if r.2 > 1 || r.0 == 0 || s - 12 < a - 12 * 400 { break; } s -= 12; }
        let mut e = a;
        while let Some(r) = row(e) { if r.2 > 1 || r.0 == 0 || e > a + 12 * 400 { break; } e += 12; }
        log(&format!("odtree: table {s:#x}..{e:#x}, {} rows:", (e - s) / 12));
        let mut x = s;
        while x < e { let r = row(x).unwrap(); log(&format!("  {x:#x}: {:#010x} -> {:#010x} flag {}", r.0, r.1, r.2)); all.push(r); x += 12; }
        break;
    }
    // 2. who points at the header (the owner, for Ghidra)
    headers.sort();
    for (k, at) in find_pointers_into(&headers) {
        for p in at {
            log(&format!("odtree: {p:#x} ({}) points at {:#x} (header {:#x}):{}", region_text(p), rq(p), headers[k].0,
                         hex_around(p, 0x40, 0xc0)));
        }
    }
    // 3. names: text-table entries {key, 0, object} with object+8 -> text, or {key, 0, text}
    let mut keys: Vec<u32> = all.iter().flat_map(|r| [r.0, r.1]).collect();
    keys.extend([0x167d345fu32, 0xe7c61ca5, 0x94934b51]);
    keys.sort();
    keys.dedup();
    let found = find_u32s(&keys, 200);
    log(&format!("odtree: {} keys searched in {:.0} s", keys.len(), t0.elapsed().as_secs_f32()));
    let od_children: HashSet<u32> = all.iter().filter(|r| r.0 == crate::ondemand::ON_DEMAND_HASH).map(|r| r.1).collect();
    for k in &keys {
        let at = found.get(k).cloned().unwrap_or_default();
        let mut names = Vec::new();
        for &a in &at {
            if rd32(a + 4) != Some(0) { continue; }
            let o = rq(a + 8);
            if let Some(t) = text_at(rq(o + 8)) { names.push(t); } else if let Some(t) = text_at(o) { names.push(format!("(direct) {t}")); }
        }
        names.sort();
        names.dedup();
        log(&format!("odtree: key {k:#010x}{}: {} copies, text {:?}", if od_children.contains(k) { " (ON DEMAND child)" } else { "" },
                     at.len(), names));
        if od_children.contains(k) || *k == 0x167d345f {
            let mut shown = HashSet::new();
            for &a in at.iter().take(40) {
                if tables.iter().any(|&(s, e)| a >= s - 12 * 400 && a <= e) { continue; }
                if !shown.insert(a & !0x7f) { continue; }
                log(&format!("  {a:#x} ({}):{}", region_text(a), hex_around(a, 0x40, 0xc0)));
            }
        }
    }
    log(&format!("odtree: done in {:.0} s", t0.elapsed().as_secs_f32()));
}
