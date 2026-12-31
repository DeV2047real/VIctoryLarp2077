//! [nvfix] Meritline (`Achievements.dll`) reads the DualSense itself: its own `CreateFileW` on the
//! pad's HID device, then `ReadFile` / `ReadFileEx` / `GetOverlappedResult` for its reports. A tap
//! of the PS button opens its achievements; a hold is Homestead's wheel. So the reports it reads
//! here show the PS button only as a tap: up while it is down, and down for a moment once a tap
//! of it is let go (`larp_hle::modules::gameinput::meritline_ps`). Its other files are its own.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

type Handle = *mut c_void;
type Completion = unsafe extern "system" fn(u32, u32, *mut c_void);

use std::sync::atomic::AtomicUsize;

/// Meritline's own kernel32 functions, as its import slots held them before ours went in. Not the
/// runner's imports: Meritline hooks those (its input lock), and its own reads through them would
/// be blanked while its list is open, which then sees no pad at all.
static REAL_CREATE: AtomicUsize = AtomicUsize::new(0);
static REAL_READ: AtomicUsize = AtomicUsize::new(0);
static REAL_READ_EX: AtomicUsize = AtomicUsize::new(0);
static REAL_RESULT: AtomicUsize = AtomicUsize::new(0);

type CreateFn = unsafe extern "system" fn(*const u16, u32, u32, *const c_void, u32, u32, Handle) -> Handle;
type ReadFn = unsafe extern "system" fn(Handle, *mut u8, u32, *mut u32, *mut c_void) -> i32;
type ReadExFn = unsafe extern "system" fn(Handle, *mut u8, u32, *mut c_void, Option<Completion>) -> i32;
type ResultFn = unsafe extern "system" fn(Handle, *mut c_void, *mut u32, i32) -> i32;

/// The function kept in `slot`.
///
/// # Safety
/// `slot` holds a function of type `F` (set by [`hook_for`] before its hook is in).
unsafe fn real<F: Copy>(slot: &AtomicUsize) -> F {
    let at = slot.load(Ordering::Relaxed);
    debug_assert!(at != 0);
    // SAFETY: by the caller; a fn pointer is a usize wide.
    unsafe { std::mem::transmute_copy::<usize, F>(&at) }
}

/// The hooks for an import of Meritline's kernel32, by name; `original` is what its slot holds
/// now (kept, and what the hook calls). None (and nothing kept) for an import not hooked.
pub fn hook_for(symbol: &[u8], original: usize) -> Option<usize> {
    let (keep, ours) = match symbol {
        b"CreateFileW" => (&REAL_CREATE, create_file_w as *const () as usize),
        b"ReadFile" => (&REAL_READ, read_file as *const () as usize),
        b"ReadFileEx" => (&REAL_READ_EX, read_file_ex as *const () as usize),
        b"GetOverlappedResult" => (&REAL_RESULT, overlapped_result as *const () as usize),
        _ => return None,
    };
    if original == 0 || original == ours {
        return None;
    }
    keep.store(original, Ordering::Relaxed);
    Some(ours)
}

/// Meritline's handles on a HID device.
static HID: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Reads in flight: (overlapped, buffer, length, Meritline's completion routine or 0).
static PENDING: Mutex<Vec<(usize, usize, u32, usize)>> = Mutex::new(Vec::new());

fn is_hid(file: Handle) -> bool {
    HID.lock().unwrap_or_else(PoisonError::into_inner).contains(&(file as usize))
}

unsafe extern "system" fn create_file_w(name: *const u16, access: u32, share: u32, security: *const c_void, disposition: u32, flags: u32, template: Handle) -> Handle {
    // SAFETY: Meritline's call, passed on as made.
    let file = unsafe { real::<CreateFn>(&REAL_CREATE)(name, access, share, security, disposition, flags, template) };
    if !name.is_null() && file as isize != -1 {
        // SAFETY: Meritline's NUL-terminated path.
        let path: String = unsafe { (0..).map(|i| *name.add(i)).take_while(|&c| c != 0).take(260) }.map(|c| char::from_u32(u32::from(c)).unwrap_or('?')).collect();
        if path.to_ascii_lowercase().starts_with(r"\\?\hid#") {
            static ONCE: AtomicBool = AtomicBool::new(false);
            if !ONCE.swap(true, Ordering::Relaxed) {
                tracing::info!("meritline: it reads the pad itself; the PS button shows to it only as a tap");
            }
            let mut hid = HID.lock().unwrap_or_else(PoisonError::into_inner);
            if hid.len() >= 32 {
                hid.remove(0);
            }
            hid.push(file as usize);
        }
    }
    file
}

fn remember(overlapped: *mut c_void, buffer: *mut u8, len: u32, done: usize) {
    let mut p = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    p.retain(|e| e.0 != overlapped as usize);
    if p.len() >= 64 {
        p.remove(0);
    }
    p.push((overlapped as usize, buffer as usize, len, done));
}

fn take(overlapped: *mut c_void) -> Option<(usize, u32, usize)> {
    let mut p = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    let i = p.iter().position(|e| e.0 == overlapped as usize)?;
    let (_, buffer, len, done) = p.remove(i);
    Some((buffer, len, done))
}

unsafe extern "system" fn read_file(file: Handle, buffer: *mut u8, len: u32, read: *mut u32, overlapped: *mut c_void) -> i32 {
    let hid = !buffer.is_null() && is_hid(file);
    if hid && !overlapped.is_null() {
        remember(overlapped, buffer, len, 0);
    }
    // SAFETY: Meritline's call, passed on as made.
    let ok = unsafe { real::<ReadFn>(&REAL_READ)(file, buffer, len, read, overlapped) };
    if ok != 0 && hid {
        // SAFETY: the report just read into Meritline's buffer of `len` bytes.
        unsafe { report(buffer, len) };
    }
    ok
}

unsafe extern "system" fn overlapped_result(file: Handle, overlapped: *mut c_void, read: *mut u32, wait: i32) -> i32 {
    // SAFETY: Meritline's call, passed on as made.
    let ok = unsafe { real::<ResultFn>(&REAL_RESULT)(file, overlapped, read, wait) };
    if ok != 0
        && let Some((buffer, len, _)) = take(overlapped)
    {
        // SAFETY: the read this overlapped was for has finished into that buffer.
        unsafe { report(buffer as *mut u8, len) };
    }
    ok
}

unsafe extern "system" fn read_file_ex(file: Handle, buffer: *mut u8, len: u32, overlapped: *mut c_void, done: Option<Completion>) -> i32 {
    let (Some(f), false, true) = (done, buffer.is_null(), is_hid(file)) else {
        // SAFETY: Meritline's call, passed on as made.
        return unsafe { real::<ReadExFn>(&REAL_READ_EX)(file, buffer, len, overlapped, done) };
    };
    remember(overlapped, buffer, len, f as usize);
    // SAFETY: Meritline's call, with ours as its completion, which calls Meritline's.
    let ok = unsafe { real::<ReadExFn>(&REAL_READ_EX)(file, buffer, len, overlapped, Some(completed)) };
    if ok == 0 {
        take(overlapped);
    }
    ok
}

unsafe extern "system" fn completed(error: u32, read: u32, overlapped: *mut c_void) {
    let Some((buffer, len, done)) = take(overlapped) else { return };
    if error == 0 {
        // SAFETY: the read has finished into Meritline's buffer.
        unsafe { report(buffer as *mut u8, len) };
    }
    // SAFETY: Meritline's own completion routine, as it gave it.
    unsafe { std::mem::transmute::<usize, Completion>(done)(error, read, overlapped) };
}

/// Sets the PS button of a DualSense input report in `buffer` to what Meritline is to see.
///
/// # Safety
/// `buffer` holds `len` bytes.
unsafe fn report(buffer: *mut u8, len: u32) {
    // Its list open, Meritline's lock hides the pad from the runner: the PS button as it is, so a
    // press of it closes the list (it would stay open, and the game without the pad, otherwise).
    if larp_hle::modules::gameinput::meritline_open() {
        return;
    }
    // SAFETY: by the caller.
    let r = unsafe { std::slice::from_raw_parts_mut(buffer, len as usize) };
    ps_in(r, larp_hle::modules::gameinput::meritline_ps());
}

/// The PS button (bit 0 of the third button byte) in a DualSense report: USB `0x01` (64 bytes),
/// Bluetooth `0x31` (78, its CRC put right) or Bluetooth's short `0x01` (in a 78-byte read).
fn ps_in(r: &mut [u8], down: bool) {
    let set = |b: &mut u8| *b = (*b & !1) | down as u8;
    match (r.first(), r.len()) {
        (Some(0x01), 64) => set(&mut r[10]),
        (Some(0x01), n) if (10..64).contains(&n) || n >= 78 => set(&mut r[7]),
        (Some(0x31), n) if n >= 78 => {
            set(&mut r[11]);
            let crc = crc32(0xA1, &r[..74]);
            r[74..78].copy_from_slice(&crc.to_le_bytes());
        }
        _ => {}
    }
}

/// The DualSense's Bluetooth CRC: CRC-32 of `seed` then `data`.
fn crc32(seed: u8, data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in std::iter::once(&seed).chain(data) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ps_bit_is_set_and_cleared_in_each_report_kind() {
        let mut usb = [0u8; 64];
        usb[0] = 0x01;
        usb[10] = 0b11;
        ps_in(&mut usb, false);
        assert_eq!(usb[10], 0b10, "touchpad kept, PS up");
        ps_in(&mut usb, true);
        assert_eq!(usb[10], 0b11);

        let mut short = [0u8; 78];
        short[0] = 0x01;
        ps_in(&mut short, true);
        assert_eq!(short[7], 1);

        let mut bt = [0u8; 78];
        bt[0] = 0x31;
        bt[11] = 1;
        ps_in(&mut bt, false);
        assert_eq!(bt[11], 0);
        assert_eq!(u32::from_le_bytes(bt[74..78].try_into().unwrap()), crc32(0xA1, &bt[..74]));

        let mut other = [7u8; 64];
        ps_in(&mut other, true);
        assert_eq!(other, [7u8; 64], "not a pad report");
    }

    #[test]
    fn crc_is_the_standard_one() {
        // CRC-32 of "123456789" is 0xCBF43926; with the seed byte first it is the seeded one.
        assert_eq!(crc32(b'1', b"23456789"), 0xCBF4_3926);
    }
}
