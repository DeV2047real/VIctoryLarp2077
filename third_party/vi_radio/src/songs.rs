//! Step 4: song title and artist on the radio wheel for our station.
//!
//! The wheel's script asks two natives for the playing song's text keys. Their helpers (title image+0x4c0bbd0, artist
//! image+0x4c0bd00, both `(16-byte entity handle*) -> u32 key`) resolve the entity's station, its current track and the
//! track's text ID, and return joaat("<id>s") / joaat("<id>a"), or 0 with no track. Our station has no track, so they
//! return 0 for it. Two detours:
//! - the helpers: when the player's car radio is tuned to our clone (emitter+0x1c0, as the helpers read it), answer
//!   our own keys, whatever the game's answer (item 3 gives the clone a carrier song with a name of its own);
//! - the text lookup (image+0x37580d0 `(ctx, key, flag, out) -> text object`): for our keys, our text objects
//!   {vtable of a real text object, char* to our buffer}; `out` (a text-block reference) is left as it is.
//! The wheel fetches a song's text only when the key changes (a fixed key showed the first song forever, 2026-12-08),
//! so each song gets its own key: base + (generation % 64). tools/radio_link.py bumps the u32 generation at data+0x40
//! after writing new text; the lookup accepts all 64 keys of each range (old keys the UI still holds resolve too).
//! Every detour is a plain `jmp` into a Rust function (no stub frames), and the original runs through a trampoline of
//! its own displaced prologue, so stack walks and exceptions see only real frames.
use crate::game::*;
use crate::{hook, log};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
use windows_sys::Win32::System::Memory::{VirtualAlloc, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};

pub const FN_TITLE_KEY: usize = 0x4c0bbd0;
pub const FN_ARTIST_KEY: usize = 0x4c0bd00;
pub const FN_TEXT_RESOLVE: usize = 0x37580d0;
pub(crate) const PRO_KEY: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x50];             // push rsi; sub rsp, 0x50
pub(crate) const PRO_RESOLVE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];   // push r15; push r14; push r13
pub const BUF_MAX: usize = 0x200;
const GEN_OFF: usize = 0x40;     // u32 song generation in the data page, bumped by radio_link
const NKEYS: u32 = 64;

pub fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for c in s.bytes() { h = h.wrapping_add(c.to_ascii_lowercase() as u32); h = h.wrapping_add(h << 10); h ^= h >> 6; }
    h = h.wrapping_add(h << 3); h ^= h >> 11; h.wrapping_add(h << 15)
}

static TITLE_KEY: AtomicUsize = AtomicUsize::new(0);
static ARTIST_KEY: AtomicUsize = AtomicUsize::new(0);
static TITLE_OBJ: AtomicUsize = AtomicUsize::new(0);
static ARTIST_OBJ: AtomicUsize = AtomicUsize::new(0);
pub static TITLE_BUF: AtomicUsize = AtomicUsize::new(0);
pub static ARTIST_BUF: AtomicUsize = AtomicUsize::new(0);
static ORIG_TITLE: AtomicUsize = AtomicUsize::new(0);
static ORIG_ARTIST: AtomicUsize = AtomicUsize::new(0);
static ORIG_RESOLVE: AtomicUsize = AtomicUsize::new(0);
static PATCHES: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());
static GEN: AtomicUsize = AtomicUsize::new(0);

unsafe fn gen() -> u32 { let g = GEN.load(Ordering::Relaxed); if g == 0 { 0 } else { std::ptr::read_volatile(g as *const u32) % NKEYS } }

/// Wheel queries answered with our keys while the emitter was tuned to our station but not yet "playing" (state != 2,
/// a retune): before 2026-12-10 those frames showed the carrier song's own name. Logged by link.rs.
pub static EARLY: AtomicU32 = AtomicU32::new(0);
pub static EARLY_STATE: AtomicU32 = AtomicU32::new(0);

/// Our station is the one the player's car radio is tuned to (driver or passenger), playing or not. The helpers read
/// the station the same way (emitter+0x1c0, no state check: 0x4c0bc3a), so this agrees with them on every frame.
/// player_station() also wants state 2, which a retune leaves for a frame or two: then the carrier's name got through.
unsafe fn ours_tuned() -> bool {
    let image = crate::image_base(); if image == 0 { return false; }
    let r = radio_object(image); if r == 0 { return false; }
    let clone = crate::setup::CLONE.load(Ordering::Relaxed);
    if clone == 0 { return false; }
    let em = player_emitter(image, r);
    if em == 0 { return current_station(r) == clone; }
    let ours = rq(em + EM_STATION) == clone;
    if ours {
        let s = rd(em + EM_STATE);
        if s != 2 { EARLY.fetch_add(1, Ordering::Relaxed); EARLY_STATE.store(s, Ordering::Relaxed); }
    }
    ours
}

// Our keys whenever the player's radio is on our station: with item 3 the station has a carrier song of its own (its
// key is not 0), and that song's name must not show.
unsafe extern "system" fn title_key_hook(handle: usize) -> u32 {
    let f: unsafe extern "system" fn(usize) -> u32 = std::mem::transmute(ORIG_TITLE.load(Ordering::Relaxed));
    let k = f(handle);
    if ours_tuned() { (TITLE_KEY.load(Ordering::Relaxed) as u32).wrapping_add(gen()) } else { k }
}
unsafe extern "system" fn artist_key_hook(handle: usize) -> u32 {
    let f: unsafe extern "system" fn(usize) -> u32 = std::mem::transmute(ORIG_ARTIST.load(Ordering::Relaxed));
    let k = f(handle);
    if ours_tuned() { (ARTIST_KEY.load(Ordering::Relaxed) as u32).wrapping_add(gen()) } else { k }
}
/// test 64 (diagnostic): show keys (the game's and ours) whose name the carousel label asks for, in order: when the
/// pick moves. odplay's watcher logs them between the menu object's changes.
pub static FOCUS_KEYS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
pub static FOCUS_EV: Mutex<Vec<(std::time::Instant, u32)>> = Mutex::new(Vec::new());
static LAST_FOCUS: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn resolve_hook(ctx: usize, key: u32, flag: usize, out: usize) -> usize {
    if key != LAST_FOCUS.load(Ordering::Relaxed) && FOCUS_KEYS.try_lock().is_ok_and(|k| k.contains(&key)) {
        LAST_FOCUS.store(key, Ordering::Relaxed);
        if let Ok(mut e) = FOCUS_EV.try_lock() { if e.len() < 4000 { e.push((std::time::Instant::now(), key)); } }
    }
    let n = EXTRA_N.load(Ordering::Acquire);
    for i in 0..n { if EXTRA_KEY[i].load(Ordering::Relaxed) == key {
        // research: who asks for our texts (each key once): does the show-name label ask for our show's key?
        if MISS_ON.load(Ordering::Relaxed) && i < 64 && !EXTRA_SEEN[i].swap(true, Ordering::Relaxed) {
            if let Ok(mut g) = FOUND_LOG.try_lock() { g.push(format!("{key:#010x} (ours) asked from {}", trace())); }
        }
        let obj = EXTRA_OBJ[i].load(Ordering::Relaxed);
        // a show name (the carousel label): what the game's lookup does when it finds a text, with the bank the game's
        // show names come from: the caller's handle names the bank, and `out` (the label's handle) is registered
        // with it (image+0x37580d0's end). Test 41: without it our label stayed blank.
        let bank = SHOW_BANK.load(Ordering::Relaxed);
        if bank != 0 && LABEL_KEYS.try_lock().is_ok_and(|k| k.contains(&key)) {
            std::ptr::write_unaligned(ctx as *mut usize, bank);
            if out != 0 {
                let reg: unsafe extern "system" fn(usize, usize, u32) = std::mem::transmute(crate::image_base() + FN_REGISTER);
                reg(out, bank, 0);
            }
            BANKED.fetch_add(1, Ordering::Relaxed);
        }
        return obj;
    } }
    if key.wrapping_sub(TITLE_KEY.load(Ordering::Relaxed) as u32) < NKEYS { return TITLE_OBJ.load(Ordering::Relaxed); }
    if key.wrapping_sub(ARTIST_KEY.load(Ordering::Relaxed) as u32) < NKEYS { return ARTIST_OBJ.load(Ordering::Relaxed); }
    let f: unsafe extern "system" fn(usize, u32, usize, usize) -> usize = std::mem::transmute(ORIG_RESOLVE.load(Ordering::Relaxed));
    let r = f(ctx, key, flag, out);
    // the bank the game's show names are in (the lookup leaves it in the caller's handle)
    if r != 0 && SHOW_BANK.load(Ordering::Relaxed) == 0 && GAME_SHOW_KEYS.contains(&key) {
        let b = rq(ctx);
        if (b & 0xffff_ffff) != 0 && (b >> 32) != 0xffff_ffff { SHOW_BANK.store(b, Ordering::SeqCst); }
    }
    if r == 0 && MISS_ON.load(Ordering::Relaxed) { note_miss(key); }
    if r != 0 && MISS_ON.load(Ordering::Relaxed) { note_found(key, r); }
    r
}

/// Keys the game asked for that have no text (odplay.rs logs them: which key a label of its menu wants).
pub static MISS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const MISS_MAX: usize = 64;
static MISS: [AtomicU32; MISS_MAX] = [const { AtomicU32::new(0) }; MISS_MAX];
static MISS_N: AtomicUsize = AtomicUsize::new(0);
fn note_miss(key: u32) {
    let n = MISS_N.load(Ordering::Acquire).min(MISS_MAX);
    if key == 0 || MISS[..n].iter().any(|m| m.load(Ordering::Relaxed) == key) { return; }
    let i = MISS_N.fetch_add(1, Ordering::AcqRel);
    if i < MISS_MAX { MISS[i].store(key, Ordering::Release); }
    if i < 16 { if let Ok(mut g) = FOUND_LOG.try_lock() { g.push(format!("{key:#010x} not found, asked from {}", trace())); } }
}
/// The game's functions on the stack (image offsets), nearest first: who asked for a text.
fn trace() -> String {
    let mut f = [std::ptr::null_mut::<core::ffi::c_void>(); 40];
    let n = unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(0, 40, f.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let image = crate::image_base();
    f[..n].iter().map(|&p| p as usize).filter(|&p| p > image && p < image + 0xc00_0000).take(14)
        .map(|p| format!("{:#x}", p - image)).collect::<Vec<_>>().join(" < ")
}

/// Research: keys whose text names a game show (which key the menu's show-name label uses), once each.
const SHOWS: [&[u8]; 4] = [b"true stories", b"safe trap", b"drunk kings", b"final act"];
static FOUND: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];
static FOUND_N: AtomicUsize = AtomicUsize::new(0);
pub static FOUND_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
unsafe fn note_found(key: u32, obj: usize) {
    let n = FOUND_N.load(Ordering::Acquire).min(32);
    if n >= 32 || FOUND[..n].iter().any(|f| f.load(Ordering::Relaxed) == key) { return; }
    if obj < 0x10000 || obj % 8 != 0 { return; }
    let sp = rq(obj + 8);
    if sp < 0x10000 { return; }
    let mut t = Vec::new();
    for i in 0..96 { let b = rb(sp + i); if b == 0 { break; } t.push(b.to_ascii_lowercase()); }
    if !SHOWS.iter().any(|w| t.windows(w.len()).any(|x| x == *w)) { return; }
    let i = FOUND_N.fetch_add(1, Ordering::AcqRel);
    if i < 32 { FOUND[i].store(key, Ordering::Release); }
    // the label path asks the object itself for its text (vtable +8, image+0xc3f3e0): give our show names the
    // vtable of a game show's name (test 41; ours had the station label's, which the label path shows as blank)
    let vt = rq(obj);
    let image = crate::image_base();
    if LABEL_VT.load(Ordering::Relaxed) == 0 && vt > image && vt < image + 0xc00_0000 {
        LABEL_VT.store(vt, Ordering::SeqCst);
        let model = crate::setup::TEXT_OBJ.load(Ordering::Relaxed);
        let mvt = if model != 0 { rq(model) } else { 0 };
        let dump = |o: usize| (0..6).map(|k| format!("{:#x}", rq(o + 8 * k))).collect::<Vec<_>>().join(" ");
        let msg = format!("game show name object {obj:#x} vtable image+{:#x} [{}]; our model's vtable image+{:#x} [{}]; {} of ours get the game's",
            vt - image, dump(obj), mvt.wrapping_sub(image), if model != 0 { dump(model) } else { String::new() }, relabel(vt));
        if let Ok(mut g) = FOUND_LOG.try_lock() { g.push(msg); }
    }
    if let Ok(mut g) = FOUND_LOG.try_lock() { g.push(format!("{key:#010x} = \"{}\" from {}", String::from_utf8_lossy(&t), trace())); }
}

/// Missing keys noted since `from` (and the new count).
pub fn misses(from: usize) -> (Vec<u32>, usize) {
    let n = MISS_N.load(Ordering::Acquire).min(MISS_MAX);
    ((from.min(n)..n).map(|i| MISS[i].load(Ordering::Acquire)).filter(|&k| k != 0).collect(), n)
}

/// The game's show names (test 38): Vice City True Stories, The Safe Trap, Final Act, Drunk Kings.
const GAME_SHOW_KEYS: [u32; 4] = [0x167d345f, 0xe7c61ca5, 0x8ed8dc4e, 0x4229204a];
/// Their text bank handle ({u32, u32}, as the lookup leaves it in its first argument); 0 = not seen yet.
pub static SHOW_BANK: AtomicUsize = AtomicUsize::new(0);
pub static BANKED: AtomicUsize = AtomicUsize::new(0);
/// (handle*, bank, 0): registers a text handle with a bank (image+0x9b30d0)
const FN_REGISTER: usize = 0x9b30d0;
/// Vtable of a game show name's text object (0 = not seen yet); keys of ours that are show names.
static LABEL_VT: AtomicUsize = AtomicUsize::new(0);
static LABEL_KEYS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// Our show names: their text objects take the game show names' vtable once it is seen.
pub fn label_keys(keys: &[u32]) {
    LABEL_KEYS.lock().unwrap().extend_from_slice(keys);
    let vt = LABEL_VT.load(Ordering::SeqCst);
    if vt != 0 { unsafe { relabel(vt); } }
}
unsafe fn relabel(vt: usize) -> usize {
    let Ok(keys) = LABEL_KEYS.try_lock() else { return 0 };
    let n = EXTRA_N.load(Ordering::Acquire);
    let mut done = 0;
    for i in 0..n {
        if keys.contains(&EXTRA_KEY[i].load(Ordering::Relaxed)) {
            let o = EXTRA_OBJ[i].load(Ordering::Relaxed);
            if o != 0 { std::ptr::write_volatile(o as *mut usize, vt); done += 1; }
        }
    }
    done
}

/// Fixed texts for other keys (odplay.rs: the ON DEMAND shows and episodes made from music folders).
const EXTRA_MAX: usize = 1024;
static EXTRA_KEY: [AtomicU32; EXTRA_MAX] = [const { AtomicU32::new(0) }; EXTRA_MAX];
static EXTRA_OBJ: [AtomicUsize; EXTRA_MAX] = [const { AtomicUsize::new(0) }; EXTRA_MAX];
static EXTRA_N: AtomicUsize = AtomicUsize::new(0);
static EXTRA_SEEN: [std::sync::atomic::AtomicBool; 64] = [const { std::sync::atomic::AtomicBool::new(false) }; 64];
static EXTRA_LOCK: Mutex<()> = Mutex::new(());

/// Make `key` resolve to `text` (needs install() first; false if not installed or full). The text object and its
/// string stay for the life of the process.
pub fn add_text(key: u32, text: &str) -> bool {
    let model = crate::setup::TEXT_OBJ.load(Ordering::SeqCst);
    if model == 0 || ORIG_RESOLVE.load(Ordering::SeqCst) == 0 { return false; }
    let _g = EXTRA_LOCK.lock().unwrap();
    let n = EXTRA_N.load(Ordering::Acquire);
    let mut bytes: Vec<u8> = text.as_bytes().iter().copied().filter(|&b| b != 0).collect(); bytes.push(0);
    let buf = Box::leak(bytes.into_boxed_slice()).as_ptr() as usize;
    let obj = Box::leak(Box::new([unsafe { rq(model) }, buf])).as_ptr() as usize;
    for i in 0..n { if EXTRA_KEY[i].load(Ordering::Relaxed) == key { EXTRA_OBJ[i].store(obj, Ordering::Release); return true; } }
    if n >= EXTRA_MAX { return false; }
    EXTRA_OBJ[n].store(obj, Ordering::Relaxed); EXTRA_KEY[n].store(key, Ordering::Relaxed);
    EXTRA_N.store(n + 1, Ordering::Release);
    true
}

/// Write `text` into a song buffer (UTF-8, cut to fit, NUL-terminated).
pub unsafe fn write_buf(buf: usize, text: &str) {
    if buf == 0 { return; }
    let mut n = text.len().min(BUF_MAX - 1);
    while !text.is_char_boundary(n) { n -= 1; }
    std::ptr::copy_nonoverlapping(text.as_ptr(), buf as *mut u8, n);
    std::ptr::write_bytes((buf + n) as *mut u8, 0, BUF_MAX - n);
}

/// New song: both texts, then a new generation (fresh keys, so the wheel re-reads them). Called by link.rs.
pub unsafe fn set_song(title: &str, artist: &str) {
    write_buf(TITLE_BUF.load(Ordering::SeqCst), title);
    write_buf(ARTIST_BUF.load(Ordering::SeqCst), artist);
    let g = GEN.load(Ordering::SeqCst);
    if g != 0 { std::ptr::write_volatile(g as *mut u32, std::ptr::read_volatile(g as *const u32).wrapping_add(1)); }
}

pub unsafe fn install(image: usize) -> Result<(usize, usize, usize), String> {
    if TITLE_BUF.load(Ordering::SeqCst) != 0 { return Ok((TITLE_BUF.load(Ordering::SeqCst), ARTIST_BUF.load(Ordering::SeqCst), GEN.load(Ordering::SeqCst))); }
    let model = crate::setup::TEXT_OBJ.load(Ordering::SeqCst);
    if model == 0 { return Err("no model text object (set_name has not run)".into()); }
    // data: two text objects {vtable, char*} (+0, +0x10), the song generation (+0x40, zeroed by VirtualAlloc), two buffers
    let data = VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize;
    if data == 0 { return Err("VirtualAlloc failed".into()); }
    let (tobj, aobj, tbuf, abuf) = (data, data + 0x10, data + 0x100, data + 0x100 + BUF_MAX);
    std::ptr::write_unaligned(tobj as *mut usize, rq(model)); std::ptr::write_unaligned((tobj + 8) as *mut usize, tbuf);
    std::ptr::write_unaligned(aobj as *mut usize, rq(model)); std::ptr::write_unaligned((aobj + 8) as *mut usize, abuf);
    write_buf(tbuf, "Spotify"); write_buf(abuf, "");
    TITLE_KEY.store(joaat("vi_radio_song_title") as usize, Ordering::SeqCst);
    ARTIST_KEY.store(joaat("vi_radio_song_artist") as usize, Ordering::SeqCst);
    TITLE_OBJ.store(tobj, Ordering::SeqCst); ARTIST_OBJ.store(aobj, Ordering::SeqCst); GEN.store(data + GEN_OFF, Ordering::SeqCst);
    TITLE_BUF.store(tbuf, Ordering::SeqCst); ARTIST_BUF.store(abuf, Ordering::SeqCst);
    // code: trampolines + thunks within rel32 reach of the image
    let page = hook::near_page(image).ok_or("no free page near the image")?;
    let mut at = page;
    // the text lookup first: our keys must resolve before the helpers can hand them out
    hook::detour(&mut at, image + FN_TEXT_RESOLVE, &PRO_RESOLVE, resolve_hook as *const () as usize, false, &ORIG_RESOLVE, &PATCHES)?;
    hook::detour(&mut at, image + FN_TITLE_KEY, &PRO_KEY, title_key_hook as *const () as usize, false, &ORIG_TITLE, &PATCHES)?;
    hook::detour(&mut at, image + FN_ARTIST_KEY, &PRO_KEY, artist_key_hook as *const () as usize, false, &ORIG_ARTIST, &PATCHES)?;
    log(&format!("songs: hooks in (title keys {:#010x}+0..{NKEYS}, artist keys {:#010x}+0..{NKEYS}); buffers title {tbuf:#x} artist {abuf:#x}, generation {:#x}",
        TITLE_KEY.load(Ordering::SeqCst), ARTIST_KEY.load(Ordering::SeqCst), data + GEN_OFF));
    Ok((tbuf, abuf, data + GEN_OFF))
}

/// Restore the patched prologues and give in-flight calls time to leave our code.
pub unsafe fn teardown() {
    let n = hook::undo_detours(&PATCHES);
    log(&format!("songs: {n} hooks removed"));
}
