//! [nvfix] Homestead as its author ships it: nothing of its own code or pages is changed.
//! Everything here goes through what any version uses, so it holds across updates:
//!
//! - Its window is drawn over a solid backdrop while its menu is up, and without its fade in (its
//!   `UpdateLayeredWindowIndirect`): the game does not show through its pages.
//! - No mouse arrow while its menu is up and the pad is in use (its `SetCursor`).
//!
//! Its wheel's stick is the XInput bridge's (`mods::xinput`), which gives it the host pad's sticks.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use larp_hle::modules::gameinput::homestead as log;

static REAL_UPDATE: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_CURSOR: AtomicUsize = AtomicUsize::new(0);
static NOTED: AtomicBool = AtomicBool::new(false);

/// The backdrop drawn under its pages: Homestead's own dark blue, solid.
const BACKDROP: [u8; 3] = [0x28, 0x1C, 0x1C];

/// Homestead is loaded at `base`: its window and its cursor are hooked.
///
/// # Safety
/// `base` is the loaded Homestead's base, which stays loaded.
pub unsafe fn note(base: usize) {
    if NOTED.swap(true, Ordering::Relaxed) {
        return;
    }
    // SAFETY: the loaded Homestead's own import table, each slot pointed at ours.
    unsafe {
        let window = import(base, b"user32.dll", b"UpdateLayeredWindowIndirect", update_window as *const () as usize, &REAL_UPDATE);
        let cursor = import(base, b"user32.dll", b"SetCursor", set_cursor as *const () as usize, &REAL_SET_CURSOR);
        tracing::info!(window, cursor, "homestead: its window's backdrop and its cursor are the runner's to help with");
    }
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

/// Homestead's `SetCursor`: none while its menu is up and the pad is in use; its editors with the
/// mouse keep theirs.
unsafe extern "system" fn set_cursor(cursor: usize) -> usize {
    // SAFETY: user32's function, kept from the import slot.
    let real: SetCursor = unsafe { std::mem::transmute(REAL_SET_CURSOR.load(Ordering::Relaxed)) };
    let pad = larp_hle::modules::gameinput::pad_used_within(Duration::from_secs(10));
    let hidden = pad && log::log_open();
    unsafe { real(if hidden { 0 } else { cursor }) }
}

/// The import of `symbol` from `dll` by the module at `base` pointed at `ours`, the real one kept
/// in `real`. Whether there was one.
///
/// # Safety
/// `base` is a loaded module's base.
unsafe fn import(base: usize, dll: &[u8], symbol: &[u8], ours: usize, real: &AtomicUsize) -> bool {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let read32 = |at: usize| unsafe { (at as *const u32).read_unaligned() } as usize;
    let optional = base + read32(base + 0x3C) + 4 + 20;
    // SAFETY: the module's headers.
    if unsafe { (optional as *const u16).read_unaligned() } != 0x20B {
        return false;
    }
    let imports = read32(optional + 112 + 8);
    if imports == 0 {
        return false;
    }
    let mut found = false;
    let mut desc = base + imports;
    loop {
        let (names, name, slots) = (read32(desc), read32(desc + 12), read32(desc + 16));
        if name == 0 || slots == 0 {
            break;
        }
        // SAFETY: the descriptor's name, a C string in the module.
        let this = unsafe { std::ffi::CStr::from_ptr((base + name) as *const std::ffi::c_char) };
        if this.to_bytes().eq_ignore_ascii_case(dll) {
            let names = if names != 0 { names } else { slots };
            for i in 0.. {
                // SAFETY: the module's import names, ended by zero.
                let entry = unsafe { ((base + names + i * 8) as *const u64).read_unaligned() };
                if entry == 0 {
                    break;
                }
                if entry & 1 << 63 != 0 {
                    continue;
                }
                // SAFETY: a hint/name entry of the module.
                let s = unsafe { std::ffi::CStr::from_ptr((base + entry as usize + 2) as *const std::ffi::c_char) };
                if s.to_bytes() != symbol {
                    continue;
                }
                let slot = (base + slots + i * 8) as *mut usize;
                let mut old = 0;
                // SAFETY: the module's own import slot, made writable for the one write.
                unsafe {
                    if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                        continue;
                    }
                    if slot.read() != ours {
                        real.store(slot.read(), Ordering::Relaxed);
                    }
                    slot.write(ours);
                    VirtualProtect(slot.cast(), 8, old, &mut old);
                }
                found = true;
            }
        }
        desc += 20;
    }
    found
}
