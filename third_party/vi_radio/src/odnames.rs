//! Research (read-only, part of `dump_on_demand`): where the ON DEMAND shows and episodes are listed. Browsing them
//! leaves the radio object alone (second log, 2026-12-15), so this follows their names instead, once, 15 s after the
//! ON DEMAND station first plays:
//! 1. the shows' and episodes' names in memory (UTF-8 and UTF-16);
//! 2. the text objects whose +8 points at a name, and the text-table entries {key u32, 0 u32, object} that hold those
//!    objects (the layout setup.rs uses for The Vault): each name's text key;
//! 3. every other place each key is stored, with the bytes around it: the show and episode list should be among them.
//! All reads go through ReadProcessMemory on our own process, so memory freed meanwhile fails the read instead of the
//! game.
use crate::log;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, PAGE_GUARD, PAGE_NOACCESS};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// As the radio menu and the episode list showed them (2026-12-15 screenshots).
const NAMES: [&str; 8] = ["Vice City True Stories", "VICE CITY TRUE STORIES", "Drunk Kings", "Final Act", "The Safe Trap",
                          "Camila Fuentes", "The Last Front", "Fatal Incursion"];
const CHUNK: usize = 16 << 20;
const MOST_HITS: usize = 12;

fn regions() -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut a = 0x10000usize;
    unsafe {
        let mut m: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        while a < 0x7fff_ffff_0000 && VirtualQuery(a as *const _, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) != 0 {
            let (base, size) = (m.BaseAddress as usize, m.RegionSize);
            if m.State == MEM_COMMIT && m.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0 && m.Protect != 0 && size <= 1 << 28
                && m.Type != MEM_IMAGE {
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

/// Every region in chunks that overlap by `overlap` bytes: (address of chunk, bytes).
fn each_chunk(overlap: usize, mut f: impl FnMut(usize, &[u8])) {
    let mut buf = vec![0u8; CHUNK + overlap];
    for (base, size) in regions() {
        let mut off = 0;
        while off < size {
            let n = (size - off).min(CHUNK + overlap);
            if read(base + off, &mut buf[..n]) { f(base + off, &buf[..n]); }
            off += CHUNK;
        }
    }
}

fn find_bytes(needles: &[Vec<u8>]) -> Vec<Vec<usize>> {
    let mut hits = vec![Vec::new(); needles.len()];
    let longest = needles.iter().map(Vec::len).max().unwrap_or(1);
    let mut first = [false; 256];
    for n in needles { if let Some(&c) = n.first() { first[c as usize] = true; } }
    each_chunk(longest, |at, b| {
        let end = b.len().min(CHUNK);
        for s in 0..end {
            if !first[b[s] as usize] { continue; }
            for (k, n) in needles.iter().enumerate() {
                if n[0] == b[s] && hits[k].len() < MOST_HITS && s + n.len() <= b.len() && &b[s..s + n.len()] == n.as_slice() {
                    hits[k].push(at + s);
                }
            }
        }
    });
    hits
}

/// 8-aligned qwords equal to any of `values`: value -> where.
fn find_qwords(values: &HashSet<u64>) -> HashMap<u64, Vec<usize>> {
    let mut out: HashMap<u64, Vec<usize>> = HashMap::new();
    if values.is_empty() { return out; }
    let (lo, hi) = (*values.iter().min().unwrap(), *values.iter().max().unwrap());
    each_chunk(0, |at, b| {
        for (i, q) in b.chunks_exact(8).enumerate() {
            let v = u64::from_le_bytes(q.try_into().unwrap());
            if v >= lo && v <= hi && values.contains(&v) {
                let e = out.entry(v).or_default();
                if e.len() < MOST_HITS { e.push(at + 8 * i); }
            }
        }
    });
    out
}

/// 4-aligned u32s equal to any of `keys`: key -> where.
fn find_u32s(keys: &HashSet<u32>) -> HashMap<u32, Vec<usize>> {
    let mut out: HashMap<u32, Vec<usize>> = HashMap::new();
    if keys.is_empty() { return out; }
    each_chunk(0, |at, b| {
        for (i, q) in b.chunks_exact(4).enumerate() {
            let v = u32::from_le_bytes(q.try_into().unwrap());
            if keys.contains(&v) {
                let e = out.entry(v).or_default();
                if e.len() < 40 { e.push(at + 4 * i); }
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

pub fn run() {
    let t0 = std::time::Instant::now();
    log("odnames: looking for the shows' and episodes' names, their text keys and where the keys are kept (takes a while)");
    let mut needles: Vec<Vec<u8>> = NAMES.iter().map(|n| n.as_bytes().to_vec()).collect();
    needles.extend(NAMES.iter().map(|n| n.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>()));
    let hits = find_bytes(&needles);
    let mut strings: HashMap<u64, String> = HashMap::new();
    for (k, h) in hits.iter().enumerate() {
        let name = format!("{}{}", NAMES[k % NAMES.len()], if k >= NAMES.len() { " (UTF-16)" } else { "" });
        log(&format!("odnames: \"{name}\": {} found at {:x?}", h.len(), h));
        for &a in h {
            // the string's start: back up over printable text (an episode's "Episode #047 - " prefix)
            let mut start = a;
            let mut b = [0u8; 1];
            if k < NAMES.len() {
                while start > a.saturating_sub(64) && read(start - 1, &mut b) && b[0] >= 0x20 && b[0] < 0x7f { start -= 1; }
            }
            strings.insert(start as u64, name.clone());
            if start != a { strings.insert(a as u64, name.clone()); }
        }
    }
    log(&format!("odnames: names searched in {:.0} s; the bytes around each:", t0.elapsed().as_secs_f32()));
    let mut shown = HashSet::new();
    for (k, h) in hits.iter().enumerate().take(NAMES.len()) {
        for &a in h {
            if !shown.insert(a & !0xff) { continue; }
            log(&format!("  around \"{}\" at {a:#x}:{}", NAMES[k], hex_around(a, 0x80, 0x180)));
        }
    }
    let objects = find_qwords(&strings.keys().copied().collect());
    let mut objs: HashMap<u64, String> = HashMap::new();
    for (s, at) in &objects {
        log(&format!("odnames: {:#x} (\"{}\") is pointed at from {:x?}", s, strings[s], at));
        for &p in at { objs.insert((p - 8) as u64, strings[s].clone()); }
    }
    log(&format!("odnames: pointers to the names searched by {:.0} s", t0.elapsed().as_secs_f32()));
    for (o, n) in &objs { log(&format!("  object {o:#x} (\"{n}\"):{}", hex_around(*o as usize, 0x40, 0xc0))); }
    let entries = find_qwords(&objs.keys().copied().collect());
    let mut keys: HashMap<u32, String> = HashMap::new();
    for (o, at) in &entries {
        for &e in at {
            let mut kb = [0u8; 8];
            if !read(e - 8, &mut kb) { continue; }
            let key = u32::from_le_bytes(kb[..4].try_into().unwrap());
            let zero = u32::from_le_bytes(kb[4..].try_into().unwrap());
            log(&format!("odnames: text object {o:#x} (\"{}\") held at {e:#x}: before it {key:#010x} {zero:#x}{}", objs[o],
                         if zero == 0 { " <- a text key" } else { "" }));
            if zero == 0 && key != 0 { keys.insert(key, objs[o].clone()); }
        }
    }
    let found = find_u32s(&keys.keys().copied().collect());
    for (key, at) in &found {
        log(&format!("odnames: key {key:#010x} (\"{}\") stored at {} places:", keys[key], at.len()));
        for &a in at { log(&format!("    {a:#x}:{}", hex_around(a, 0x30, 0x70))); }
    }
    log(&format!("odnames: done in {:.0} s", t0.elapsed().as_secs_f32()));
}
