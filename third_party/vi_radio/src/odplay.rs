//! Music folders as new ON DEMAND shows (first step: the listing). `od_playlist = <folder>` lines in vi_radio.toml
//! (radioExt-style folders: songs and a .jpg/.jpeg logo) each become a show after the game's own, named after its
//! folder, one episode per song.
//!
//! How (decoded 2026-12-16, tests 27-28b): the ON DEMAND menu is a script. Its virtual machine reads 2-byte opcodes
//! (index = word * 0x3315 & 0xffff into a 530-entry handler table at image+0x6553900) and operand bytes encoded per
//! position ((b ^ KEY[i]) * 0x6d). One function of the menu script builds every list: per episode
//! `push &local[show]; push episode; m2:0x2b015; push title key; m2:0x2b015; push 1; push play key; m2:0x2b015;
//! push arg0; call m0:0x112124` (add episode), then per show `push &local[0]; push show key (twice, through
//! m2:0x2b015); push 8-byte value; call m2:0x8beb; push &local[show]; call m0:0x1121e2` (add show). The add-episode
//! routine asks the game whether the episode is locked (native image+0x4bf66f0) and leaves those out (the game's own
//! locked ones stay locked: we never touch it). Our episodes are unknown to the game, so they go through a copy of
//! that routine in our own memory whose answer is always "not locked". The add-show routine leaves out a show with
//! no episodes.
//!
//! The script's code sits in writable memory. Once the function shows up (found by its last show's encoded bytes), that
//! block is rewritten as `push &local[0]; push &local[6]; push arg0; call <marker>; push local[0]; return`. Script
//! calls are module-relative (32-bit offsets), and the runtime reserves the address space around the script's code, so
//! our code can't sit within their reach. Instead a hook on the VM's call setup (image+0x3de2390 `(thread, module,
//! offset)`, which stores the callee's start in the new frame) turns marker offsets 0xffffff00+n into our code's
//! address. Returns use the full 64-bit address the frame saved, so our code returns like any script function. Our
//! function (3 arguments) adds the game's last show (moved from the rewritten block), then ours.
use crate::log;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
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
const NOP: u16 = 0; const PUSH_ARG0: u16 = 2; const PUSH_ARG1: u16 = 3; const PUSH_ARG2: u16 = 4; const FRAME: u16 = 131; const PUSH_LOCAL0: u16 = 13; const ADDR_LOCAL: u16 = 22; const POP_LOCAL: u16 = 23;
const PUSH0: u16 = 33; const PUSH1: u16 = 34; const PUSH32: u16 = 46; const PUSH64: u16 = 48; const STORE64: u16 = 116;
const RESERVE: u16 = 368; const CALL: u16 = 133; const CALL_SHORT: u16 = 134; const NATIVE: u16 = 139; const RET_VOID: u16 = 144;
const RET: u16 = 145; const JNZ32: u16 = 164; const EQ: u16 = 201;
// build 1.0.2.1's menu script: the module calls and values the last show (VCTS) uses
const M2_VALUE: [u8; 5] = [0x02, 0x15, 0xb0, 0x02, 0x00];  // m2:0x2b015
const ADD_SHOW: [u8; 5] = [0x00, 0xe2, 0x21, 0x11, 0x00];  // m0:0x1121e2
const SHOW_CALL: [u8; 3] = [0x02, 0xeb, 0x8b];             // m2:0x8beb
const VCTS_SHOW: u32 = 0x167d345f;
const VCTS_VALUE: [u8; 8] = [0x7a, 0x61, 0x94, 0x0c, 0x89, 0x70, 0x42, 0xd2];
const VCTS_LOCAL: u8 = 6;
/// Marker call offsets: 0xffffff00 + index into TARGETS (0 = our function, 1 = the add-episode copy).
const MARKER: u32 = 0xffff_ff00;
static TARGETS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
fn marker(n: u32) -> Vec<u8> { let mut v = vec![0u8]; v.extend((MARKER | n).to_le_bytes()); v }
const ROUTINE_LEN: usize = 0xbe;
const ROUTINE_NATIVE_AT: usize = 0x56;

fn push32(v: u32) -> Vec<u8> { ins(PUSH32, &v.to_le_bytes()) }
fn value(v: u32) -> Vec<u8> { [push32(v), ins(RESERVE, &[1, 2]), ins(CALL, &M2_VALUE)].concat() }

/// The game's last show block and the function's end: found in memory, and the splice goes at its `push &local[6]`.
fn tail_pattern() -> Vec<u8> {
    [ins(ADDR_LOCAL, &[0]), value(VCTS_SHOW), value(VCTS_SHOW), ins(PUSH64, &VCTS_VALUE), ins(RESERVE, &[1, 2]),
     ins(CALL_SHORT, &SHOW_CALL), ins(ADDR_LOCAL, &[VCTS_LOCAL]), ins(CALL, &ADD_SHOW), ins(PUSH_LOCAL0, &[]), ins(RET, &[])].concat()
}
/// What the found block becomes (the rest of it is never reached).
fn splice_code() -> Vec<u8> {
    [ins(ADDR_LOCAL, &[0]), ins(ADDR_LOCAL, &[VCTS_LOCAL]), ins(PUSH_ARG0, &[]), ins(CALL, &marker(0)),
     ins(PUSH_LOCAL0, &[]), ins(RET, &[])].concat()
}
/// The add-episode routine's first instructions.
fn routine_pattern() -> Vec<u8> {
    [ins(131, &[0x68]), ins(3, &[]), ins(PUSH0, &[]), ins(RESERVE, &[1, 2]), ins(115, &[0]), ins(26, &[]), ins(32, &[1]),
     ins(15, &[]), ins(EQ, &[]), ins(160, &[3]), ins(RET_VOID, &[]), ins(PUSH_ARG0, &[]), ins(242, &[]), ins(JNZ32, &0x1du32.to_le_bytes())].concat()
}

pub struct Episode { pub title: String, pub path: std::path::PathBuf }
pub struct Show { pub name: String, pub tag: String, pub episodes: Vec<Episode>, pub logo: Option<std::path::PathBuf>, pub icon: u64 }

pub fn show_key(tag: &str) -> u32 { crate::songs::joaat(&format!("vlr_od_{tag}_show")) }
pub fn episode_key(tag: &str, i: usize) -> u32 { crate::songs::joaat(&format!("vlr_od_{tag}_{i}_ep")) }
pub fn title_key(tag: &str, i: usize) -> u32 { crate::songs::joaat(&format!("vlr_od_{tag}_{i}_title")) }
pub fn play_key(tag: &str, i: usize) -> u32 { crate::songs::joaat(&format!("vlr_od_{tag}_{i}_play")) }

/// Our function, called from the rewritten block with (&local[0] = the show list, &local[6] = the last show's episodes,
/// the list function's argument). `ran` is the address of a u64 it sets to 1.
fn our_code(shows: &[Show], ran: u64) -> Vec<u8> {
    let mut c = Vec::new();
    c.extend(ins(FRAME, &[0x31])); // 3 arguments, 1 local (our episode list)
    c.extend(ins(PUSH64, &ran.to_le_bytes())); c.extend(ins(PUSH1, &[])); c.extend(ins(STORE64, &[0]));
    // the game's last show, as the rewritten block had it
    c.extend(ins(PUSH_ARG0, &[])); c.extend(value(VCTS_SHOW)); c.extend(value(VCTS_SHOW));
    c.extend(ins(PUSH64, &VCTS_VALUE)); c.extend(ins(RESERVE, &[1, 2])); c.extend(ins(CALL_SHORT, &SHOW_CALL));
    c.extend(ins(PUSH_ARG1, &[])); c.extend(ins(CALL, &ADD_SHOW));
    for s in shows {
        c.extend(ins(PUSH0, &[])); c.extend(ins(POP_LOCAL, &[0]));
        for i in 0..s.episodes.len() {
            c.extend(ins(ADDR_LOCAL, &[0]));
            c.extend(value(episode_key(&s.tag, i)));
            c.extend(value(title_key(&s.tag, i)));
            c.extend(ins(PUSH1, &[]));
            c.extend(value(play_key(&s.tag, i)));
            c.extend(ins(PUSH_ARG2, &[]));
            c.extend(ins(CALL, &marker(1)));
        }
        // for the log: the episode list's handle (ran + 8, first show only; add-show wants a count at handle+0x10)
        if std::ptr::eq(s, &shows[0]) { c.extend(ins(PUSH64, &(ran + 8).to_le_bytes())); c.extend(ins(PUSH_LOCAL0, &[])); c.extend(ins(STORE64, &[0])); }
        let k = show_key(&s.tag);
        c.extend(ins(PUSH_ARG0, &[])); c.extend(value(k)); c.extend(value(k));
        // its logo: a donor icon key (see `donors`), else Vice City True Stories' art
        let icon = if s.icon != 0 { s.icon.to_le_bytes() } else { VCTS_VALUE };
        c.extend(ins(PUSH64, &icon)); c.extend(ins(RESERVE, &[1, 2])); c.extend(ins(CALL_SHORT, &SHOW_CALL));
        c.extend(ins(ADDR_LOCAL, &[0])); c.extend(ins(CALL, &ADD_SHOW));
    }
    c.extend(ins(RET_VOID, &[]));
    c
}

/// The routine copy with the locked-episode native (2 arguments, 1 result) replaced by `a == b` (0: not locked).
fn patch_routine(r: &mut [u8]) -> Result<(), String> {
    if r.len() != ROUTINE_LEN || decode_op(&r[ROUTINE_NATIVE_AT..]) != NATIVE || decode_op(&r[ROUTINE_LEN - 2..]) != RET_VOID {
        return Err("the add-episode routine is not as expected".into());
    }
    // the routine leaves an episode out when the native says 1 and its last argument is 0 (test 30: our "1" left every
    // one of ours out), so the native answers "locked": ours never are
    let unlocked = [ins(EQ, &[]), ins(NOP, &[]), ins(NOP, &[]), ins(NOP, &[])].concat();
    r[ROUTINE_NATIVE_AT..ROUTINE_NATIVE_AT + 8].copy_from_slice(&unlocked);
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
    let name = folder; // the show is named after its folder
    // its logo: the folder's first picture (radioExt folders have one .jpg/.jpeg)
    let mut pics: Vec<std::path::PathBuf> = std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["jpg", "jpeg", "png"].contains(&e.to_ascii_lowercase().as_str())))
        .collect();
    pics.sort();
    let logo = pics.into_iter().next();
    let episodes = files.iter().map(|p| Episode { title: p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), path: p.clone() }).collect();
    Some(Show { name, tag: format!("p{n}"), episodes, logo, icon: 0 })
}

// ---- logos ----

/// Art values the game's scripts give to things (test 44's scan of the show-list script and others): never borrowed,
/// loaded or not.
const GAME_ART: [u64; 23] = [0x21fd665a20b574de, 0xa39dfd584840876e, 0x2381b30237aeb399, 0x42f49cf5ecb2d171, 0x9356b9f36943ed24,
    0xd24270890c94617a, 0xc6533a830e01c505, 0xd24cfd9b36727c10, 0xc50ee19a0facaae1, 0xee4a2ee8892072a1, 0x7f9e22b7be73e536,
    0xd8d82c294c96e7e8, 0x87bbb694783b651c, 0xd3f2915d7c915ab6, 0x74a89eacbf14ef7a, 0xe68877380d74c6a6, 0x7f9823c73700f193,
    0x156f0d13148b5b28, 0xd569e67c3f0a4929, 0xc84816f912eedcb5, 0x54f34928580282d4, 0x2653ea1b8ec17e33, crate::icon::VAULT_ICON_KEY];

/// Logo keys: pictures of the show pictures' type (Vice City True Stories' value's low 12 bits; test 46: a picture of
/// another type kept its own shape), not loaded (nothing shows them now), not given to anything by the scripts we know
/// and not a wheel station's icon. Test 48: an art ID of our own crashes On Demand (the game finds a picture's details
/// by where its value sits in the registry's tables), so a logo borrows one of these.
unsafe fn donors() -> Vec<u64> {
    use crate::game::*;
    let image = crate::image_base();
    // the type of Vice City True Stories' picture: its registry value's low 12 bits (test 49 took the key's by mistake)
    let v = crate::icon::art_value(image, u64::from_le_bytes(VCTS_VALUE));
    if v == 0 { log("odplay: Vice City True Stories' picture unknown to the registry"); return vec![]; }
    let ty = v & 0xfff;
    let all = crate::icon::art_keys_of_type(image, ty);
    let mut wheel_icons: Vec<u64> = Vec::new();
    let r = radio_object(image);
    if r != 0 {
        let tab = rq(r + crate::setup::O_TAB); let n = (rd(r + crate::setup::O_TAB_CNT) & 0xffff) as usize;
        if tab != 0 { for i in 0..n.min(512) { wheel_icons.push(rq(tab + i * 0x18 + 8) as u64); } }
    }
    let loaded = all.iter().filter(|a| a.1 != 0).count();
    let free: Vec<u64> = all.iter().filter(|&&(k, s)| s == 0 && !GAME_ART.contains(&k) && !wheel_icons.contains(&k)).map(|a| a.0).collect();
    log(&format!("odplay: pictures of type {ty:#x}: {} ({loaded} loaded), {} free to borrow", all.len(), free.len()));
    for c in all.chunks(8).take(12) { log(&format!("odplay:   {}", c.iter().map(|(k, s)| format!("{k:#018x}{}", if *s != 0 { "*" } else { "" })).collect::<Vec<_>>().join(" "))); }
    free
}

/// Each show with a picture borrows a free picture key of the show type and gets its picture in that key's slot.
fn logos(shows: &mut [Show]) {
    let mut keys = unsafe { donors() }.into_iter();
    for s in shows.iter_mut() {
        let Some(p) = s.logo.clone() else { log(&format!("odplay: \"{}\" has no picture: Vice City True Stories' art", s.name)); continue };
        let px = match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| crate::art::decode_icon(&b).map_err(|e| e.to_string())) {
            Ok(Some(px)) => px,
            Ok(None) => { log(&format!("odplay: {} is no usable picture", p.display())); continue; }
            Err(e) => { log(&format!("odplay: {}: {e}", p.display())); continue; }
        };
        let Some(key) = keys.next() else { log("odplay: no free picture key left for a logo"); break };
        if crate::icon::add_logo(key, &px) {
            s.icon = key;
            log(&format!("odplay: \"{}\" logo {} -> picture key {key:#x}", s.name, p.display()));
        }
    }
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
// ---- the call hook ----

const FN_CALL_SETUP: usize = 0x3de2390;
const PRO_CALL_SETUP: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20]; // push rsi; push rdi; push rbx; sub rsp, 0x20
static ORIG_CALL: AtomicUsize = AtomicUsize::new(0);
static PATCHES: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());
pub static MARKER_CALLS: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn call_hook(thread: usize, module: usize, off: u32) {
    let f: unsafe extern "system" fn(usize, usize, u32) = std::mem::transmute(ORIG_CALL.load(Ordering::Relaxed));
    f(thread, module, off);
    if off & 0xffff_ff00 == MARKER {
        let t = TARGETS.get((off & 0xff) as usize).map_or(0, |t| t.load(Ordering::Acquire));
        // the new frame (thread+0x48) starts with the pc the call setup just stored: ours instead
        if t != 0 { std::ptr::write_unaligned(crate::game::rq(thread + 0x48) as *mut usize, t); MARKER_CALLS.fetch_add(1, Ordering::Relaxed); }
        if off & 0xff == 0 {
            MENU_THREAD.store(thread, Ordering::Relaxed);
            // once: our function's arguments as the frame has them (expect two script stack addresses and 0/1)
            static SAID: AtomicBool = AtomicBool::new(false);
            let state = crate::game::rq(thread + 0x48);
            let args = if state != 0 { crate::game::rq(state + 0x10) } else { 0 };
            if args != 0 && !SAID.swap(true, Ordering::Relaxed) {
                if let Ok(mut a) = ARG_NOTE.try_lock() { *a = format!("our fn frame {state:#x} args at {args:#x}: {:#x} {:#x} {:#x}",
                    crate::game::rq(args), crate::game::rq(args + 8), crate::game::rq(args + 16)); }
            }
        }
    }
    // test 65: the menu's object: script functions of the menu thread get it as argument 0 (VM op 87 reads its fields).
    // Count the heap pointers its calls get as argument 0; the watcher takes the most common.
    if thread == MENU_THREAD.load(Ordering::Relaxed) && off & 0xffff_ff00 != MARKER {
        let state = crate::game::rq(thread + 0x48);
        let args = if state != 0 { crate::game::rq(state + 0x10) } else { 0 };
        if args > 0x10000 {
            let a0 = crate::game::rq(args);
            if (0x1_0000_0000..0x7fff_0000_0000).contains(&a0) && a0 & 7 == 0 {
                if let Ok(mut c) = ARG0S.try_lock() {
                    if let Some(e) = c.iter_mut().find(|e| e.0 == a0) { e.1 += 1; } else if c.len() < 64 { c.push((a0, 1)); }
                }
            }
        }
    }
}

unsafe fn install_hook(image: usize) -> Result<(), String> {
    if ORIG_CALL.load(Ordering::SeqCst) != 0 { return Ok(()); }
    let page = crate::hook::near_page(image).ok_or("no free page near the image")?;
    let mut at = page;
    crate::hook::detour(&mut at, image + FN_CALL_SETUP, &PRO_CALL_SETUP, call_hook as *const () as usize, false, &ORIG_CALL, &PATCHES)?;
    Ok(())
}

/// Spliced blocks and their bytes before, put back on unload (the marker calls need the hook).
static SPLICED: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());

pub unsafe fn teardown() {
    for (at, old) in SPLICED.lock().unwrap().drain(..) { let _ = write(at, &old); }
    if !PATCHES.lock().unwrap().is_empty() { crate::hook::undo_detours(&PATCHES); log("odplay: blocks restored, call hook removed"); }
}

// ---- the thread ----

static STARTED: AtomicBool = AtomicBool::new(false);
pub static SPLICES: AtomicU64 = AtomicU64::new(0);

pub fn start() {
    if STARTED.swap(true, Ordering::SeqCst) { return; }
    let toml = std::fs::read_to_string(crate::our_dir().join("vi_radio.toml")).unwrap_or_default();
    let mut shows: Vec<Show> = folders(&toml).iter().enumerate().filter_map(|(n, d)| {
        let s = read_show(d, n);
        if s.is_none() { log(&format!("odplay: {} has no songs (or can't be read)", d.display())); }
        s
    }).collect();
    if shows.is_empty() { return; }
    logos(&mut shows);
    // texts first: the show name (both of its keys are the same) and each song's title
    let mut texts = 0;
    for s in &shows {
        texts += crate::songs::add_text(show_key(&s.tag), &s.name) as usize;
        for (i, e) in s.episodes.iter().enumerate() { texts += crate::songs::add_text(title_key(&s.tag, i), &e.title) as usize; }
        log(&format!("odplay: show \"{}\" ({:#010x}), {} episodes", s.name, show_key(&s.tag), s.episodes.len()));
    }
    log(&format!("odplay: {texts} texts in"));
    crate::songs::label_keys(&shows.iter().map(|s| show_key(&s.tag)).collect::<Vec<_>>());
    crate::odaudio::start(shows.iter().enumerate().flat_map(|(n, s)| s.episodes.iter().enumerate()
        .map(move |(i, e)| (episode_key(&s.tag, i), play_key(&s.tag, i), e.path.clone(), n, i))).collect());
    let _ = std::thread::Builder::new().name("odplay".into()).spawn(move || run(shows));
}

fn run(shows: Vec<Show>) {
    let tail = tail_pattern(); let rpat = routine_pattern();
    let mut tries = 0u32;
    let mut home: Option<(usize, usize)> = None; // the block of code we last spliced in
    let mut skipped: Vec<usize> = Vec::new();
    let mut last = (false, 0u64, 0u32); let mut said = 0u32; let mut miss_seen = 0usize; let mut bank_said = false;
    while !crate::QUIT.load(Ordering::SeqCst) {
        tries += 1;
        // our own heap holds these patterns (and copies of what we read): never searched
        let ours = [tail.as_ptr() as usize, rpat.as_ptr() as usize, skipped.as_ptr() as usize];
        let all: Vec<(usize, usize)> = regions().into_iter().filter(|&(b, n)| !ours.iter().any(|&p| p >= b && p < b + n)).collect();
        // the script's code was in the title's memory at 0x28_1000_0000 / 0x29_1000_0000: that range every few
        // seconds (the first pass too: test 35 spent 7.5 s on a first pass over everything), everything every 10th pass; once spliced, that block (a reloaded script) and everything rarely
        let regs: Vec<(usize, usize)> = match home {
            Some(h) if tries % 10 != 0 => all.iter().copied().filter(|&r| r == h).collect(),
            None if tries % 10 != 0 => all.iter().copied().filter(|&(b, _)| (0x10_0000_0000..0x80_0000_0000).contains(&b)).collect(),
            _ => all,
        };
        let t0 = std::time::Instant::now();
        let found = find(&tail, &regs);
        if tries <= 2 { log(&format!("odplay: looking for the ON DEMAND list function ({} blocks, {} MB, {} ms)",
            regs.len(), regs.iter().map(|r| r.1).sum::<usize>() >> 20, t0.elapsed().as_millis())); }
        for at in found {
            if skipped.contains(&at) { continue; }
            match unsafe { splice(&shows, at, &tail, &rpat, &regs) } {
                Ok(m) => {
                    if let Some(r) = regs.iter().find(|&&(b, n)| at >= b && at < b + n) { home = Some(*r); }
                    SPLICES.fetch_add(1, Ordering::SeqCst); log(&format!("odplay: {m}"));
                }
                Err(e) => { log(&format!("odplay: pattern at {at:#x} left alone: {e}")); skipped.push(at); }
            }
        }
        // texts the menu can't find (our show's name label asks for one of them)
        if status().0 {
            crate::songs::MISS_ON.store(true, Ordering::Relaxed);
            crate::odaudio::SPY_ON.store(true, Ordering::Relaxed);
            let (m, n) = crate::songs::misses(miss_seen); miss_seen = n;
            for l in std::mem::take(&mut *crate::songs::FOUND_LOG.lock().unwrap()) { log(&format!("odplay: text {l}")); }
            let b = crate::songs::SHOW_BANK.load(Ordering::Relaxed);
            if b != 0 && !bank_said { bank_said = true; log(&format!("odplay: text bank of the game's show names {b:#x}")); }
            if !m.is_empty() { log(&format!("odplay: texts not found: {}", m.iter().map(|k| format!("{k:#010x}")).collect::<Vec<_>>().join(" "))); }
        }
        let st = status();
        // when it first runs, and once a minute after
        if (st.0 && !last.0) || (st.0 && tries % 20 == 0 && said < 30) { last = st; said += 1;
            log(&format!("odplay: our function has run: {}, marker calls {}; {}; show names banked {}", st.0, st.1, crate::odaudio::stats(),
                crate::songs::BANKED.load(Ordering::Relaxed))); }
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// Splice our shows into the list function whose last show block starts at `at`.
unsafe fn splice(shows: &[Show], at: usize, tail: &[u8], rpat: &[u8], regs: &[(usize, usize)]) -> Result<String, String> {
    let (rb, rn) = *regs.iter().find(|&&(b, n)| at >= b && at < b + n).ok_or("no region")?;
    // our code, once: the add-episode routine (same block of code), copied with the availability answer patched
    if TARGETS[0].load(Ordering::SeqCst) == 0 {
        let routine = *find(rpat, &[(rb, rn)]).first().ok_or("no add-episode routine in its block (not the script)")?;
        let mut r = vec![0u8; ROUTINE_LEN];
        if !read(routine, &mut r) { return Err("can't read the routine".into()); }
        patch_routine(&mut r)?;
        let page = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize;
        if page == 0 { return Err("VirtualAlloc failed".into()); }
        let (ran, clone) = (page, page + 0x100);
        let entry = clone + ((ROUTINE_LEN + 0xf) & !0xf);
        let code = our_code(shows, ran as u64);
        if entry + code.len() > page + 0x10000 { return Err("too many episodes for one page".into()); }
        std::ptr::copy_nonoverlapping(r.as_ptr(), clone as *mut u8, r.len());
        std::ptr::copy_nonoverlapping(code.as_ptr(), entry as *mut u8, code.len());
        install_hook(crate::image_base())?;
        let keys: Vec<(u32, String)> = shows.iter().flat_map(|s| {
            let mut v = vec![(show_key(&s.tag), format!("{} show", s.name))];
            v.extend((0..s.episodes.len()).map(|i| (episode_key(&s.tag, i), format!("{} ep {}", s.name, i + 1))));
            v }).collect();
        {
            let mut f = crate::songs::FOCUS_KEYS.lock().unwrap();
            f.extend_from_slice(&[0x167d345f, 0xe7c61ca5, 0x8ed8dc4e, 0x4229204a, 0x52f89b7a]);
            for s in shows { f.push(show_key(&s.tag)); }
        }
        start_sel_watch(keys);
        TARGETS[1].store(clone, Ordering::SeqCst); TARGETS[0].store(entry, Ordering::SeqCst);
        RAN.store(ran, Ordering::SeqCst);
        log(&format!("odplay: our code at {entry:#x} ({} bytes: {} shows, {} episodes), routine {routine:#x} copied to {clone:#x}, call hook in",
            code.len(), shows.len(), shows.iter().map(|s| s.episodes.len()).sum::<usize>()));
    }
    let new = splice_code();
    let mut check = vec![0u8; tail.len()];
    if !read(at, &mut check) || check != tail { return Err("changed under us".into()); }
    if !write(at, &new) { return Err("can't write".into()); }
    SPLICED.lock().unwrap().push((at, check));
    Ok(format!("list function spliced at {at:#x}"))
}

static RAN: AtomicUsize = AtomicUsize::new(0);
/// Whether our function has run (the menu built its lists with our shows) and how many marker calls the hook saw.
pub fn status() -> (bool, u64, u32) {
    let r = RAN.load(Ordering::SeqCst);
    if r == 0 { return (false, 0, 0); }
    let list = unsafe { crate::game::rq(r + 8) };
    let mut n = [0u8; 4];
    let count = if list > 0x10000 && read(list + 0x10, &mut n) { u32::from_le_bytes(n) } else { u32::MAX };
    (unsafe { crate::game::rq(r) } == 1, MARKER_CALLS.load(Ordering::Relaxed), count)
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
        assert_eq!(base + at, 0x28_1421_9b7e);
        assert!(splice_code().len() <= tail.len());
        let mut routine = d[r..r + ROUTINE_LEN].to_vec(); patch_routine(&mut routine).unwrap();
        let dir = std::path::PathBuf::from("C:\\Users\\DeVaughn RTX\\Music\\WayBack Radio");
        let show = read_show(&dir, 0).unwrap();
        assert_eq!(show.episodes.len(), 14); assert_eq!(show.name, "WayBack Radio");
        let code = our_code(&[show], 0x2815_9000_0000);
        let out = std::env::var("OD_OUT").unwrap();
        std::fs::write(format!("{out}\\routine.bin"), &routine).unwrap();
        std::fs::write(format!("{out}\\splice.bin"), splice_code()).unwrap();
        std::fs::write(format!("{out}\\code.bin"), &code).unwrap();
    }
    #[test]
    fn code_shape() {
        let s = Show { name: "x".into(), tag: "p0".into(), episodes: vec![Episode { title: "a".into(), path: "a.mp3".into() }, Episode { title: "b".into(), path: "b.mp3".into() }], logo: None, icon: 0 };
        let c = our_code(&[s], 0x1000);
        assert_eq!(decode_op(&c[c.len() - 2..]), RET_VOID);
        assert_eq!(&c[..2], &word(FRAME));
    }
}

// ---- test 62 (diagnostic): where does the menu remember the picked show? ----
// On Demand opens on the show that is playing (test 60), else on a remembered pick that never holds ours (tests 52,
// 61). Every half second this looks through the menu script's memory (the regions holding its thread and its two
// data areas) for the show keys (the game's five and ours) and our episode keys, and logs where they appear,
// disappear or change, so a pick/leave/return shows which value the menu keeps.
static MENU_THREAD: AtomicUsize = AtomicUsize::new(0);
static SEL_WATCH: std::sync::Once = std::sync::Once::new();

fn start_sel_watch(ours: Vec<(u32, String)>) {
    SEL_WATCH.call_once(move || { let _ = std::thread::Builder::new().name("vi_od_sel".into()).spawn(move || sel_watch(ours)); });
}


static ARG0S: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
static ARG_NOTE: Mutex<String> = Mutex::new(String::new());

fn show_name(k: u32) -> &'static str {
    match k { 0x167d345f => "VCTS", 0xe7c61ca5 => "Safe Trap", 0x8ed8dc4e => "Final Act", 0x4229204a => "Drunk Kings", 0x52f89b7a => "FMM", _ => "WayBack" }
}

fn sel_watch(_ours: Vec<(u32, String)>) {
    // test 64: the menu keeps its state in a C++ object its script functions get as argument 0 (VM ops read fields of
    // it). This watches that object and the blocks its first 0x100 bytes point to, field by field, and logs each
    // change between the carousel label's show names (the pick moving).
    let t0 = std::time::Instant::now();
    let mut blocks: Vec<(String, usize, Vec<u32>, Vec<u16>)> = Vec::new();
    let mut lines = 0usize;
    let mut started: Option<std::time::Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if MENU_THREAD.load(Ordering::Relaxed) == 0 { continue; }
        let st = *started.get_or_insert_with(std::time::Instant::now);
        if blocks.is_empty() {
            // 20 s of the menu's calls, then the objects its functions get most
            if st.elapsed().as_secs() < 20 { continue; }
            let note = ARG_NOTE.lock().unwrap().clone();
            let mut c = ARG0S.lock().unwrap().clone();
            c.sort_by(|a, b| b.1.cmp(&a.1));
            log(&format!("odsel: {note}; argument 0 pointers: {}", c.iter().take(12).map(|(p, n)| format!("{p:#x} x{n}")).collect::<Vec<_>>().join(", ")));
            for (i, &(obj, _)) in c.iter().take(4).enumerate() {
                if !unsafe { crate::probe::readable(obj, 0x400) } { continue; }
                blocks.push((format!("obj{i}"), obj, vec![0; 0x100], vec![0; 0x100]));
                for k in (0..0x100).step_by(8) {
                    let p = unsafe { crate::game::rq(obj + k) };
                    if p > 0x10000 && p & 7 == 0 && p != obj && unsafe { crate::probe::readable(p, 0x200) } && !blocks.iter().any(|b| b.1 == p) {
                        blocks.push((format!("obj{i}+{k:#x}"), p, vec![0; 0x80], vec![0; 0x80]));
                    }
                }
            }
            if blocks.is_empty() { log("odsel: no readable argument 0 object"); started = Some(std::time::Instant::now() + Duration::from_secs(3600)); continue; }
            for (_, b, v, _) in blocks.iter_mut() { let mut buf = vec![0u8; v.len() * 4]; if read(*b, &mut buf) { for (i, c) in buf.chunks_exact(4).enumerate() { v[i] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]); } } }
            log(&format!("odsel: watching {}", blocks.iter().map(|b| format!("{} {:#x}", b.0, b.1)).collect::<Vec<_>>().join(", ")));
            for (name, b, v, _) in &blocks {
                for row in v.chunks(8).enumerate() { log(&format!("odsel:   {name} +{:#05x}: {}", row.0 * 32, row.1.iter().map(|x| format!("{x:08x}")).collect::<Vec<_>>().join(" "))); }
                let _ = b;
            }
            continue;
        }
        if lines > 6000 { continue; }
        for (t, k) in std::mem::take(&mut *crate::songs::FOCUS_EV.lock().unwrap()) {
            log(&format!("odsel: {:.2} s: label shows {}", t.duration_since(t0).as_secs_f32(), show_name(k))); lines += 1;
        }
        let secs = t0.elapsed().as_secs_f32();
        for (name, b, v, cnt) in blocks.iter_mut() {
            let mut buf = vec![0u8; v.len() * 4];
            if !read(*b, &mut buf) { continue; }
            for (i, c) in buf.chunks_exact(4).enumerate() {
                let x = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                if x == v[i] { continue; }
                cnt[i] = cnt[i].saturating_add(1);
                if cnt[i] <= 40 { log(&format!("odsel: {secs:.2} s: {name} +{:#x}: {:#x} -> {:#x}{}", 4 * i, v[i], x, if cnt[i] == 40 { " (no more for this field)" } else { "" })); lines += 1; }
                v[i] = x;
            }
        }
    }
}
