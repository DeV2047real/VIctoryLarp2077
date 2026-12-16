//! Our ON DEMAND episodes play their music files (odplay.rs puts them in the menu).
//!
//! - The menu plays an episode with native image+0x4bf0ed0 (args: station hash, episode play key, two flags). The game
//!   looks the key up as an audio asset; ours are not assets, so the station would play nothing. Our hook of that
//!   native swaps our key for a carrier: one of the game's own episodes (a Vice City True Stories episode, or the
//!   last of the game's episodes played), so the station plays a real stream, and remembers which of ours is on.
//! - Native image+0x4bf3d20 (station hash) answers which episode the station plays: while ours is on it says ours, so
//!   the menu marks our episode as the one playing.
//! - The wave players of the ON DEMAND station (inject.rs's GenerateFrame hook asks `audio`) get our file instead of
//!   the carrier's sound, 256 frames a mixer tick, raised by the carrier's headroom (as inject.rs does).
//! - The file is decoded by Windows (Media Foundation: mp3, m4a, flac, wav, wma) to 48 kHz stereo. At its end the
//!   next episode of the show follows (and the menu shows it as playing).
//!
//! - The time bar: the position (image+0x4bf3df0), length (0x4bf3cc0) and seek (0x4bf97b0) natives answer for our
//!   file while it is on; a seek, or a skip (0x4bf9850, L2/R2: -10 / +10 s), moves our file only (the carrier, 846 s, outlasts any song but is not moved).

use crate::game::{rd, rq};
use crate::log;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::core::HSTRING;
use windows::Win32::Media::MediaFoundation::*;

pub const OD_STATION: u32 = 0x48548c26;
/// The carrier: Vice City True Stories' first episode (episode key; the now-playing native answers its play key).
/// Test 33: played with it, the station reported 0x13ee0a98, 846 s long.
const CARRIER_EP: u32 = 0xedbd5cf7;
const CARRIER_PLAY: u32 = 0x13ee0a98;
const FN_PLAY: usize = 0x4bf0ed0;
const PRO_PLAY: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];          // push rsi; push rdi; sub rsp, 0x28
const FN_NOW: usize = 0x4bf3d20;
const PRO_NOW: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30];     // push rsi; push rdi; push rbx; sub rsp, 0x30
/// (radio object, station hash) -> station
const FN_STATION: usize = 0x9c9040;
const SR: f64 = 48000.0;
const FRAMES: usize = 256;

/// Our episodes: episode key (what the play native gets), play key (what now-playing answers), file, show, episode.
struct Ep { key: u32, play: u32, path: PathBuf, show: usize, ep: usize }
static EPS: OnceLock<Vec<Ep>> = OnceLock::new();

/// Episode key of ours that is on (0 = none).
static ACTIVE: AtomicU32 = AtomicU32::new(0);
static STATION: AtomicUsize = AtomicUsize::new(0);
/// The decoded file: a leaked Box<Pcm> (old ones are freed a swap later, see `publish`).
struct Pcm { key: u32, data: Vec<i16> }
static PCM: AtomicUsize = AtomicUsize::new(0);
static OLD: Mutex<Vec<(usize, std::time::Instant)>> = Mutex::new(Vec::new());
/// Frames played of the file, and the mixer tick that last moved it.
static POS: AtomicU64 = AtomicU64::new(0);
static TICK: AtomicU32 = AtomicU32::new(u32::MAX);
static WANT: Mutex<Option<u32>> = Mutex::new(None);
static WAKE: std::sync::Condvar = std::sync::Condvar::new();
pub static PLAYS: AtomicU64 = AtomicU64::new(0);
pub static BLOCKS: AtomicU64 = AtomicU64::new(0);
static ENDED: AtomicBool = AtomicBool::new(false);

static ORIG_PLAY: AtomicUsize = AtomicUsize::new(0);
static ORIG_NOW: AtomicUsize = AtomicUsize::new(0);
static PATCHES: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());

// ---- research: what the menu's station natives get and answer (each distinct call once, after our show is in) ----
/// (image offset, argument count, gives a result)
/// Test 33: 0x4bf3df0 = play position, 0x4bf3cc0 = length (both s, f32); 0x4bf40d0 and 0x4bf3ff0 start otherwise (not in).
const SPIES: [(usize, usize, bool); 7] = [(0x4bf40d0, 2, true), (0x4bf9850, 2, true), (0x4bf3ff0, 3, true), (0x4bf3cc0, 1, true),
    (0x4bf3df0, 1, true), (0x4bf2b70, 1, false), (0x4bf97b0, 2, true)];
const PRO_SPY: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];                  // push rsi; push rdi; sub rsp, 0x28
const PRO_SPY_40D0: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40];        // + push rbx; sub rsp, 0x40
const PRO_SPY_3FF0: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x38];              // sub rsp, 0x38
fn spy_prologue(name: usize) -> &'static [u8] { match name { 0x4bf40d0 => &PRO_SPY_40D0, 0x4bf3ff0 => &PRO_SPY_3FF0, _ => &PRO_SPY } }
static ORIG_SPY: [AtomicUsize; 7] = [const { AtomicUsize::new(0) }; 7];
static SEEN: Mutex<Vec<u64>> = Mutex::new(Vec::new());
pub static SPY_ON: AtomicBool = AtomicBool::new(false);
static SPY_LINES: AtomicU32 = AtomicU32::new(0);

unsafe fn spy_note(name: usize, args: usize, argc: usize, ret: Option<u32>, before: &[u32]) {
    // 0x4bf3df0 = the play position (s, f32), asked every frame: not logged
    if !SPY_ON.load(Ordering::Relaxed) || SPY_LINES.load(Ordering::Relaxed) >= 300 || args == 0 || name == 0x4bf3df0 { return; }
    let mut h: u64 = name as u64 ^ 0xcbf2_9ce4_8422_2325;
    for &a in before { h = (h ^ a as u64).wrapping_mul(0x100_0000_01b3); }
    h = (h ^ ret.unwrap_or(0xdead) as u64).wrapping_mul(0x100_0000_01b3);
    { let mut g = SEEN.lock().unwrap(); if g.contains(&h) { return; } g.push(h); }
    SPY_LINES.fetch_add(1, Ordering::Relaxed);
    let a: Vec<String> = before.iter().take(argc).map(|x| format!("{x:#x}")).collect();
    log(&format!("odspy: image+{name:#x}({}){}", a.join(", "), ret.map_or(String::new(), |r| format!(" -> {r:#x}"))));
}

unsafe fn args_of(ctx: usize, n: usize) -> Vec<u32> {
    let args = rq(ctx);
    if args == 0 { return vec![]; }
    (0..n).map(|i| rd(args + 8 * i)).collect()
}

unsafe extern "system" fn spy<const I: usize>(ctx: usize) {
    let (name, argc, has_ret) = SPIES[I];
    let f: unsafe extern "system" fn(usize) = std::mem::transmute(ORIG_SPY[I].load(Ordering::Relaxed));
    // the time bar while one of ours is on: our file's position, length and seek (not the carrier's)
    let args = rq(ctx);
    if args != 0 && rd(args) == OD_STATION && ACTIVE.load(Ordering::Relaxed) != 0 {
        if name == FN_SEEK {
            if let Some(len) = length_s() {
                let to = f32::from_bits(rd(args + 8));
                if SEEK_LOGS.fetch_add(1, Ordering::Relaxed) < 60 {
                    log(&format!("odaudio: seek to {to:.2} s (we were at {:.2} s of {len:.1})", position_s()));
                }
                if to.is_finite() { seek(to as f64, len); }
                let ret = rq(ctx + 8);
                if ret != 0 { std::ptr::write_unaligned(ret as *mut u64, 1); }
                return; // the carrier stays where it is
            }
        }
        // L2/R2: skip by (station, f32 seconds), +-10 in test 36: our song moves (the carrier stays)
        if name == FN_SKIP {
            if let Some(len) = length_s() {
                let by = f32::from_bits(rd(args + 8));
                if by.is_finite() { seek(position_s() + by as f64, len); }
                let ret = rq(ctx + 8);
                if ret != 0 { std::ptr::write_unaligned(ret as *mut u64, 1); }
                return;
            }
        }
        if name == 0x4bf40d0 || name == 0x4bf3ff0 || name == 0x4bf2b70 {
            let before = args_of(ctx, argc);
            f(ctx);
            let ret = if has_ret && rq(ctx + 8) != 0 { Some(rd(rq(ctx + 8))) } else { None };
            spy_note(name, args, argc, ret, &before); // each distinct call once
            return;
        }
        f(ctx);
        let ret = rq(ctx + 8);
        // the carrier (846 s) under songs that follow one another: rewound long before it ends (we're on the
        // script's thread here, as the menu's own seek is)
        if name == FN_POSITION && ret != 0 && f32::from_bits(rd(ret)) > CARRIER_REWIND_AT { rewind_carrier(); }
        if ret != 0 {
            let v = match name { FN_POSITION => Some(position_s()), FN_LENGTH => length_s(), _ => None };
            if let Some(v) = v { std::ptr::write_unaligned(ret as *mut u64, 0); std::ptr::write_unaligned(ret as *mut f32, v as f32); }
        }
        return;
    }
    if !SPY_ON.load(Ordering::Relaxed) { return f(ctx); }
    let before = args_of(ctx, argc);
    f(ctx);
    let ret = if has_ret && rq(ctx + 8) != 0 { Some(rd(rq(ctx + 8))) } else { None };
    spy_note(name, rq(ctx), argc, ret, &before);
}

/// Test 33/34: (station) -> play position, (station) -> length, (station, f32 s) -> 1: all in seconds.
const FN_POSITION: usize = 0x4bf3df0;
const FN_LENGTH: usize = 0x4bf3cc0;
const FN_SEEK: usize = 0x4bf97b0;
/// Test 36: (station, f32 seconds) -> 1: L2/R2 call it with -10 / +10.
const FN_SKIP: usize = 0x4bf9850;

const CARRIER_REWIND_AT: f32 = 600.0;
const SEEK_SPY: usize = 6;
pub static REWINDS: AtomicU64 = AtomicU64::new(0);
static SEEK_LOGS: AtomicU32 = AtomicU32::new(0);
unsafe fn rewind_carrier() {
    let orig = ORIG_SPY[SEEK_SPY].load(Ordering::Relaxed);
    if orig == 0 || SPIES[SEEK_SPY].0 != FN_SEEK { return; }
    let mut args = [OD_STATION as u64, 1.0f32.to_bits() as u64, 0, 0];
    let mut ret = [0u64; 2];
    let mut ctx = [args.as_mut_ptr() as u64, ret.as_mut_ptr() as u64, 2u64];
    let f: unsafe extern "system" fn(usize) = std::mem::transmute(orig);
    f(ctx.as_mut_ptr() as usize);
    REWINDS.fetch_add(1, Ordering::Relaxed);
}

/// Our file on now (decoded), if it is the one the menu has on.
unsafe fn current() -> Option<&'static Pcm> {
    let p = PCM.load(Ordering::Acquire);
    if p == 0 { return None; }
    let pc = &*(p as *const Pcm);
    (pc.key == ACTIVE.load(Ordering::Relaxed)).then_some(pc)
}
/// Seconds of our file played (0 while it decodes).
unsafe fn position_s() -> f64 {
    match current() { Some(pc) => (POS.load(Ordering::Relaxed) as f64).min(pc.data.len() as f64 / 2.0) / SR, None => 0.0 }
}
/// Our file's length in seconds (None while it decodes: the carrier's then).
unsafe fn length_s() -> Option<f64> { current().map(|pc| pc.data.len() as f64 / 2.0 / SR) }
fn seek(to: f64, len: f64) {
    let at = to.clamp(0.0, (len - 0.5).max(0.0));
    POS.store((at * SR) as u64 / FRAMES as u64 * FRAMES as u64, Ordering::SeqCst);
    ENDED.store(false, Ordering::SeqCst);
}

fn find(key: u32) -> Option<&'static Ep> { EPS.get()?.iter().find(|e| e.key == key) }

/// Native context: [0] = argument slots (8 bytes each; the result goes to [1]), +0x10 = i32 argument count.
unsafe extern "system" fn play_hook(ctx: usize) {
    let args = rq(ctx);
    let before = args_of(ctx, 4);
    spy_note(FN_PLAY, args, 4, None, &before);
    if args != 0 && rd(args) == OD_STATION {
        let key = rd(args + 8);
        if STATION.load(Ordering::Relaxed) == 0 { STATION.store(station(), Ordering::Relaxed); }
        // test 33: the menu plays a show as one call "play now" (4th argument 1) for the picked episode and one
        // "queue" (0) for each that follows, all with episode keys
        let now = rd(args + 24) != 0;
        if let Some(e) = find(key) {
            if !now { return; } // ours follow one another by themselves (see `audio`): nothing for the game to queue
            std::ptr::write_unaligned((args + 8) as *mut u32, CARRIER_EP);
            begin(e.key);
            log(&format!("odaudio: station {:#x} sound id {:#x}", STATION.load(Ordering::Relaxed),
                { let st = STATION.load(Ordering::Relaxed); if st == 0 { 0 } else { rd(st + crate::inject::ST_SOUND_ID) & 0xffff } }));
            log(&format!("odaudio: play {} (episode {} of show {})", e.path.display(), e.ep + 1, e.show + 1));
        } else if now && ACTIVE.swap(0, Ordering::SeqCst) != 0 {
            log(&format!("odaudio: the game's episode {key:#x} replaces ours"));
        }
    }
    let f: unsafe extern "system" fn(usize) = std::mem::transmute(ORIG_PLAY.load(Ordering::Relaxed));
    f(ctx);
}

unsafe extern "system" fn now_hook(ctx: usize) {
    let before = args_of(ctx, 1);
    let f: unsafe extern "system" fn(usize) = std::mem::transmute(ORIG_NOW.load(Ordering::Relaxed));
    f(ctx);
    let (args, ret) = (rq(ctx), rq(ctx + 8));
    if ret != 0 { spy_note(FN_NOW, args, 1, Some(rd(ret)), &before); }
    let a = ACTIVE.load(Ordering::Relaxed);
    if a != 0 && args != 0 && ret != 0 && rd(args) == OD_STATION && rd(ret) == CARRIER_PLAY {
        if let Some(e) = find(a) { std::ptr::write_unaligned(ret as *mut u32, e.play); }
    }
    if args != 0 && ret != 0 && rd(args) == OD_STATION { OD_NOW.store(rd(ret), Ordering::Relaxed); }
}

/// What the ON DEMAND station plays, as the menu last asked (0: nothing).
static OD_NOW: AtomicU32 = AtomicU32::new(0);
/// An episode is playing, the game's or ours (ours plays on the game's carrier episode, so the station reports one;
/// the menu then opens on its show). Not ACTIVE: that stays set after ours is turned off.
pub fn episode_playing() -> bool { OD_NOW.load(Ordering::Relaxed) != 0 }

/// The ON DEMAND station: from the radio object's list (plain reads), else the game's own lookup.
unsafe fn station() -> usize {
    let image = crate::image_base();
    let r = crate::game::radio_object(image);
    if r == 0 { return 0; }
    let n = crate::game::station_count(r).min(512) as usize;
    if let Some(st) = (0..n).map(|i| crate::game::station_at(r, i)).find(|&st| st != 0 && crate::game::station_hash(st) == OD_STATION) {
        return st;
    }
    let f: unsafe extern "system" fn(usize, u32) -> usize = std::mem::transmute(image + FN_STATION);
    let st = f(r, OD_STATION);
    log(&format!("odaudio: ON DEMAND station {st:#x} (not in the station list; the game's lookup)"));
    st
}

fn begin(key: u32) {
    ACTIVE.store(key, Ordering::SeqCst);
    ENDED.store(false, Ordering::SeqCst);
    PLAYS.fetch_add(1, Ordering::Relaxed);
    *WANT.lock().unwrap() = Some(key);
    WAKE.notify_one();
}

/// Called by inject.rs's GenerateFrame hook for every wave player that produced a block: ours if it plays for the
/// ON DEMAND station while one of our episodes is on.
pub unsafe fn audio(wp: usize, ob: usize, tick: u32) {
    let a = ACTIVE.load(Ordering::Relaxed);
    let st = STATION.load(Ordering::Relaxed);
    if a == 0 || st == 0 { return; }
    let sid = core::ptr::read_unaligned((st + crate::inject::ST_SOUND_ID) as *const u16);
    if sid == 0xffff || core::ptr::read_unaligned((wp + crate::inject::WP_SOUND_ID) as *const u16) != sid { return; }
    let p = PCM.load(Ordering::Acquire);
    let pcm = if p != 0 && (*(p as *const Pcm)).key == a { Some(&*(p as *const Pcm)) } else { None };
    // the first wave player of a tick moves the file on; the others of the same tick get the same block
    let mut pos = POS.load(Ordering::Relaxed);
    if pcm.is_some() {
        let last = TICK.swap(tick, Ordering::AcqRel);
        if last != tick { pos = POS.fetch_add(FRAMES as u64, Ordering::AcqRel); BLOCKS.fetch_add(1, Ordering::Relaxed); }
        else { pos = pos.saturating_sub(FRAMES as u64); }
    }
    let h = core::ptr::read_unaligned((wp + crate::inject::WP_HEADROOM) as *const f32);
    let hg = if h.is_finite() && h.abs() <= 24.0 { 10f32.powf(h / 20.0) } else { 1.0 };
    let ch = (core::ptr::read_unaligned((wp + crate::inject::WP_CHANNELS) as *const u16) as usize).min(8);
    for i in 0..ch {
        let slot = core::ptr::read_unaligned((wp + crate::inject::WP_SLOTS + 2 * i) as *const u16);
        if slot == 0xffff { continue; }
        let dst = (ob + slot as usize * 0x400) as *mut f32;
        for k in 0..FRAMES {
            let v = match pcm {
                Some(pc) => {
                    let at = (pos as usize + k) * 2;
                    if at + 1 < pc.data.len() {
                        let (l, r) = (pc.data[at] as f32, pc.data[at + 1] as f32);
                        (if ch == 1 { (l + r) * 0.5 } else if i & 1 == 0 { l } else { r }) / 32768.0
                    } else { 0.0 }
                }
                None => 0.0, // still decoding: silence, never the carrier
            };
            *dst.add(k) = v * hg;
        }
    }
    if let Some(pc) = pcm {
        if (pos as usize + FRAMES) * 2 >= pc.data.len() && !ENDED.swap(true, Ordering::SeqCst) {
            // the file is over: the show's next episode (the decode thread picks it)
            *WANT.lock().unwrap() = Some(u32::MAX);
            WAKE.notify_one();
        }
    }
}

fn publish(pcm: Pcm) {
    let new = Box::into_raw(Box::new(pcm)) as usize;
    POS.store(0, Ordering::SeqCst);
    TICK.store(u32::MAX, Ordering::SeqCst);
    let old = PCM.swap(new, Ordering::SeqCst);
    let mut g = OLD.lock().unwrap();
    // freed once no mixer tick can still be reading them (seconds later)
    g.retain(|&(p, t)| if t.elapsed().as_secs() >= 5 { unsafe { drop(Box::from_raw(p as *mut Pcm)); } false } else { true });
    if old != 0 { g.push((old, std::time::Instant::now())); }
}

fn next_after(key: u32) -> Option<u32> {
    let eps = EPS.get()?;
    let i = eps.iter().position(|e| e.key == key)?;
    eps.get(i + 1).filter(|n| n.show == eps[i].show).map(|n| n.key)
}

fn worker() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) { log(&format!("odaudio: Media Foundation: {e}")); return; }
    }
    loop {
        let want = {
            let mut g = WANT.lock().unwrap();
            loop {
                if crate::QUIT.load(Ordering::SeqCst) { return; }
                if let Some(w) = g.take() { break w; }
                g = WAKE.wait_timeout(g, std::time::Duration::from_millis(500)).unwrap().0;
            }
        };
        let key = if want == u32::MAX {
            let cur = ACTIVE.load(Ordering::SeqCst);
            match next_after(cur) {
                Some(n) => { ACTIVE.store(n, Ordering::SeqCst); ENDED.store(false, Ordering::SeqCst); n }
                None => { log("odaudio: last episode of the show ended"); ACTIVE.store(0, Ordering::SeqCst); continue; }
            }
        } else { want };
        let Some(e) = find(key) else { continue };
        let t = std::time::Instant::now();
        match unsafe { decode(&e.path) } {
            Ok(data) => {
                if ACTIVE.load(Ordering::SeqCst) != key { continue; } // something else was picked meanwhile
                let secs = data.len() as f64 / 2.0 / SR;
                publish(Pcm { key, data });
                log(&format!("odaudio: {} decoded ({secs:.0} s, {} ms)", e.path.display(), t.elapsed().as_millis()));
            }
            Err(err) => log(&format!("odaudio: cannot decode {}: {err}", e.path.display())),
        }
    }
}

/// The whole file as 48 kHz interleaved stereo i16 (linear resampling; a mono file on both sides).
unsafe fn decode(path: &std::path::Path) -> Result<Vec<i16>, String> {
    let e = |what: &'static str| move |x: windows::core::Error| format!("{what}: {x}");
    let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).map_err(e("open"))?;
    r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).map_err(e("select"))?;
    r.SetStreamSelection(audio, true).map_err(e("select"))?;
    let want = MFCreateMediaType().map_err(e("type"))?;
    want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(e("type"))?;
    want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).map_err(e("type"))?;
    r.SetCurrentMediaType(audio, None, &want).map_err(e("decoder"))?;
    let cur = r.GetCurrentMediaType(audio).map_err(e("type"))?;
    let rate = cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).map_err(e("rate"))?;
    let ch = cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).map_err(e("channels"))? as usize;
    if !(8000..=384_000).contains(&rate) || !(1..=8).contains(&ch) { return Err(format!("{ch} channels at {rate} Hz")); }
    let mut src: Vec<f32> = Vec::new(); // stereo at the file's rate
    loop {
        if crate::QUIT.load(Ordering::SeqCst) { return Err("stopped".into()); }
        let (mut flags, mut sample) = (0u32, None::<IMFSample>);
        r.ReadSample(audio, 0, None, Some(&mut flags), None, Some(&mut sample)).map_err(e("decode"))?;
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 { return Err(format!("decode: flags {flags:#x}")); }
        if let Some(s) = sample {
            let buf = s.ConvertToContiguousBuffer().map_err(e("buffer"))?;
            let (mut p, mut len, mut max) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
            buf.Lock(&mut p, Some(&mut max), Some(&mut len)).map_err(e("buffer"))?;
            if len <= max && !p.is_null() && p as usize % 4 == 0 {
                let d = std::slice::from_raw_parts(p as *const f32, len as usize / 4);
                for f in d.chunks_exact(ch) {
                    let (l, rr) = if ch == 1 { (f[0], f[0]) } else { (f[0], f[1]) };
                    src.push(if l.is_finite() { l } else { 0.0 }); src.push(if rr.is_finite() { rr } else { 0.0 });
                }
            }
            buf.Unlock().map_err(e("unlock"))?;
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 { break; }
    }
    Ok(resample(&src, rate as f64))
}

fn resample(src: &[f32], rate: f64) -> Vec<i16> {
    let n = src.len() / 2;
    if n == 0 { return Vec::new(); }
    let q = |x: f32| (x.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    if rate == SR { return src.iter().map(|&x| q(x)).collect(); }
    let out_n = (n as f64 * SR / rate) as usize;
    let step = rate / SR;
    let mut out = Vec::with_capacity(out_n * 2);
    for i in 0..out_n {
        let x = i as f64 * step;
        let j = (x as usize).min(n - 1);
        let k = (j + 1).min(n - 1);
        let t = (x - j as f64) as f32;
        for c in 0..2 { out.push(q(src[2 * j + c] * (1.0 - t) + src[2 * k + c] * t)); }
    }
    out
}

/// After odplay has its shows: the hooks, and the decode thread.
pub fn start(eps: Vec<(u32, u32, PathBuf, usize, usize)>) {
    if eps.is_empty() || EPS.set(eps.into_iter().map(|(key, play, path, show, ep)| Ep { key, play, path, show, ep }).collect()).is_err() { return; }
    let image = crate::image_base();
    unsafe {
        if let Err(e) = crate::inject::hook_only(image) { log(&format!("odaudio: no wave player hook: {e}")); return; }
        let Some(page) = crate::hook::near_page(image) else { log("odaudio: no free page near the image"); return; };
        let mut at = page;
        for (site, pro, f, orig) in [(FN_PLAY, &PRO_PLAY[..], play_hook as *const () as usize, &ORIG_PLAY),
                                     (FN_NOW, &PRO_NOW[..], now_hook as *const () as usize, &ORIG_NOW)] {
            if let Err(e) = crate::hook::detour(&mut at, image + site, pro, f, false, orig, &PATCHES) {
                log(&format!("odaudio: {e}")); crate::hook::undo_detours(&PATCHES); return;
            }
        }
        let fns: [usize; 7] = [spy::<0> as *const () as usize, spy::<1> as *const () as usize, spy::<2> as *const () as usize,
            spy::<3> as *const () as usize, spy::<4> as *const () as usize, spy::<5> as *const () as usize, spy::<6> as *const () as usize];
        for (i, &(name, _, _)) in SPIES.iter().enumerate() {
            if let Err(e) = crate::hook::detour(&mut at, image + name, spy_prologue(name), fns[i], false, &ORIG_SPY[i], &PATCHES) { log(&format!("odspy: {e}")); }
        }
    }
    std::thread::spawn(worker);
    log("odaudio: play and now-playing hooks in");
}

pub fn stats() -> String {
    format!("plays {} blocks {} carrier rewinds {} on {:#x}", PLAYS.load(Ordering::Relaxed), BLOCKS.load(Ordering::Relaxed),
        REWINDS.load(Ordering::Relaxed), ACTIVE.load(Ordering::Relaxed))
}

pub unsafe fn teardown() {
    ACTIVE.store(0, Ordering::SeqCst);
    if !PATCHES.lock().unwrap().is_empty() { crate::hook::undo_detours(&PATCHES); log(&format!("odaudio: hooks removed ({})", stats())); }
}

#[cfg(test)]
mod tests {
    #[test]
    fn resampling() {
        let src: Vec<f32> = (0..441 * 2).map(|i| if i % 2 == 0 { 0.5 } else { -0.5 }).collect();
        let out = super::resample(&src, 44100.0);
        assert_eq!(out.len(), 480 * 2);
        assert!(out.chunks(2).all(|c| c[0] == 16384 && c[1] == -16384));
        assert_eq!(super::resample(&[0.25, 0.25], 48000.0), vec![8192, 8192]);
    }
}
