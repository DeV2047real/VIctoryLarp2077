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

/// The most songs one show gets. VIEW EPISODES worked with 52 and crashed the game with 113 (the menu's episode list
/// has a fixed size somewhere in between), so a longer folder becomes volumes of at most this many: 52, the most
/// known to work.
pub const MAX_EPISODES: usize = 52;

/// Folders with more than MAX_EPISODES songs become "<name> Vol. 1", "Vol. 2", ... of nearly equal size, in order,
/// each with the folder's logo.
pub fn split_long(shows: Vec<Show>) -> Vec<Show> {
    let mut out = Vec::new();
    for s in shows {
        let n = s.episodes.len();
        if n <= MAX_EPISODES { out.push(s); continue; }
        let parts = n.div_ceil(MAX_EPISODES);
        let mut eps = s.episodes.into_iter();
        for k in 0..parts {
            // the first n % parts volumes get one more
            let size = n / parts + usize::from(k < n % parts);
            out.push(Show { name: format!("{} Vol. {}", s.name, k + 1), tag: format!("{}v{}", s.tag, k + 1),
                episodes: eps.by_ref().take(size).collect(), logo: s.logo.clone(), icon: 0 });
        }
    }
    out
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
        if off & 0xff == 0 { MENU_THREAD.store(thread, Ordering::Relaxed); }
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
    if !NATIVE_PATCH.lock().unwrap().is_empty() { crate::hook::undo_detours(&NATIVE_PATCH); }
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
    let shows_before = shows.len();
    shows = split_long(shows);
    if shows.len() != shows_before { log(&format!("odplay: long folders split: {} shows from {shows_before} folders (at most {MAX_EPISODES} songs each)", shows.len())); }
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
    let mut routine_said = false;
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
                // the routine's block may not be committed yet: try again on later passes (said once)
                Err(e) if e.starts_with("no add-episode routine") => { if !routine_said { routine_said = true; log(&format!("odplay: pattern at {at:#x}: {e}; trying again")); } }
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
        // the routine sits about 1 MB before the list function, usually in the same block; on some launches the
        // script's memory is split into more blocks (test 67), so the blocks within 32 MB of it count too
        let near: Vec<(usize, usize)> = regs.iter().copied().filter(|&(b, n)| b + n + 0x200_0000 > at && b < at + 0x200_0000).collect();
        let routine = find(rpat, &[(rb, rn)]).first().copied().or_else(|| find(rpat, &near).first().copied())
            .ok_or("no add-episode routine near it (not the script)")?;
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
        if let Err(e) = install_native_spy(crate::image_base()) { log(&format!("odplay: no open-position hook: {e}")); }
        {
            // the shows whose names the carousel label shows: songs.rs remembers the last one (the pick)
            let mut f = crate::songs::FOCUS_KEYS.lock().unwrap();
            f.extend_from_slice(&[0x167d345f, 0xe7c61ca5, 0x8ed8dc4e, 0x4229204a, 0x52f89b7a]);
            for s in shows { f.push(show_key(&s.tag)); }
        }
        start_sel_watch(shows.iter().map(|s| show_key(&s.tag)).collect());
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
    fn long_folders_become_volumes() {
        let ep = |i: usize| Episode { title: format!("s{i}"), path: format!("s{i}.mp3").into() };
        let show = |n: usize, tag: &str| Show { name: "Big".into(), tag: tag.into(), episodes: (0..n).map(ep).collect(), logo: None, icon: 0 };
        let out = split_long(vec![show(14, "p0"), show(113, "p1"), show(52, "p2"), show(53, "p3")]);
        let sizes: Vec<usize> = out.iter().map(|s| s.episodes.len()).collect();
        assert_eq!(sizes, [14, 38, 38, 37, 52, 27, 26]);
        assert_eq!(out[1].name, "Big Vol. 1"); assert_eq!(out[3].name, "Big Vol. 3"); assert_eq!(out[3].tag, "p1v3");
        assert_eq!(out[3].episodes[0].title, "s76"); assert_eq!(out[0].name, "Big");
        assert!(out.iter().all(|s| s.episodes.len() <= MAX_EPISODES));
    }
    #[test]
    fn code_shape() {
        let s = Show { name: "x".into(), tag: "p0".into(), episodes: vec![Episode { title: "a".into(), path: "a.mp3".into() }, Episode { title: "b".into(), path: "b.mp3".into() }], logo: None, icon: 0 };
        let c = our_code(&[s], 0x1000);
        assert_eq!(decode_op(&c[c.len() - 2..]), RET_VOID);
        assert_eq!(&c[..2], &word(FRAME));
    }
}

// ---- the pick when ON DEMAND opens ----
/// The thread that runs the menu's script (seen when it calls our function).
static MENU_THREAD: AtomicUsize = AtomicUsize::new(0);
/// logs what the open-position hook did
static SEL_WATCH: std::sync::Once = std::sync::Once::new();

fn start_sel_watch(ours: Vec<u32>) {
    SEL_WATCH.call_once(move || { let _ = std::thread::Builder::new().name("vi_od_sel".into()).spawn(move || sel_watch(ours)); });
}




// The pick when ON DEMAND opens (tests 52-66). The menu opens on the playing show, else on the one picked last.
// Test 66 found how: every native the menu's script calls goes through image+0x3de2250(thread, native id, args,
// results, count); on opening it calls native 0xc0000503(carousel, show count, position, 1), positions in carousel
// order (the game's five, then ours: WayBack was 5 of 6). The position it keeps for "picked last" is never ours, so
// leaving from WayBack reopened on the show before it. When the pick was one of our shows and no episode (the game's
// or ours) is playing, that position becomes our show's.
const FN_NATIVE: usize = 0x3de2250;
const PRO_NATIVE: [u8; 6] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53]; // push r14; push rsi; push rdi; push rbp; push rbx
const NATIVE_FOCUS: u32 = 0xc000_0503;
static ORIG_NATIVE: AtomicUsize = AtomicUsize::new(0);
static NATIVE_PATCH: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());
/// our shows' keys, in the order the list function adds them
static OUR_SHOWS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// the show picked when ON DEMAND was left
static PICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static FOCUS_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

unsafe extern "system" fn native_hook(thread: usize, id: u32, args: usize, res: usize, n: i32) -> u32 {
    let f: unsafe extern "system" fn(usize, u32, usize, usize, i32) -> u32 = std::mem::transmute(ORIG_NATIVE.load(Ordering::Relaxed));
    if id == NATIVE_FOCUS && args > 0x10000 && thread == MENU_THREAD.load(Ordering::Relaxed) {
        let count = std::ptr::read_unaligned((args + 8) as *const u32) as usize;
        // the position is the slot's low 32 bits (test 71: the high half sometimes holds 2)
        let pos = std::ptr::read_unaligned((args + 16) as *const u32) as u64;
        // test 69: the label shows the kept show's name a moment before this call (it builds the tile first), so the
        // pick is what it showed when the radio row's carousel opened (it opens just before ON DEMAND's)
        let r = crate::game::radio_object(crate::image_base());
        let wheel = if r != 0 { (crate::game::wheel_count(r) & 0xffff) as usize } else { 0 };
        if count == wheel { PICK.store(crate::songs::last_focus(), Ordering::Relaxed); }
        let focus = PICK.load(Ordering::Relaxed);
        // the game opens on the playing show, the game's or ours (test 71: with one of ours playing, a pick of
        // another of ours must not win): only when nothing plays does the pick count
        let playing = crate::odaudio::episode_playing();
        let mut msg = format!("opens at position {pos} of {count} (picked {focus:#010x}, episode playing {playing})");
        // the radio row's carousel opens through the same native (test 68: position 19 of 23): never that one
        if count == wheel { msg += " (radio row)"; }
        else if let Ok(ours) = OUR_SHOWS.try_lock() {
            if let Some(i) = ours.iter().position(|&k| k == focus) {
                if !playing && count >= ours.len() && (pos as usize) < count {
                    let want = (count - ours.len() + i) as u64;
                    if want != pos { std::ptr::write_unaligned((args + 16) as *mut u32, want as u32); msg += &format!(" -> {want} (ours)"); }
                }
            }
        }
        if let Ok(mut l) = FOCUS_LOG.try_lock() { if l.len() < 200 { l.push(msg); } }
    }
    f(thread, id, args, res, n)
}

unsafe fn install_native_spy(image: usize) -> Result<(), String> {
    let page = crate::hook::near_page(image).ok_or("no free page near the image")?;
    let mut at = page;
    crate::hook::detour(&mut at, image + FN_NATIVE, &PRO_NATIVE, native_hook as *const () as usize, false, &ORIG_NATIVE, &NATIVE_PATCH)?;
    log("odplay: open-position hook in");
    Ok(())
}


fn sel_watch(ours: Vec<u32>) {
    *OUR_SHOWS.lock().unwrap() = ours;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        for m in std::mem::take(&mut *FOCUS_LOG.lock().unwrap()) { log(&format!("odplay: on demand {m}")); }
    }
}
