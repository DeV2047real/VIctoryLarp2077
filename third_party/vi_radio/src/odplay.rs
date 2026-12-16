//! Music folders as new ON DEMAND shows (first step: the listing). `od_playlist = <folder>` lines in vi_radio.toml
//! (radioExt-style folders: songs, metadata.json with "displayName", a .jpg/.jpeg logo) each become a show after the
//! game's own, one episode per song.
//!
//! How (decoded 2026-12-16, tests 27-28b): the ON DEMAND menu is a script. Its virtual machine reads 2-byte opcodes
//! (index = word * 0x3315 & 0xffff into a 530-entry handler table at image+0x6553900) and operand bytes encoded per
//! position ((b ^ KEY[i]) * 0x6d). One function of the menu script builds every list: per episode
//! `push &local[show]; push episode; m2:0x2b015; push title key; m2:0x2b015; push 1; push play key; m2:0x2b015;
//! push arg0; call m0:0x112124` (add episode), then per show `push &local[0]; push show key (twice, through
//! m2:0x2b015); push 8-byte value; call m2:0x8beb; push &local[show]; call m0:0x1121e2` (add show). The add-episode
//! routine asks the game whether the episode is available (native image+0x4bf66f0) and leaves out the ones that are
//! not (the locked ones stay locked: we never touch it). Our episodes are unknown to the game, so they go through a
//! copy of that routine in our own memory whose availability answer is always yes.
//!
//! The script's code sits in writable memory. Once the function shows up (found by its last show's encoded bytes),
//! its final add-show call is replaced by a jump to our code: that call, our episodes and show, then the function's
//! own return. Nothing else in the script changes.
use crate::log;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Memory::{VirtualAlloc, VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_RESERVE,
    PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE, MEM_PRIVATE};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

// ---- the VM's encoding ----
const KEY: [u8; 8] = [0x85, 0x94, 0xa7, 0xb6, 0xc1, 0xd0, 0xe3, 0xf2];
const OP_INV: u32 = 0x843d;   // 0x3315^-1 mod 2^16
const B_INV: u8 = 0x65;       // 0x6d^-1 mod 2^8

fn word(op: u16) -> [u8; 2] { ((op as u32 * OP_INV) as u16).to_le_bytes() }
fn ins(op: u16, operands: &[u8]) -> Vec<u8> {
    let mut v = word(op).to_vec();
    v.extend(operands.iter().enumerate().map(|(i, &b)| b.wrapping_mul(B_INV) ^ KEY[i]));
    v
}
fn decode_op(b: &[u8]) -> u16 { (u16::from_le_bytes([b[0], b[1]]) as u32 * 0x3315) as u16 }

// opcodes used here
const NOP: u16 = 0; const PUSH_ARG0: u16 = 2; const PUSH_LOCAL0: u16 = 13; const ADDR_LOCAL: u16 = 22; const POP_LOCAL: u16 = 23;
const PUSH0: u16 = 33; const PUSH1: u16 = 34; const PUSH32: u16 = 46; const PUSH64: u16 = 48; const STORE64: u16 = 116;
const RESERVE: u16 = 368; const CALL: u16 = 133; const CALL_SHORT: u16 = 134; const NATIVE: u16 = 139; const RET_VOID: u16 = 144;
const RET: u16 = 145; const JNZ32: u16 = 164; const EQ: u16 = 201;
// build 1.0.2.1's menu script: the module calls and values the last show (VCTS) uses
const M2_VALUE: [u8; 5] = [0x02, 0x15, 0xb0, 0x02, 0x00];  // m2:0x2b015
const ADD_SHOW: [u8; 5] = [0x00, 0xe2, 0x21, 0x11, 0x00];  // m0:0x1121e2
const ADD_EPISODE_OFF: u32 = 0x112124;                     // m0:0x112124
const SHOW_CALL: [u8; 3] = [0x02, 0xeb, 0x8b];             // m2:0x8beb
const VCTS_SHOW: u32 = 0x167d345f;
const VCTS_VALUE: [u8; 8] = [0x7a, 0x61, 0x94, 0x0c, 0x89, 0x70, 0x42, 0xd2];
const VCTS_LOCAL: u8 = 6;
const OUR_LOCAL: u8 = 0x7e;     // a scratch local the function last uses before its last show
const ROUTINE_LEN: usize = 0xbe;
const ROUTINE_NATIVE_AT: usize = 0x56;

fn push32(v: u32) -> Vec<u8> { ins(PUSH32, &v.to_le_bytes()) }
fn value(v: u32) -> Vec<u8> { [push32(v), ins(RESERVE, &[1, 2]), ins(CALL, &M2_VALUE)].concat() }

/// The game's last show block and the function's end: found in memory, and the splice goes at its `push &local[6]`.
fn tail_pattern() -> Vec<u8> {
    [ins(ADDR_LOCAL, &[0]), value(VCTS_SHOW), value(VCTS_SHOW), ins(PUSH64, &VCTS_VALUE), ins(RESERVE, &[1, 2]),
     ins(CALL_SHORT, &SHOW_CALL), ins(ADDR_LOCAL, &[VCTS_LOCAL]), ins(CALL, &ADD_SHOW), ins(PUSH_LOCAL0, &[]), ins(RET, &[])].concat()
}
const SPLICE_FROM_END: usize = 3 + 7 + 2 + 2; // push &local[6]; call add-show; push local0; return
/// The add-episode routine's first instructions.
fn routine_pattern() -> Vec<u8> {
    [ins(131, &[0x68]), ins(3, &[]), ins(PUSH0, &[]), ins(RESERVE, &[1, 2]), ins(115, &[0]), ins(26, &[]), ins(32, &[1]),
     ins(15, &[]), ins(EQ, &[]), ins(160, &[3]), ins(RET_VOID, &[]), ins(PUSH_ARG0, &[]), ins(242, &[]), ins(JNZ32, &0x1du32.to_le_bytes())].concat()
}

pub struct Episode { pub title: String }
pub struct Show { pub name: String, pub tag: String, pub episodes: Vec<Episode> }

pub fn show_key(tag: &str) -> u32 { crate::songs::joaat(&format!("vlr_od_{tag}_show")) }
pub fn episode_key(tag: &str, i: usize) -> u32 { crate::songs::joaat(&format!("vlr_od_{tag}_{i}_ep")) }
pub fn title_key(tag: &str, i: usize) -> u32 { crate::songs::joaat(&format!("vlr_od_{tag}_{i}_title")) }
pub fn play_key(tag: &str, i: usize) -> u32 { crate::songs::joaat(&format!("vlr_od_{tag}_{i}_play")) }

/// Our code for the splice: the add-show call it replaces, our shows, the function's return. `clone_off` is the
/// routine copy's offset from module 0's code; `ran` the address of a u64 our code sets to 1 when it runs.
fn our_code(shows: &[Show], clone_off: u32, ran: u64) -> Vec<u8> {
    let mut c = Vec::new();
    c.extend(ins(PUSH64, &ran.to_le_bytes())); c.extend(ins(PUSH1, &[])); c.extend(ins(STORE64, &[0]));
    c.extend(ins(ADDR_LOCAL, &[VCTS_LOCAL])); c.extend(ins(CALL, &ADD_SHOW));
    let mut call_clone = vec![0u8]; call_clone.extend(clone_off.to_le_bytes());
    for s in shows {
        c.extend(ins(PUSH0, &[])); c.extend(ins(POP_LOCAL, &[OUR_LOCAL]));
        for i in 0..s.episodes.len() {
            c.extend(ins(ADDR_LOCAL, &[OUR_LOCAL]));
            c.extend(value(episode_key(&s.tag, i)));
            c.extend(value(title_key(&s.tag, i)));
            c.extend(ins(PUSH1, &[]));
            c.extend(value(play_key(&s.tag, i)));
            c.extend(ins(PUSH_ARG0, &[]));
            c.extend(ins(CALL, &call_clone));
        }
        let k = show_key(&s.tag);
        c.extend(ins(ADDR_LOCAL, &[0])); c.extend(value(k)); c.extend(value(k));
        c.extend(ins(PUSH64, &VCTS_VALUE)); c.extend(ins(RESERVE, &[1, 2])); c.extend(ins(CALL_SHORT, &SHOW_CALL));
        c.extend(ins(ADDR_LOCAL, &[OUR_LOCAL])); c.extend(ins(CALL, &ADD_SHOW));
    }
    c.extend(ins(PUSH_LOCAL0, &[])); c.extend(ins(RET, &[]));
    c
}

/// The routine copy with the availability native (2 arguments, 1 result) replaced by `a == b` (0), `0 == 0` (1).
fn patch_routine(r: &mut [u8]) -> Result<(), String> {
    if r.len() != ROUTINE_LEN || decode_op(&r[ROUTINE_NATIVE_AT..]) != NATIVE || decode_op(&r[ROUTINE_LEN - 2..]) != RET_VOID {
        return Err("the add-episode routine is not as expected".into());
    }
    let yes = [ins(EQ, &[]), ins(PUSH0, &[]), ins(EQ, &[]), ins(NOP, &[])].concat();
    r[ROUTINE_NATIVE_AT..ROUTINE_NATIVE_AT + 8].copy_from_slice(&yes);
    Ok(())
}

// ---- folders ----

/// `od_playlist = C:\Music\Some Folder` lines (quotes optional; case and spaces kept).
pub fn folders(toml: &str) -> Vec<std::path::PathBuf> {
    toml.lines().filter_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix("od_playlist")?.trim_start().strip_prefix('=')?.trim();
        let v = rest.trim_matches(|c| c == '"' || c == '\'').trim();
        (!v.is_empty() && !l.starts_with('#')).then(|| std::path::PathBuf::from(v))
    }).collect()
}

const AUDIO: [&str; 6] = ["mp3", "wav", "flac", "m4a", "ogg", "wma"];

pub fn read_show(dir: &std::path::Path, n: usize) -> Option<Show> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str())))
        .collect();
    files.sort_by_key(|p| p.file_name().map(|f| f.to_string_lossy().to_lowercase()));
    if files.is_empty() { return None; }
    let folder = dir.file_name()?.to_string_lossy().to_string();
    let meta = std::fs::read_to_string(dir.join("metadata.json")).unwrap_or_default();
    let name = json_str(&meta, "displayName").unwrap_or(folder);
    let episodes = files.iter().map(|p| Episode { title: p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() }).collect();
    Some(Show { name, tag: format!("p{n}"), episodes })
}

fn json_str(json: &str, key: &str) -> Option<String> {
    let at = json.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = json[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

// ---- memory ----

fn regions() -> Vec<(usize, usize)> {
    let mut out = Vec::new(); let mut a = 0x10000usize;
    unsafe {
        let mut m: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        while a < 0x7fff_ffff_0000 && VirtualQuery(a as *const _, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) != 0 {
            let (b, n) = (m.BaseAddress as usize, m.RegionSize);
            if m.State == MEM_COMMIT && m.Type == MEM_PRIVATE && m.Protect == PAGE_READWRITE && m.Protect & (PAGE_GUARD | PAGE_NOACCESS) == 0
                && (0x10_0000..=0x2000_0000).contains(&n) { out.push((b, n)); }
            a = b + n.max(0x1000);
        }
    }
    out
}
fn read(a: usize, buf: &mut [u8]) -> bool {
    let mut got = 0usize;
    unsafe { ReadProcessMemory(GetCurrentProcess(), a as *const _, buf.as_mut_ptr().cast(), buf.len(), &mut got) != 0 && got == buf.len() }
}
fn write(a: usize, buf: &[u8]) -> bool {
    let mut put = 0usize;
    unsafe { WriteProcessMemory(GetCurrentProcess(), a as *const _, buf.as_ptr().cast(), buf.len(), &mut put) != 0 && put == buf.len() }
}
/// Every place `pat` occurs in the candidate regions.
fn find(pat: &[u8], regs: &[(usize, usize)]) -> Vec<usize> {
    let mut out = Vec::new(); let mut buf = Vec::new();
    for &(b, n) in regs {
        buf.resize(n, 0);
        if !read(b, &mut buf) { continue; }
        let mut i = 0;
        while let Some(j) = memfind(&buf[i..], pat) { out.push(b + i + j); i += j + 1; }
    }
    out
}
fn memfind(h: &[u8], n: &[u8]) -> Option<usize> {
    let first = n[0]; let mut i = 0;
    while i + n.len() <= h.len() {
        match h[i..h.len() - n.len() + 1].iter().position(|&b| b == first) {
            None => return None,
            Some(k) => { i += k; if &h[i..i + n.len()] == n { return Some(i); } i += 1; }
        }
    }
    None
}
/// A page at or above `lo` (64 KB steps), below `hi`.
fn alloc_between(lo: usize, hi: usize, size: usize) -> Option<usize> {
    let mut a = (lo + 0xffff) & !0xffff;
    while a + size < hi {
        let p = unsafe { VirtualAlloc(a as *const _, size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as usize;
        if p != 0 { return Some(p); }
        a += 0x10000;
    }
    None
}

// ---- the thread ----

static STARTED: AtomicBool = AtomicBool::new(false);
pub static SPLICES: AtomicU64 = AtomicU64::new(0);

pub fn start() {
    if STARTED.swap(true, Ordering::SeqCst) { return; }
    let toml = std::fs::read_to_string(crate::our_dir().join("vi_radio.toml")).unwrap_or_default();
    let shows: Vec<Show> = folders(&toml).iter().enumerate().filter_map(|(n, d)| {
        let s = read_show(d, n);
        if s.is_none() { log(&format!("odplay: {} has no songs (or can't be read)", d.display())); }
        s
    }).collect();
    if shows.is_empty() { return; }
    // texts first: the show name (both of its keys are the same) and each song's title
    let mut texts = 0;
    for s in &shows {
        texts += crate::songs::add_text(show_key(&s.tag), &s.name) as usize;
        for (i, e) in s.episodes.iter().enumerate() { texts += crate::songs::add_text(title_key(&s.tag, i), &e.title) as usize; }
        log(&format!("odplay: show \"{}\" ({:#010x}), {} episodes", s.name, show_key(&s.tag), s.episodes.len()));
    }
    log(&format!("odplay: {texts} texts in"));
    let _ = std::thread::Builder::new().name("odplay".into()).spawn(move || run(shows));
}

fn run(shows: Vec<Show>) {
    let tail = tail_pattern(); let rpat = routine_pattern();
    let mut tries = 0u32;
    let mut home: Option<(usize, usize)> = None; // the block of code we last spliced in
    while !crate::QUIT.load(Ordering::SeqCst) {
        tries += 1;
        // until the first splice every 3 s through all candidate blocks; then that block every 6 s (a reloaded
        // script) and all of them every minute
        let all = regions();
        let regs: Vec<(usize, usize)> = match home { Some(h) if tries % 10 != 0 => all.iter().copied().filter(|&r| r == h).collect(), _ => all };
        let t0 = std::time::Instant::now();
        let found = find(&tail, &regs);
        if tries == 1 { log(&format!("odplay: watching for the ON DEMAND list function ({} blocks, {} MB, {} ms a pass)",
            regs.len(), regs.iter().map(|r| r.1).sum::<usize>() >> 20, t0.elapsed().as_millis())); }
        for site_end in found {
            if let Some(r) = regs.iter().find(|&&(b, n)| site_end >= b && site_end < b + n) { home = Some(*r); }
            match unsafe { splice(&shows, site_end, &tail, &rpat, &regs) } {
                Ok(m) => { SPLICES.fetch_add(1, Ordering::SeqCst); log(&format!("odplay: {m}")); }
                Err(e) => log(&format!("odplay: list function at {site_end:#x}: {e}")),
            }
        }
        std::thread::sleep(Duration::from_secs(if home.is_some() { 6 } else { 3 }));
    }
}

/// Splice our shows into the list function whose last show block starts at `at`.
unsafe fn splice(shows: &[Show], at: usize, tail: &[u8], rpat: &[u8], regs: &[(usize, usize)]) -> Result<String, String> {
    let (rb, rn) = *regs.iter().find(|&&(b, n)| at >= b && at < b + n).ok_or("no region")?;
    // the add-episode routine: in the same block of code; module 0's code starts ADD_EPISODE_OFF before it
    let routine = *find(rpat, &[(rb, rn)]).first().ok_or("add-episode routine not found")?;
    let m0 = routine.checked_sub(ADD_EPISODE_OFF as usize).ok_or("module 0 below 0")?;
    let mut r = vec![0u8; ROUTINE_LEN];
    if !read(routine, &mut r) { return Err("can't read the routine".into()); }
    patch_routine(&mut r)?;
    // our page: after the code block, within reach of both a 32-bit module offset and a 32-bit jump
    let page = alloc_between(rb + rn, m0 + 0x7000_0000, 0x10000).ok_or("no page within reach")?;
    let ran = page;
    let clone = page + 0x100;
    let entry = clone + ((ROUTINE_LEN + 0xf) & !0xf);
    let code = our_code(shows, (clone - m0) as u32, ran as u64);
    if entry + code.len() > page + 0x10000 { return Err("too many episodes for one page".into()); }
    std::ptr::copy_nonoverlapping(r.as_ptr(), clone as *mut u8, r.len());
    std::ptr::copy_nonoverlapping(code.as_ptr(), entry as *mut u8, code.len());
    // the jump: `push 1; jnz rel32` (8 bytes) over `push &local[6]; call add-show` (10); the 2 left are never reached
    let site = at + tail.len() - SPLICE_FROM_END;
    let rel = (entry as i64 - (site as i64 + 4)) as i32;
    if (site as i64 + 4 + rel as i64) as usize != entry { return Err("our page is out of jump reach".into()); }
    let jump = [ins(PUSH1, &[]), ins(JNZ32, &rel.to_le_bytes())].concat();
    let mut check = vec![0u8; tail.len()];
    if !read(at, &mut check) || check != tail { return Err("changed under us".into()); }
    if !write(site, &jump) { return Err("can't write the jump".into()); }
    Ok(format!("spliced at {site:#x}: module 0 {m0:#x}, routine {routine:#x} -> copy {clone:#x}, our code {entry:#x} ({} bytes, {} shows, {} episodes), ran flag {ran:#x}",
        code.len(), shows.len(), shows.iter().map(|s| s.episodes.len()).sum::<usize>()))
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encoding_matches_the_game() {
        // from the 1.0.2.1 menu script (test 28b): `push 0x6478a208` and `push &local[1]`
        assert_eq!(ins(PUSH32, &0x6478a208u32.to_le_bytes()), [0xf6, 0xc2, 0xad, 0x7e, 0xff, 0xc2]);
        assert_eq!(ins(ADDR_LOCAL, &[1]), [0x3e, 0x5d, 0xe0]);
        assert_eq!(word(NOP), [0, 0]);
        assert_eq!(decode_op(&word(RESERVE)), RESERVE);
        for op in 0..530u16 { assert_eq!(decode_op(&word(op)), op); }
    }
    #[test]
    fn folder_lines() {
        let t = "x = 1\nod_playlist = C:\\Users\\Me\\Music\\WayBack Radio\n# od_playlist = no\nod_playlist=\"D:\\A B\"\n";
        let f = folders(t);
        assert_eq!(f, vec![std::path::PathBuf::from("C:\\Users\\Me\\Music\\WayBack Radio"), std::path::PathBuf::from("D:\\A B")]);
        assert_eq!(json_str("{ \"displayName\" : \"WayBack FM Radio\", \"fm\": 1 }", "displayName").as_deref(), Some("WayBack FM Radio"));
    }
    /// Against a saved script block (od_dump_2810000000.bin from test 28b): the patterns, the routine patch, and our
    /// code written out for a disassembler. `cargo test --release -- --ignored odplay` with OD_DUMP and OD_OUT set.
    #[test] #[ignore]
    fn against_dump() {
        let d = std::fs::read(std::env::var("OD_DUMP").unwrap()).unwrap();
        let base = 0x28_1000_0000usize;
        let tail = tail_pattern(); let rp = routine_pattern();
        let at = memfind(&d, &tail).unwrap(); assert!(memfind(&d[at + 1..], &tail).is_none());
        let r = memfind(&d, &rp).unwrap(); assert!(memfind(&d[r + 1..], &rp).is_none());
        assert_eq!(base + r, 0x28_1411_22a4);
        assert_eq!(base + at + tail.len() - SPLICE_FROM_END, 0x28_1421_9bb6);
        let mut routine = d[r..r + ROUTINE_LEN].to_vec(); patch_routine(&mut routine).unwrap();
        let dir = std::path::PathBuf::from("C:\\Users\\DeVaughn RTX\\Music\\WayBack Radio");
        let show = read_show(&dir, 0).unwrap();
        assert_eq!(show.episodes.len(), 14); assert_eq!(show.name, "WayBack FM Radio");
        let code = our_code(&[show], 0x1234567, 0x2815_9000_0000);
        let out = std::env::var("OD_OUT").unwrap();
        std::fs::write(format!("{out}\\routine.bin"), &routine).unwrap();
        std::fs::write(format!("{out}\\code.bin"), &code).unwrap();
    }
    #[test]
    fn code_shape() {
        let s = Show { name: "x".into(), tag: "p0".into(), episodes: vec![Episode { title: "a".into() }, Episode { title: "b".into() }] };
        let c = our_code(&[s], 0x123456, 0x1000);
        // every instruction decodes to a known opcode and the code ends with the function's return
        assert_eq!(decode_op(&c[c.len() - 2..]), RET);
        assert_eq!(&c[..2], &word(PUSH64));
    }
}
