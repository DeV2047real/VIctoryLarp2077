//! [nvfix] Homestead past 0.4.0 (0.5.3 on), as its author ships it: nothing of its own code or
//! pages is changed. Everything here goes through what any version uses, so it holds across
//! updates:
//!
//! - The pause menu's Homestead row opens its menu over the paused game: Homestead is given a tap
//!   of its own key (its `GetAsyncKeyState`, the key its settings name, else H), and the game's
//!   three "not now" states it asks before opening (cutscene, loading, paused: the title's own
//!   natives, `NOT_NOW`) answer no to its calls alone while the row's menu is up. The pad and the
//!   keys are Homestead's alone meanwhile (`gameinput::homestead::over_pause`), but for Options.
//! - Its window is drawn over a solid backdrop while its menu is up, and without its fade in (its
//!   `UpdateLayeredWindowIndirect`): the game and the pause menu do not show through its pages.
//! - No mouse arrow while its menu is up and the pad is in use (its `SetCursor`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use larp_hle::modules::gameinput::homestead as log;

/// The loaded Homestead's image: base and end.
static BASE: AtomicUsize = AtomicUsize::new(0);
static END: AtomicUsize = AtomicUsize::new(0);

/// The row's request: when it was made, and whether the menu has come up since.
static ROW: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
/// How long the row's request waits for the menu to come up.
const ROW_WAIT: Duration = Duration::from_millis(4000);
/// How long Homestead's key is down for the row (a tap: held longer, it opens its wheel).
const TAP: Duration = Duration::from_millis(120);
/// When the tap began.
static TAP_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// Homestead's key (a virtual-key code).
static KEY: AtomicUsize = AtomicUsize::new(b'H' as usize);

/// The title's natives Homestead asks before it opens its menu ("cutscene, load or pause"), by
/// their handlers in 1.0.2.1's image: each its handler's offset and first bytes.
const NOT_NOW: [(usize, u64); 3] = [
    (0x4BF_56C0, 0x5729_0336_25ED_A6F2),
    (0x446_1D70, 0x91C7_DC42_8878_E14F),
    (0x3E8_6BE0, 0x720E_1FEE_B8C2_F549),
];
/// Each handler's first instructions: PUSH RSI, PUSH RDI, SUB RSP,0x28.
const HANDLER_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xEC, 0x28];
static HANDLER_ORIGINAL: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

static REAL_KEY_STATE: AtomicUsize = AtomicUsize::new(0);
static REAL_UPDATE: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_CURSOR: AtomicUsize = AtomicUsize::new(0);
static NOTED: AtomicBool = AtomicBool::new(false);

/// The backdrop drawn under its pages: Homestead's own dark blue, solid.
const BACKDROP: [u8; 3] = [0x28, 0x1C, 0x1C];

/// Homestead (a version other than 0.4.0 with rc25's look) is loaded at `base`: its key, its
/// window and its cursor are hooked, and the pause menu gets its row.
///
/// # Safety
/// `base` is the loaded Homestead's base, which stays loaded.
pub unsafe fn note(base: usize) {
    if super::hs040::is_040() || NOTED.swap(true, Ordering::Relaxed) {
        return;
    }
    // SAFETY: the module's headers.
    let size = unsafe { ((base + ((base + 0x3C) as *const u32).read_unaligned() as usize + 24 + 56) as *const u32).read_unaligned() } as usize;
    BASE.store(base, Ordering::Relaxed);
    END.store(base + size, Ordering::Relaxed);
    use super::hs040::import;
    // SAFETY: the loaded Homestead's own import table, each slot pointed at ours.
    unsafe {
        let key = import(base, b"user32.dll", b"GetAsyncKeyState", key_state as *const () as usize, &REAL_KEY_STATE);
        let window = import(base, b"user32.dll", b"UpdateLayeredWindowIndirect", update_window as *const () as usize, &REAL_UPDATE);
        let cursor = import(base, b"user32.dll", b"SetCursor", set_cursor as *const () as usize, &REAL_SET_CURSOR);
        tracing::info!(key, window, cursor, "homestead: its key, its window's backdrop and its cursor are the runner's to help with");
    }
}

/// The title is mapped at `image` (1.0.2.1, before it runs): the natives Homestead asks before
/// opening its menu are hooked, and the pause menu gets the Homestead row.
pub fn start(image: usize) {
    if BASE.load(Ordering::Relaxed) == 0 {
        return;
    }
    let mut hooked = 0;
    for (i, &(offset, hash)) in NOT_NOW.iter().enumerate() {
        let at = image + offset;
        // SAFETY: the mapped title's code, read where the handler should be.
        let found = unsafe { std::slice::from_raw_parts(at as *const u8, HANDLER_PROLOGUE.len()) } == HANDLER_PROLOGUE;
        if !found {
            tracing::warn!(native = %format!("{hash:016X}"), "homestead: a native it asks is not where expected; no pause menu row");
            return;
        }
        let hook = [not_now_0 as *const () as usize, not_now_1 as *const () as usize, not_now_2 as *const () as usize][i];
        // SAFETY: the handler's first instructions, six bytes of a push, a push and a SUB, which no branch targets.
        match unsafe { larp_loader::detour(at, &HANDLER_PROLOGUE, &[], hook, &HANDLER_ORIGINAL[i]) } {
            Ok(()) => hooked += 1,
            Err(e) => tracing::warn!(%e, native = %format!("{hash:016X}"), "homestead: a native it asks could not be hooked"),
        }
    }
    if hooked == NOT_NOW.len() {
        larp_hle::pausemenu::set_homestead(open);
    }
}

/// The pause menu's row: Homestead's menu asked for. Always taken.
fn open() -> bool {
    let now = Instant::now();
    KEY.store(key_from_settings().unwrap_or(b'H') as usize, Ordering::Relaxed);
    *ROW.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, false));
    *TAP_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    log::set_over_pause(true);
    true
}

/// Homestead's key from its settings (`homestead-settings.tsv` in its owners' records: the
/// first line of values, its last field), where it is a letter or a digit.
fn key_from_settings() -> Option<u8> {
    let text = std::fs::read_to_string(log::records()?.join("homestead-settings.tsv")).ok()?;
    let line = text.lines().find(|l| !l.starts_with('#') && !l.trim().is_empty())?;
    let key: u8 = line.split('\t').next_back()?.trim().parse().ok()?;
    (key.is_ascii_uppercase() || key.is_ascii_digit()).then_some(key)
}

/// Whether the row's menu is up or on its way: from the row's press until the menu it opened is
/// closed again (or has not come up in time).
fn from_row() -> bool {
    let mut g = ROW.lock().unwrap_or_else(|e| e.into_inner());
    let Some((at, seen)) = *g else { return false };
    let up = log::log_open();
    let on = up || (!seen && at.elapsed() < ROW_WAIT);
    if up && !seen {
        tracing::info!(after_ms = at.elapsed().as_millis() as u64, "homestead: its menu came up for the pause menu's row");
    } else if !on && seen {
        tracing::info!("homestead: its menu from the pause menu's row closed");
    } else if !on {
        tracing::warn!("homestead: its menu did not come up for the pause menu's row");
    }
    *g = on.then_some((at, seen || up));
    on
}

/// Whether one of the few callers below us is Homestead's code.
fn asked_by_homestead() -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let (base, end) = (BASE.load(Ordering::Relaxed), END.load(Ordering::Relaxed));
    let mut frames = [std::ptr::null_mut(); 8];
    // SAFETY: into our array of that many frames.
    let n = unsafe { RtlCaptureStackBackTrace(1, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    frames[..n.min(frames.len())].iter().any(|&f| (base..end).contains(&(f as usize)))
}

type Handler = unsafe extern "system" fn(usize);

/// The title's handler `i` of `NOT_NOW`, then its answer made no for Homestead while the row's
/// menu is up. `context`: the native call's context, its result's address at +8.
unsafe fn not_now(i: usize, context: usize) {
    // SAFETY: the handler as it was, with the title's own context.
    let original: Handler = unsafe { std::mem::transmute(HANDLER_ORIGINAL[i].load(Ordering::Relaxed)) };
    unsafe { original(context) };
    if context != 0 && from_row() && asked_by_homestead() {
        // SAFETY: the context's result slot, just written by the handler.
        unsafe {
            let result = ((context + 8) as *const usize).read_unaligned();
            if result != 0 {
                (result as *mut u64).write_unaligned(0);
            }
        }
    }
}

unsafe extern "system" fn not_now_0(context: usize) {
    unsafe { not_now(0, context) }
}
unsafe extern "system" fn not_now_1(context: usize) {
    unsafe { not_now(1, context) }
}
unsafe extern "system" fn not_now_2(context: usize) {
    unsafe { not_now(2, context) }
}

type KeyState = unsafe extern "system" fn(i32) -> i16;

/// Homestead's `GetAsyncKeyState`: its key down for the row's tap.
unsafe extern "system" fn key_state(key: i32) -> i16 {
    // SAFETY: user32's function, kept from the import slot.
    let real: KeyState = unsafe { std::mem::transmute(REAL_KEY_STATE.load(Ordering::Relaxed)) };
    let state = unsafe { real(key) };
    if key as usize == KEY.load(Ordering::Relaxed) {
        let mut g = TAP_AT.lock().unwrap_or_else(|e| e.into_inner());
        match *g {
            Some(at) if at.elapsed() < TAP => return state | i16::MIN,
            Some(_) => *g = None,
            None => {}
        }
    }
    state
}

type UpdateLayered = unsafe extern "system" fn(usize, *const u8) -> i32;

/// Homestead's `UpdateLayeredWindowIndirect`: while its menu is up, its picture is laid over the
/// solid backdrop first (in its own bitmap, where it is all drawn), so nothing shows through, and
/// it is shown whole at once (no fade in).
unsafe extern "system" fn update_window(window: usize, info: *const u8) -> i32 {
    // SAFETY: user32's function, kept from the import slot.
    let real: UpdateLayered = unsafe { std::mem::transmute(REAL_UPDATE.load(Ordering::Relaxed)) };
    // UPDATELAYEREDWINDOWINFO: its size first, its source DC at +0x28, its BLENDFUNCTION's
    // address at +0x38 and its dirty rect's at +0x48.
    const LEN: usize = 0x50;
    if info.is_null() || !log::log_open() || unsafe { info.cast::<u32>().read_unaligned() } as usize != LEN {
        return unsafe { real(window, info) };
    }
    let mut whole = [0u8; LEN];
    // SAFETY: the caller's info, `cbSize` bytes, as just read.
    unsafe { std::ptr::copy_nonoverlapping(info, whole.as_mut_ptr(), LEN) };
    let word = |at: usize| usize::from_le_bytes(whole[at..at + 8].try_into().unwrap_or([0; 8]));
    // SAFETY: the DC and the rect the caller gave.
    unsafe { backdrop(word(0x28), word(0x48)) };
    // Its fade in (the blend's constant alpha stepped up over a second): shown whole at once.
    let mut blend: [u8; 4];
    let given = word(0x38);
    if given != 0 {
        // SAFETY: the caller's BLENDFUNCTION, four bytes.
        blend = unsafe { (given as *const [u8; 4]).read_unaligned() };
        if blend[2] != 0 {
            blend[2] = 255;
            whole[0x38..0x40].copy_from_slice(&(blend.as_ptr() as usize).to_le_bytes());
        }
    }
    unsafe { real(window, whole.as_ptr()) }
}

/// The 32-bit bitmap selected in `dc`, its pixels in `dirty` (all where null) laid over the backdrop.
///
/// # Safety
/// `dc` is a memory DC (or 0); `dirty` a RECT (or 0).
unsafe fn backdrop(dc: usize, dirty: usize) {
    use windows_sys::Win32::Graphics::Gdi::{DIBSECTION, GetCurrentObject, GetObjectW, OBJ_BITMAP};
    if dc == 0 {
        return;
    }
    // SAFETY: by contract.
    let bitmap = unsafe { GetCurrentObject(dc as _, OBJ_BITMAP as u32) };
    if bitmap.is_null() {
        return;
    }
    let mut dib: DIBSECTION = unsafe { std::mem::zeroed() };
    // SAFETY: into our DIBSECTION, of its size.
    if unsafe { GetObjectW(bitmap, size_of::<DIBSECTION>() as i32, (&raw mut dib).cast()) } != size_of::<DIBSECTION>() as i32 {
        return;
    }
    let bm = dib.dsBm;
    if bm.bmBits.is_null() || bm.bmBitsPixel != 32 || bm.bmWidth <= 0 || bm.bmHeight == 0 {
        return;
    }
    let (width, height) = (bm.bmWidth as usize, bm.bmHeight.unsigned_abs() as usize);
    let stride = bm.bmWidthBytes as usize;
    let (mut x0, mut y0, mut x1, mut y1) = (0, 0, width, height);
    if dirty != 0 {
        // SAFETY: by contract, a RECT.
        let r = unsafe { (dirty as *const [i32; 4]).read_unaligned() };
        x0 = (r[0].max(0) as usize).min(width);
        y0 = (r[1].max(0) as usize).min(height);
        x1 = (r[2].max(0) as usize).min(width);
        y1 = (r[3].max(0) as usize).min(height);
    }
    // A bottom-up bitmap's first row in memory is its last on screen.
    let bottom_up = bm.bmHeight > 0;
    for y in y0..y1 {
        let row = if bottom_up { height - 1 - y } else { y };
        // SAFETY: a row of the bitmap's own pixels, `stride` bytes each.
        let px = unsafe { std::slice::from_raw_parts_mut((bm.bmBits as *mut u8).add(row * stride + x0 * 4), (x1 - x0) * 4) };
        for p in px.chunks_exact_mut(4) {
            let a = p[3];
            if a == 255 {
                continue;
            }
            // Premultiplied BGRA: what is drawn plus the backdrop through what it leaves.
            let left = u16::from(255 - a);
            for c in 0..3 {
                p[c] = p[c].saturating_add(((u16::from(BACKDROP[c]) * left + 127) / 255) as u8);
            }
            p[3] = 255;
        }
    }
}

type SetCursor = unsafe extern "system" fn(usize) -> usize;

/// Homestead's `SetCursor`: none while its menu is up (or on its way for the row) and the pad is
/// in use; its editors with the mouse keep theirs.
unsafe extern "system" fn set_cursor(cursor: usize) -> usize {
    // SAFETY: user32's function, kept from the import slot.
    let real: SetCursor = unsafe { std::mem::transmute(REAL_SET_CURSOR.load(Ordering::Relaxed)) };
    let pad = larp_hle::modules::gameinput::pad_used_within(Duration::from_secs(10));
    let hidden = pad && (log::log_open() || from_row());
    unsafe { real(if hidden { 0 } else { cursor }) }
}
