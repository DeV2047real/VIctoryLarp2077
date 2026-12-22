//! Item 3: Spotify through the game's own audio (car speakers, distance, ducking, the game's radio volume).
//!
//! The PS5 VI-Patch method (ref/VI-Patch/src/radioinject/ri.c), found again on the Xbox build (2026-12-09):
//! - the wave player's GenerateFrame is slot 0 of its vtable (image+0x65f4e20 -> image+0x34eb0). Each mixer tick it
//!   decodes 256 frames per channel into the mixer's channel buffers: `[[image+0xa923120] + 0x28] + slot * 0x400`
//!   (256 f32), slots = u16 at wave player +0x08 (count u16 at +0x78, 0xffff = unused). It returns 0 when it produced
//!   nothing (early exits at 0x351bc).
//! - wave player +0x34 (u16) = the sound id of the station it plays for (station +0x8; our clone has its own, 0x23 on
//!   2026-12-09: no other station shares it).
//! - mixer tick: u32 at `[image+0xa924088] + 0x1548` (187.5/s = 48000 / 256).
//! Our hook runs the game's GenerateFrame, and for wave players of our station overwrites what it wrote with 256 frames
//! of Spotify from a ring (filled by the capture thread, beat.rs). All wave players of the station in one tick get the
//! same block (built once per tick). With nothing queued they get silence, never the carrier's song. Each wave player's
//! copy is raised by its song's headroom (+0xec, see WP_HEADROOM), which the game takes off again later.
//!
//! The carrier: our station needs a real music stream for the game to run wave players for it, so the music guard
//! (silence.rs) lets the clone's stream creates through while the hook is in (it plays a song we overwrite).
//!
//! Spotify's own output: muting it or setting its volume to 0 in the Windows mixer also silences the process-loopback
//! capture (the tap is after the per-app volume; measured 2026-12-09, tools/mute_probe). At 0.0001 (-80 dB) the capture
//! still carries the full signal in float (x 10000 gives the original level, no zeros), so while our station plays we
//! set Spotify's session volume to V_LOW and capture x 1/V_LOW. The original volume is saved to a file next to the DLL
//! until restored, so a crash leaves it to the next start to put back.
use crate::game::*;
use crate::log;
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows_sys::Win32::System::Memory::{VirtualProtect, PAGE_READWRITE};

pub const VT_WAVE_PLAYER: usize = 0x65f4e20;
pub const FN_GENERATE: usize = 0x34eb0;
pub const G_OUT: usize = 0xa923120;      // [g] + 0x28 = mixer channel buffers
pub const G_AUDIO: usize = 0xa924088;    // [g] + 0x1548 = mixer tick
pub(crate) const OUT_BUFS: usize = 0x28;
pub(crate) const AUDIO_TICK: usize = 0x1548;
pub(crate) const WP_SLOTS: usize = 0x08;
pub(crate) const WP_SOUND_ID: usize = 0x34;
pub(crate) const WP_CHANNELS: usize = 0x78;
pub(crate) const ST_SOUND_ID: usize = 0x08;
const AS_EFFECT: usize = 0x2c;           // station asset: stereo submix effect, 0xffffffff = none (139 of 141 stations)
pub(crate) const FRAMES: usize = 256;
/// Wave player +0xec (f32): the wave's headroom in dB, from its AWC channel header (s16 in 1/100 dB). The game plays a
/// wave at -headroom, after the wave player (measured 2026-12-10: radio songs reach the speakers at -8.22 dB - headroom
/// at 1 kHz, 9 identified songs within +-0.1 dB; the wave player's own output is the file's decode at 0.0 dB). Its music
/// is mastered so that file loudness - headroom = -14 LUFS (median of 1052 songs, 637 within +-0.25 dB). Our audio
/// inherits the carrier song's headroom, so each block we write is raised by it: Spotify, normalized to -14 LUFS, then
/// plays as loud as the game's own songs, whatever song carries it.
pub(crate) const WP_HEADROOM: usize = 0xec;
const HEADROOM_MAX: f32 = 24.0;          // dB; anything else read there = not a headroom, leave the block as it is

const SR: f64 = 48000.0;
const NFR: usize = 1 << 16;              // ring frames (1.37 s), stereo f32
const PREROLL: u32 = 2880;               // start (again) once 60 ms are queued
const HIGH: u32 = 14400;                 // more than 300 ms queued: drop back to PREROLL (only after a stall)
pub const V_LOW: f32 = 0.0001;           // Spotify's session volume while it plays through the game (-80 dB)
const HOLD: Duration = Duration::from_millis(700); // after lowering a playing Spotify: Windows ramps it, don't feed meanwhile
const HOLD_PAUSED: Duration = Duration::from_millis(150); // lowered while paused: nothing to ramp
const PEAK_MAX: f32 = 2.0;               // a compensated packet louder than this = the volume is not where we think
const OUT_LATENCY: f64 = 0.03;           // the game's mix -> speakers (guess), for the dance clock

/// The hook is in (vtable slot points at us).
static INSTALLED: AtomicBool = AtomicBool::new(false);
static IMAGE: AtomicUsize = AtomicUsize::new(0);
static SLOT: AtomicUsize = AtomicUsize::new(0);
/// Our station (the clone); its wave players get our audio (0 = none). Its sound id (+0x8) is read live: the game
/// gives the station one the first time it plays (0xffff until then, the value unused wave players carry too, so a
/// copy taken at start-up matched thousands of other wave players and never ours; 2026-12-10).
static CLONE: AtomicUsize = AtomicUsize::new(0);
/// The capture thread writes into the ring (our station is on, Spotify is lowered).
static FEED: AtomicBool = AtomicBool::new(false);
/// Capture gain: 1/V_LOW while Spotify is lowered, else 1 (f32 bits). beat.rs multiplies every sample by it.
static COMP: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// No feeding before this QPC time (f64 bits): the volume ramp after lowering.
static HOLD_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Output gain (f32 bits), vi_inject_gain.
static GAIN: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// [VIctoryLarp2077] How much louder than the game's stations ours plays (dB, f32 bits; vi_radio.toml `louder_db`).
static LOUDER_DB: AtomicU32 = AtomicU32::new(0);
pub const LOUDER_DB_DEFAULT: f32 = 4.0;
pub const LOUDER_DB_MAX: f32 = 12.0;
/// The limiter's gain at the end of the last block (f32 bits): see limit().
static LIMIT: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// No sample made louder goes over this: a song mastered to full scale is held there instead of clipped.
const CEILING: f32 = 0.97;
/// How much of its gain the limiter gives back in a block: 20 dB/s.
const RELEASE: f32 = 1.012_35;
/// A local file's loudness gain as applied now (dB, f32 bits), ramping to loud::target_db().
static NORM_DB: AtomicU32 = AtomicU32::new(0);
/// Headroom of the carrier song last written over (f32 bits, NaN = none yet), for the log.
static CARRIER_DB: AtomicU32 = AtomicU32::new(0x7fc0_0000);
static INFLIGHT: AtomicU32 = AtomicU32::new(0);

/// Interleaved stereo f32 bits. Relaxed atomics (plain moves on x86): if the capture ever laps a stalled reader,
/// that block is torn audio, never a data race.
static RING: [AtomicU32; NFR * 2] = [const { AtomicU32::new(0) }; NFR * 2];
static W: AtomicU32 = AtomicU32::new(0);     // frames written (capture thread)
static R: AtomicU32 = AtomicU32::new(0);     // frames played (mixer)
static PRIMED: AtomicBool = AtomicBool::new(false);
static QUEUED: AtomicU32 = AtomicU32::new(0); // frames queued at the last block
static QAVG: AtomicU32 = AtomicU32::new(0);   // its average (f32 bits; ~1 s), for the dance delay

struct Blocks(UnsafeCell<[[f32; FRAMES * 3]; 2]>); // per tick parity: L, R, mono
unsafe impl Sync for Blocks {}
static BLK: Blocks = Blocks(UnsafeCell::new([[0.0; FRAMES * 3]; 2]));
static SILENT: [f32; FRAMES * 3] = [0.0; FRAMES * 3];
static CLOCK: AtomicU32 = AtomicU32::new(u32::MAX); // tick being built / built
static READY: AtomicU32 = AtomicU32::new(u32::MAX); // tick whose block is complete

pub static CALLS: AtomicU64 = AtomicU64::new(0);
pub static HITS: AtomicU64 = AtomicU64::new(0);
pub static BLOCKS: AtomicU64 = AtomicU64::new(0);
pub static UNDERRUNS: AtomicU64 = AtomicU64::new(0);
pub static SKIPS: AtomicU64 = AtomicU64::new(0);
pub static SPINS_LOST: AtomicU64 = AtomicU64::new(0);
pub static GATED: AtomicU64 = AtomicU64::new(0);
/// While we feed: packets Windows marked as a glitch in Spotify's own output (its audio came late: what we pass on has
/// a gap or a click, though our queue never runs dry), and silent packets (also a paused song).
pub static SRC_GLITCHES: AtomicU64 = AtomicU64::new(0);
pub static SRC_SILENT: AtomicU64 = AtomicU64::new(0);
static BOOSTED: AtomicBool = AtomicBool::new(false);

/// Capture thread: what Windows said of one packet of Spotify's output.
pub fn note_source(silent: bool, glitch: bool) {
    if !FEED.load(Ordering::Relaxed) { return; }
    if silent { SRC_SILENT.fetch_add(1, Ordering::Relaxed); }
    if glitch { SRC_GLITCHES.fetch_add(1, Ordering::Relaxed); }
}

/// While our station plays, Spotify's processes run above normal priority, so that a busy game (all cores at work
/// while driving) does not make its audio late; back to normal when it stops. Only a class it has now is changed.
fn spotify_priority(up: bool) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::*;
    if BOOSTED.swap(up, Ordering::SeqCst) == up { return; }
    let (from, to) = if up { (NORMAL_PRIORITY_CLASS, ABOVE_NORMAL_PRIORITY_CLASS) } else { (ABOVE_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS) };
    let mut changed = 0;
    for pid in spotify_pids() {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION, 0, pid);
            if h.is_null() { continue; }
            if GetPriorityClass(h) == from && SetPriorityClass(h, to) != 0 { changed += 1; }
            CloseHandle(h);
        }
    }
    log(&format!("inject: Spotify priority {} ({changed} processes)", if up { "above normal" } else { "normal again" }));
}

#[inline] fn f(bits: &AtomicU32) -> f32 { f32::from_bits(bits.load(Ordering::Relaxed)) }

/// `louder_db` of vi_radio.toml: 0 (as loud as the game's stations) to LOUDER_DB_MAX.
pub fn set_louder(db: f32) {
    let db = if db.is_finite() { db.clamp(0.0, LOUDER_DB_MAX) } else { LOUDER_DB_DEFAULT };
    LOUDER_DB.store(db.to_bits(), Ordering::Relaxed);
    log(&format!("inject: our station plays {db:.1} dB louder than the game's"));
}

/// The limiter's gain at a block's start and end, from the last block's end, this block's highest sample and the next
/// one's (both at the wanted gain). Going down it is there before the peak is, as the next block is looked at first;
/// in between it is a straight line, so nothing is bent as a clipper would.
fn limit(last: f32, here: f32, next: f32) -> (f32, f32) {
    let need = |peak: f32| if peak > CEILING { CEILING / peak } else { 1.0 };
    let from = last.min(need(here));
    (from, (from * RELEASE).min(need(here)).min(need(next)))
}

/// The highest sample of the block that starts at ring frame `r`.
fn peak(r: u32) -> f32 {
    let mut top = 0f32;
    for k in 0..FRAMES {
        let at = ((r as usize + k) & (NFR - 1)) * 2;
        top = top.max(f(&RING[at]).abs()).max(f(&RING[at + 1]).abs());
    }
    top
}

pub fn installed() -> bool { INSTALLED.load(Ordering::SeqCst) }
pub fn feeding() -> bool { FEED.load(Ordering::Relaxed) }

/// Multiply captured samples by this (1/V_LOW while Spotify is lowered).
pub fn capture_gain() -> f32 { f(&COMP) }

/// Our station's sound id as the game has it now (0xffff = none yet; 0x10000 = hook not in).
pub fn sound_id() -> u32 {
    let clone = CLONE.load(Ordering::Relaxed);
    if clone == 0 { 0x10000 } else { unsafe { core::ptr::read_unaligned((clone + ST_SOUND_ID) as *const u16) as u32 } }
}

/// Headroom (dB) of the carrier song our audio last went out on; NaN before the first block.
pub fn carrier_db() -> f32 { f(&CARRIER_DB) }

/// Extra delay of what the player hears vs the capture clock while our audio goes through the game (s).
pub fn delay_s() -> f64 {
    if !FEED.load(Ordering::Relaxed) || !PRIMED.load(Ordering::Relaxed) { return 0.0; }
    f(&QAVG) as f64 / SR + OUT_LATENCY
}

/// Capture thread: one packet, interleaved stereo f32 as captured (None = silent packet of `frames`).
pub fn push(data: Option<&[f32]>, frames: usize, now: f64) {
    if !FEED.load(Ordering::Relaxed) || frames == 0 { return; }
    if now < f64::from_bits(HOLD_UNTIL.load(Ordering::Relaxed)) { return; }
    let comp = f(&COMP);
    if let Some(d) = data {
        let peak = d.iter().fold(0f32, |m, x| m.max(x.abs())) * comp;
        if peak > PEAK_MAX {
            // the volume is ramping (or someone raised Spotify): this would be painfully loud; hold a bit
            GATED.fetch_add(1, Ordering::Relaxed);
            HOLD_UNTIL.store((now + 0.3).to_bits(), Ordering::Relaxed);
            return;
        }
    }
    crate::loud::measure(data, frames, comp);
    let mut w = W.load(Ordering::Relaxed);
    for i in 0..frames {
        let at = (w as usize & (NFR - 1)) * 2;
        let (l, r) = match data { Some(d) => (d[2 * i] * comp, d[2 * i + 1] * comp), None => (0.0, 0.0) };
        RING[at].store(l.to_bits(), Ordering::Relaxed);
        RING[at + 1].store(r.to_bits(), Ordering::Relaxed);
        w = w.wrapping_add(1);
    }
    W.store(w, Ordering::Release);
}

/// Build the 256-frame block for one tick from the ring (or silence).
unsafe fn build(blk: &mut [f32; FRAMES * 3]) {
    let w = W.load(Ordering::Acquire);
    let mut r = R.load(Ordering::Relaxed);
    let mut avail = w.wrapping_sub(r);
    let mut ok = false;
    if !FEED.load(Ordering::Relaxed) || avail > NFR as u32 {
        r = w; PRIMED.store(false, Ordering::Relaxed);
    } else {
        if avail > HIGH { r = w.wrapping_sub(PREROLL); avail = PREROLL; SKIPS.fetch_add(1, Ordering::Relaxed); }
        if !PRIMED.load(Ordering::Relaxed) && avail >= PREROLL { PRIMED.store(true, Ordering::Relaxed); }
        if PRIMED.load(Ordering::Relaxed) {
            if avail >= FRAMES as u32 { ok = true; } else { PRIMED.store(false, Ordering::Relaxed); UNDERRUNS.fetch_add(1, Ordering::Relaxed); }
        }
    }
    let want = crate::loud::target_db();
    if ok {
        // a local file's loudness gain (loud.rs): ramped, across the block sample by sample
        let cur = f(&NORM_DB);
        let step = crate::loud::RAMP_DB_PER_S * FRAMES as f32 / SR as f32;
        let next = if want > cur { (cur + step).min(want) } else { (cur - step).max(want) };
        NORM_DB.store(next.to_bits(), Ordering::Relaxed);
        let louder = f(&LOUDER_DB);
        let g = f(&GAIN) * 10f32.powf(louder / 20.0);
        let g0 = g * 10f32.powf(cur / 20.0);
        let g1 = g * 10f32.powf(next / 20.0);
        let dg = (g1 - g0) / FRAMES as f32;
        // made louder: held under full scale (at 0 dB our audio is left exactly as it was)
        let (l0, l1) = if louder > 0.0 {
            let top = g0.max(g1);
            let here = peak(r) * top;
            let ahead = if avail >= 2 * FRAMES as u32 { peak(r.wrapping_add(FRAMES as u32)) * top } else { here };
            limit(f(&LIMIT), here, ahead)
        } else { (1.0, 1.0) };
        LIMIT.store(l1.to_bits(), Ordering::Relaxed);
        let dl = (l1 - l0) / FRAMES as f32;
        for k in 0..FRAMES {
            let gk = (g0 + dg * k as f32) * (l0 + dl * k as f32);
            let at = ((r as usize + k) & (NFR - 1)) * 2;
            let (l, rr) = (f32::from_bits(RING[at].load(Ordering::Relaxed)) * gk, f32::from_bits(RING[at + 1].load(Ordering::Relaxed)) * gk);
            blk[k] = l; blk[FRAMES + k] = rr; blk[2 * FRAMES + k] = (l + rr) * 0.5;
        }
        r = r.wrapping_add(FRAMES as u32);
        BLOCKS.fetch_add(1, Ordering::Relaxed);
    } else {
        blk.fill(0.0);
        NORM_DB.store(want.to_bits(), Ordering::Relaxed); // nothing playing: no ramp to hear
        LIMIT.store(1f32.to_bits(), Ordering::Relaxed);
    }
    R.store(r, Ordering::Relaxed);
    let q = w.wrapping_sub(r).min(NFR as u32);
    QUEUED.store(q, Ordering::Relaxed);
    let a = f(&QAVG);
    QAVG.store((a + (q as f32 - a) * 0.005).to_bits(), Ordering::Relaxed);
}

unsafe fn replace(wp: usize) {
    let clone = CLONE.load(Ordering::Relaxed);
    if clone == 0 { return; }
    let target = core::ptr::read_unaligned((clone + ST_SOUND_ID) as *const u16);
    if target == 0xffff || core::ptr::read_unaligned((wp + WP_SOUND_ID) as *const u16) != target { return; }
    let image = IMAGE.load(Ordering::Relaxed);
    let g = rq(image + G_OUT); if g == 0 { return; }
    let ob = rq(g + OUT_BUFS); if ob == 0 { return; }
    let a = rq(image + G_AUDIO); if a == 0 { return; }
    let tick = rd(a + AUDIO_TICK);
    HITS.fetch_add(1, Ordering::Relaxed);
    let cell = BLK.0.get();
    let par = (tick & 1) as usize;
    let old = CLOCK.load(Ordering::Acquire);
    let mut lost = false;
    if old != tick && CLOCK.compare_exchange(old, tick, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        build(&mut (*cell)[par]);
        READY.store(tick, Ordering::Release);
    } else {
        // another wave player of the station builds this tick's block: wait for it (microseconds); if that takes too
        // long this wave player gets silence (the shared block is the builder's: never written here)
        let mut n = 0;
        while READY.load(Ordering::Acquire) != tick {
            n += 1;
            if n > 20000 { SPINS_LOST.fetch_add(1, Ordering::Relaxed); lost = true; break; }
            std::hint::spin_loop();
        }
    }
    let blk: &[f32; FRAMES * 3] = if lost { &SILENT } else { &(*cell)[par] };
    // the game will play this wave player at -headroom: raise our block by it (per wave player: two of the station's
    // can overlap at a song change, each with its own song's headroom)
    let h = core::ptr::read_unaligned((wp + WP_HEADROOM) as *const f32);
    let hg = if h.is_finite() && h.abs() <= HEADROOM_MAX {
        CARRIER_DB.store(h.to_bits(), Ordering::Relaxed);
        10f32.powf(h / 20.0)
    } else { 1.0 };
    // and by the volume turned on the radio wheel (volume.rs)
    let hg = hg * crate::volume::gain();
    let ch = (core::ptr::read_unaligned((wp + WP_CHANNELS) as *const u16) as usize).min(8);
    for i in 0..ch {
        let slot = core::ptr::read_unaligned((wp + WP_SLOTS + 2 * i) as *const u16);
        if slot == 0xffff { continue; }
        let src = if ch == 1 { &blk[2 * FRAMES..3 * FRAMES] } else { &blk[(i & 1) * FRAMES..(i & 1) * FRAMES + FRAMES] };
        let dst = (ob + slot as usize * 0x400) as *mut f32;
        for (k, v) in src.iter().enumerate() { *dst.add(k) = v * hg; }
    }
}

/// Slot 0 of the wave player vtable. rax of the game's function is passed through as it is.
unsafe extern "system" fn generate_hook(wp: usize) -> usize {
    INFLIGHT.fetch_add(1, Ordering::SeqCst);
    let orig: unsafe extern "system" fn(usize) -> usize = std::mem::transmute(IMAGE.load(Ordering::Relaxed) + FN_GENERATE);
    let r = orig(wp);
    CALLS.fetch_add(1, Ordering::Relaxed);
    if r & 0xff != 0 {
        replace(wp);
        od_audio(wp);
        #[cfg(feature = "dev")] crate::rec::on_block(IMAGE.load(Ordering::Relaxed), wp);
    }
    INFLIGHT.fetch_sub(1, Ordering::SeqCst);
    r
}

/// Our ON DEMAND episodes (odaudio.rs): the mixer's buffers and tick, as `replace` reads them.
unsafe fn od_audio(wp: usize) {
    let image = IMAGE.load(Ordering::Relaxed);
    let g = rq(image + G_OUT); if g == 0 { return; }
    let ob = rq(g + OUT_BUFS); if ob == 0 { return; }
    let a = rq(image + G_AUDIO); if a == 0 { return; }
    crate::odaudio::audio(wp, ob, rd(a + AUDIO_TICK));
}

/// The GenerateFrame hook without our station (ON DEMAND playback only); `install` adds the station later.
pub unsafe fn hook_only(image: usize) -> Result<(), String> {
    if INSTALLED.load(Ordering::SeqCst) { return Ok(()); }
    let slot = image + VT_WAVE_PLAYER;
    let cur = rq(slot);
    if cur != image + FN_GENERATE {
        return Err(format!("wave player vtable slot 0 reads image+{:#x} (want image+{FN_GENERATE:#x})", cur.wrapping_sub(image)));
    }
    IMAGE.store(image, Ordering::SeqCst);
    SLOT.store(slot, Ordering::SeqCst);
    if !write_slot(slot, generate_hook as *const () as usize) { return Err("VirtualProtect on the vtable failed".into()); }
    INSTALLED.store(true, Ordering::SeqCst);
    log("inject: wave player hook in (ON DEMAND playback only)");
    Ok(())
}

unsafe fn write_slot(slot: usize, v: usize) -> bool {
    let mut old = 0u32;
    if VirtualProtect(slot as *const _, 8, PAGE_READWRITE, &mut old) == 0 { return false; }
    core::ptr::write_volatile(slot as *mut usize, v);
    let mut tmp = 0u32;
    VirtualProtect(slot as *const _, 8, old, &mut tmp);
    true
}

pub unsafe fn install(image: usize, clone: usize) -> Result<(), String> {
    if INSTALLED.load(Ordering::SeqCst) && CLONE.load(Ordering::SeqCst) != 0 { return Ok(()); }
    if clone == 0 { return Err("no clone".into()); }
    let slot = image + VT_WAVE_PLAYER;
    let cur = rq(slot);
    if cur != image + FN_GENERATE {
        return Err(format!("wave player vtable slot 0 reads image+{:#x} (want image+{FN_GENERATE:#x}): other game build or another hook; not installed",
            cur.wrapping_sub(image)));
    }
    let sid = rd(clone + ST_SOUND_ID) & 0xffff;
    // the clone's asset must name no submix effect (VI-Patch: the known effect plays the left channel on both sides);
    // setup.rs zeroes the asset's +0x18..+0x40, and 0 is not "none"
    let asset = rq(clone + ST_ASSET);
    if asset != 0 && rd(asset + AS_EFFECT) != 0xffff_ffff {
        log(&format!("inject: clone asset effect {:#x} -> none", rd(asset + AS_EFFECT)));
        core::ptr::write_unaligned((asset + AS_EFFECT) as *mut u32, 0xffff_ffff);
    }
    IMAGE.store(image, Ordering::SeqCst);
    SLOT.store(slot, Ordering::SeqCst);
    CLONE.store(clone, Ordering::SeqCst);
    if !INSTALLED.load(Ordering::SeqCst) && !write_slot(slot, generate_hook as *const () as usize) { return Err("VirtualProtect on the vtable failed".into()); }
    INSTALLED.store(true, Ordering::SeqCst);
    // the carrier: let our station's music stream be created (we overwrite everything it plays)
    crate::silence::set_pass(true);
    let when = if sid == 0xffff { " (none yet: the game gives one when the station first plays)" } else { "" };
    log(&format!("inject: wave player hook in (vtable image+{VT_WAVE_PLAYER:#x}), station sound id {sid:#x}{when}, guard passes the clone's streams"));
    Ok(())
}

/// DLL detach: guard blocks again, vtable slot back, wait for calls still in our code.
pub unsafe fn teardown() {
    if !INSTALLED.swap(false, Ordering::SeqCst) { return; }
    FEED.store(false, Ordering::SeqCst);
    crate::silence::set_pass(false);
    let image = IMAGE.load(Ordering::SeqCst);
    write_slot(SLOT.load(Ordering::SeqCst), image + FN_GENERATE);
    CLONE.store(0, Ordering::SeqCst);
    let t0 = Instant::now();
    while INFLIGHT.load(Ordering::SeqCst) != 0 && t0.elapsed() < Duration::from_millis(500) { std::thread::sleep(Duration::from_millis(1)); }
    std::thread::sleep(Duration::from_millis(20)); // a call that read the slot just before the write
    log(&format!("inject: hook removed (calls {}, hits {}, blocks {}, underruns {}, skips {})", CALLS.load(Ordering::Relaxed),
        HITS.load(Ordering::Relaxed), BLOCKS.load(Ordering::Relaxed), UNDERRUNS.load(Ordering::Relaxed), SKIPS.load(Ordering::Relaxed)));
}

/// inject.py call vi_inject_gain <hex>: output gain in 1/1000 (0x3e8 = 1.0).
#[no_mangle]
pub unsafe extern "system" fn vi_inject_gain(p: *const u64) -> u32 {
    if p.is_null() { return 1; }
    let g = (*p as f32 / 1000.0).clamp(0.0, 8.0);
    GAIN.store(g.to_bits(), Ordering::SeqCst);
    log(&format!("inject: gain {g:.3}"));
    0
}

pub fn stats() -> String {
    format!("calls {} hits {} blocks {} underruns {} skips {} lost {} gated {} queued {:.0} ms local-file gain {:+.1} dB; Spotify's output: glitches {} silent {}",
        CALLS.load(Ordering::Relaxed), HITS.load(Ordering::Relaxed), BLOCKS.load(Ordering::Relaxed), UNDERRUNS.load(Ordering::Relaxed),
        SKIPS.load(Ordering::Relaxed), SPINS_LOST.load(Ordering::Relaxed), GATED.load(Ordering::Relaxed),
        QUEUED.load(Ordering::Relaxed) as f64 * 1000.0 / SR, f(&NORM_DB),
        SRC_GLITCHES.load(Ordering::Relaxed), SRC_SILENT.load(Ordering::Relaxed))
}

// ---- Spotify's own output (runs on the link thread; COM initialized there) ----

fn vol_file() -> std::path::PathBuf { crate::our_dir().join("vi_radio_spotify_volume.txt") }

pub(crate) fn spotify_pids() -> Vec<u32> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap as isize == -1 { return out; }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case("Spotify.exe") { out.push(e.th32ProcessID); }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

/// Every audio session of a Spotify process on every active output device.
unsafe fn spotify_sessions() -> Vec<ISimpleAudioVolume> {
    let pids = spotify_pids();
    let mut out = Vec::new();
    if pids.is_empty() { return out; }
    let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return out };
    let Ok(col) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return out };
    for i in 0..col.GetCount().unwrap_or(0) {
        let Ok(dev) = col.Item(i) else { continue };
        let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
        let Ok(se) = mgr.GetSessionEnumerator() else { continue };
        for j in 0..se.GetCount().unwrap_or(0) {
            let Ok(c) = se.GetSession(j) else { continue };
            let Ok(c2) = c.cast::<IAudioSessionControl2>() else { continue };
            if !pids.contains(&c2.GetProcessId().unwrap_or(0)) { continue; }
            if let Ok(v) = c.cast::<ISimpleAudioVolume>() { out.push(v); }
        }
    }
    out
}

/// Spotify's volume while it plays through the game. Owned by the link thread.
pub struct SpotifyVolume {
    /// the volume (and Spotify's own mute) to put back, saved when we first lowered it; None = we have not lowered it
    saved: Option<(f32, bool)>,
    restore_due: Option<Instant>,
    last_check: Option<Instant>,
}

impl SpotifyVolume {
    /// Start of the link thread: a volume left low by a crash is put back.
    pub fn new() -> Self {
        let mut s = SpotifyVolume { saved: None, restore_due: None, last_check: None };
        let lock = FileLock::take();
        // no lock: an older guard is restoring right now; the file stays its job
        if let (Some(_), Ok(t)) = (&lock, std::fs::read_to_string(vol_file())) {
            let (v, m) = parse_saved(&t);
            s.saved = Some((v, m));
            log(&format!("inject: Spotify volume was left lowered (crash?); putting back {v:.2}"));
            // take the file over: an older guard still waiting for Spotify then leaves it alone. Our guard first, so
            // a crash in between still has one (the old guard until the write, ours after it)
            spawn_guard();
            let _ = std::fs::write(vol_file(), saved_line(v, m));
        }
        drop(lock);
        if s.saved.is_some() { s.restore_now(); }
        s
    }

    /// Called every link tick: `on` = our station plays and the hook is in; `grace` = the player just left it and
    /// Spotify keeps playing (link.rs GRACE): stay lowered and keep the ring filled, so coming back is instant;
    /// `playing` = Spotify was playing at the last look (decides how long the volume ramp is waited out).
    pub fn tick(&mut self, on: bool, grace: bool, playing: bool) {
        if on {
            self.restore_due = None;
            // (re)lower every 2 s at most: Spotify makes its session when it starts playing, and a user may raise it
            if self.last_check.map(|t| t.elapsed() < Duration::from_secs(2)).unwrap_or(false) && FEED.load(Ordering::Relaxed) { return; }
            self.last_check = Some(Instant::now());
            unsafe { self.lower(playing); }
        } else if grace && self.saved.is_some() {
            self.restore_due = None; // nothing to do: no wave player of ours runs, the ring just keeps the latest audio
        } else {
            if FEED.swap(false, Ordering::SeqCst) { log("inject: feeding off"); }
            if self.saved.is_some() {
                // after the link paused Spotify, so its full-volume tail is not heard
                let due = *self.restore_due.get_or_insert_with(|| Instant::now() + Duration::from_millis(600));
                if Instant::now() >= due { self.restore_now(); }
            }
        }
    }

    unsafe fn lower(&mut self, playing: bool) {
        let sess = spotify_sessions();
        if sess.is_empty() { return; }
        let mut changed = false;
        for v in &sess {
            let Ok(cur) = v.GetMasterVolume() else { continue };
            // muted (in the volume mixer) silences the capture too: unmute while we play, mute again after
            let Ok(muted) = v.GetMute().map(|b| b.as_bool()) else { continue };
            if cur > V_LOW * 1.5 || muted {
                if self.saved.is_none() {
                    // never lower without the recovery file: no lock now, try again at the next tick
                    let Some(_lock) = FileLock::take() else { return };
                    let keep = cur;
                    // no file = nothing could put the volume back after the game exits: then do not lower at all
                    if let Err(e) = std::fs::write(vol_file(), saved_line(keep, muted)) {
                        if !WRITE_WARNED.swap(true, Ordering::Relaxed) { log(&format!("inject: cannot write the volume file ({e}); Spotify is not lowered")); }
                        return;
                    }
                    self.saved = Some((keep, muted));
                    spawn_guard();
                }
            }
            if cur > V_LOW * 1.5 || muted {
                if v.SetMasterVolume(V_LOW, std::ptr::null()).is_err() { continue; }
                changed = true;
            }
            if muted && v.SetMute(false, std::ptr::null()).is_ok() { changed = true; }
        }
        if changed {
            let hold = if playing { HOLD } else { HOLD_PAUSED };
            HOLD_UNTIL.store((crate::beat::now_s() + hold.as_secs_f64()).to_bits(), Ordering::SeqCst);
            log(&format!("inject: Spotify lowered to {V_LOW} (was {:.2}); its audio goes through the game", self.saved.map_or(1.0, |s| s.0)));
        }
        COMP.store((1.0 / V_LOW).to_bits(), Ordering::SeqCst);
        if !FEED.swap(true, Ordering::SeqCst) { log("inject: feeding on"); crate::volume::station_started(); }
        spotify_priority(true);
    }

    fn restore_now(&mut self) {
        FEED.store(false, Ordering::SeqCst);
        spotify_priority(false);
        COMP.store(1f32.to_bits(), Ordering::SeqCst);
        let (v, muted) = self.saved.unwrap_or((1.0, false));
        let sess = unsafe { spotify_sessions() };
        let lock = FileLock::take();
        // Spotify closed (or no session yet): Windows keeps the low volume for it. Or a call failed, or no lock. Either
        // way: keep the file and try again in 5 s
        if lock.is_none() || sess.is_empty() || !unsafe { put_back(&sess, v, muted) } {
            self.restore_due = Some(Instant::now() + Duration::from_secs(5));
            return;
        }
        self.saved = None;
        let _ = std::fs::remove_file(vol_file());
        drop(lock);
        self.restore_due = None;
        log(&format!("inject: Spotify volume back to {v:.2}{} ({} sessions)", if muted { ", muted" } else { "" }, sess.len()));
    }

    /// Link thread exit (unload): put the volume back now.
    pub fn shutdown(&mut self) {
        FEED.store(false, Ordering::SeqCst);
        spotify_priority(false);
        if self.saved.is_some() { self.restore_now(); }
    }
}

impl Drop for SpotifyVolume {
    /// A panic in the link thread (lib.rs log_panics) unwinds past link.rs's shutdown(): put the volume back here, or
    /// Spotify stays at -80 dB until the game exits and the exit guard does it. COM is still up on the thread then.
    /// A failed put-back (Spotify between sessions, an audio device change, the file lock busy) is normally tried
    /// again by the next link tick; none comes now, so it is tried here a few more times first.
    fn drop(&mut self) {
        if !std::thread::panicking() { return; }
        self.shutdown();
        for _ in 0..4 {
            if self.saved.is_none() { return; }
            std::thread::sleep(Duration::from_secs(1));
            self.restore_now();
        }
        if self.saved.is_some() { log("inject: Spotify volume not put back; the exit guard does it when the game exits"); }
    }
}

/// A named mutex shared by the game and every guard, held around each read, write and delete of the volume file
/// (and a guard's restore), so no one sees a half-written file or restores between another's check and write.
/// None after 3 s or on an error: the caller skips the file step and tries again later (a timeout is no ownership).
struct FileLock(windows_sys::Win32::Foundation::HANDLE);
impl FileLock {
    fn take() -> Option<FileLock> {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let name: Vec<u16> = "Local\\vi_radio_volume_file".encode_utf16().chain(Some(0)).collect();
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if h.is_null() { return None; }
            match WaitForSingleObject(h, 3000) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Some(FileLock(h)),
                _ => { CloseHandle(h); None }
            }
        }
    }
}
impl Drop for FileLock {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::System::Threading::ReleaseMutex(self.0); windows_sys::Win32::Foundation::CloseHandle(self.0); }
    }
}

/// The volume file: "<volume>[ muted] pid=<game pid>" ("muted": Spotify was muted in the volume mixer before we
/// unmuted it; pid: the game that owns the file, so the guard of an older game leaves a newer game's file alone).
/// Files without a pid (older builds) are read too.
fn saved_line(v: f32, muted: bool) -> String {
    format!("{v}{} pid={}", if muted { " muted" } else { "" }, std::process::id())
}
fn saved_owner(t: &str) -> Option<u32> {
    t.split_whitespace().find_map(|x| x.strip_prefix("pid=")).and_then(|x| x.parse().ok())
}
fn parse_saved(t: &str) -> (f32, bool) {
    let mut it = t.split_whitespace();
    let v = it.next().and_then(|x| x.parse::<f32>().ok()).filter(|v| *v >= 0.0 && *v <= 1.0).unwrap_or(1.0);
    (v, it.next() == Some("muted"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks of a song at the station's gain, through the limiter as build() runs it.
    fn played(song: &[f32], gain: f32) -> Vec<f32> {
        let top = |b: &[f32]| b.iter().fold(0f32, |m, x| m.max(x.abs())) * gain;
        let blocks: Vec<&[f32]> = song.chunks_exact(FRAMES).collect();
        let (mut last, mut out) = (1.0, Vec::new());
        for (i, b) in blocks.iter().enumerate() {
            let (l0, l1) = limit(last, top(b), blocks.get(i + 1).map_or(top(b), |n| top(n)));
            for (k, x) in b.iter().enumerate() { out.push(x * gain * (l0 + (l1 - l0) * k as f32 / FRAMES as f32)); }
            last = l1;
        }
        out
    }

    #[test]
    fn louder_never_clips_and_leaves_what_fits_alone() {
        let gain = 10f32.powf(LOUDER_DB_DEFAULT / 20.0);
        let tone = |level: f32, n: usize| (0..n).map(|i| level * (i as f32 * 0.13).sin()).collect::<Vec<_>>();
        // Room enough: exactly the gain.
        let quiet = tone(0.5, FRAMES * 40);
        assert!(played(&quiet, gain).iter().zip(&quiet).all(|(o, i)| (o - i * gain).abs() < 1e-6));
        // Full scale all at once in the middle: never over the ceiling, no jump bigger than the song's own, and the
        // gain is back within a second of the loud part's end.
        let mut song = quiet.clone();
        song.extend(tone(1.0, FRAMES * 40));
        song.extend(tone(0.5, FRAMES * 190));
        let out = played(&song, gain);
        assert!(out.iter().all(|x| x.abs() <= CEILING + 1e-4));
        let (o, i) = (&out[FRAMES * 269..], &song[FRAMES * 269..]);
        assert!(o.iter().zip(i).all(|(o, i)| (o - i * gain).abs() < 1e-3));
    }


    #[test]
    fn saved_volume_legacy_and_muted() {
        assert_eq!(parse_saved("0.42\r\n"), (0.42, false));
        assert_eq!(parse_saved("0.00016"), (0.00016, false));
        assert_eq!(parse_saved("0 muted"), (0.0, true));
        assert_eq!(parse_saved("0.0001 muted"), (0.0001, true));
        assert_eq!(parse_saved("0.42 muted"), (0.42, true));
        for invalid in ["NaN", "inf", "-0.1", "1.1", ""] {
            assert_eq!(parse_saved(invalid), (1.0, false));
        }
        assert_eq!(parse_saved("0.42 pid=1234"), (0.42, false));
        assert_eq!(parse_saved("0 muted pid=1234\r\n"), (0.0, true));
        assert_eq!(saved_owner("0 muted pid=1234\r\n"), Some(1234));
        assert_eq!(saved_owner("0.42 pid=77"), Some(77));
        assert_eq!(saved_owner("0.42 muted"), None);
        assert_eq!(saved_owner("0.42 pid=x"), None);
    }
}

/// Put Spotify's sessions back: volume `v` on those still at our low level, and the mute it had. False if a call
/// failed (then the caller keeps the volume file and tries again).
unsafe fn put_back(sess: &[ISimpleAudioVolume], v: f32, muted: bool) -> bool {
    let mut ok = true;
    for s in sess {
        if muted && s.SetMute(true, std::ptr::null()).is_err() { ok = false; continue; }
        match s.GetMasterVolume() {
            Ok(cur) => { if cur <= V_LOW * 1.5 && s.SetMasterVolume(v, std::ptr::null()).is_err() { ok = false; } }
            Err(_) => { ok = false; }
        }
    }
    ok
}

// ---- the exit guard: Spotify's volume back after the game exits ----
//
// A normal game exit ends our threads without running any of our code (ExitProcess), and Windows keeps the per-app
// volume, so Spotify would stay at -80 dB until the next game start. The first time we lower it we start
// `rundll32 <this dll>,vi_guard <game pid>`: it waits for the game process to end and, if the volume file is still
// there (we never put it back), restores it. One guard per game process (named mutex).

static WRITE_WARNED: AtomicBool = AtomicBool::new(false);
static GUARD_SPAWNED: AtomicBool = AtomicBool::new(false);

fn spawn_guard() {
    if GUARD_SPAWNED.swap(true, Ordering::SeqCst) { return; }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let dll = crate::our_path();
    let rundll = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32").join("rundll32.exe");
    let args = format!("\"{}\",vi_guard {}", dll.display(), std::process::id());
    let spawn = |flags: u32| std::process::Command::new(&rundll).raw_arg(&args).creation_flags(flags)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    // out of the game's job object if it has one (a kill-on-close job would end the guard with the game)
    match spawn(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| spawn(CREATE_NO_WINDOW)) {
        Ok(c) => log(&format!("inject: exit guard started (pid {})", c.id())),
        Err(e) => { log(&format!("inject: exit guard could not start: {e}")); GUARD_SPAWNED.store(false, Ordering::SeqCst); }
    }
}

/// rundll32 entry (runs in the guard process, not in the game): wait for the game, then put Spotify's volume back.
#[no_mangle]
pub unsafe extern "system" fn vi_guard(_hwnd: usize, _hinst: usize, cmd: *const u8, _show: i32) {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_INVALID_PARAMETER};
    use windows_sys::Win32::System::Threading::{CreateMutexW, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};
    if cmd.is_null() { return; }
    let line = std::ffi::CStr::from_ptr(cmd as *const std::ffi::c_char).to_string_lossy().into_owned();
    let Ok(pid) = line.trim().parse::<u32>() else { return };
    let name: Vec<u16> = format!("Local\\vi_radio_guard_{pid}").encode_utf16().chain(Some(0)).collect();
    let m = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
    if m.is_null() || GetLastError() == ERROR_ALREADY_EXISTS { return; }
    let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
    if h.is_null() {
        // the game already ended before we got here (it crashed right after starting us): restore now
        if GetLastError() != ERROR_INVALID_PARAMETER { CloseHandle(m); return; }
    } else {
        WaitForSingleObject(h, INFINITE);
        CloseHandle(h);
    }
    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    // Spotify may be closed right now: keep trying for a while (it gets its session back when it plays again)
    for _ in 0..2400 {
        let done = match FileLock::take() {
            None => false, // busy: try again after the sleep
            Some(_lock) => match std::fs::read_to_string(vol_file()) {
                Err(_) => true,
                // a newer game took the file over (it lowered Spotify itself, or adopted this one): its guard handles it
                Ok(t) if saved_owner(&t).is_some_and(|o| o != pid) => {
                    log(&format!("guard: game {pid} exited; the volume file belongs to another game now"));
                    true
                }
                Ok(t) => {
                    let (v, muted) = parse_saved(&t);
                    let sess = spotify_sessions();
                    let ok = !sess.is_empty() && put_back(&sess, v, muted);
                    if ok {
                        let _ = std::fs::remove_file(vol_file());
                        log(&format!("guard: game {pid} exited with Spotify lowered; volume back to {v:.2}"));
                    }
                    ok
                }
            }
        };
        if done { break; }
        std::thread::sleep(Duration::from_secs(3));
    }
    CloseHandle(m);
}
