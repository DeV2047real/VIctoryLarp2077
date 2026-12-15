//! Frame Warp's mouse when truekeys (<https://github.com/FiveNine/truekeys>) turns the camera.
//!
//! truekeys is a plug-in the title loads; with it this host's own mouse look is off (`Enabled = 0`
//! in `bindings.ini`), so [`crate::mouselook`] gathers no counts and Frame Warp has nothing to
//! foretell a mouse turn from. truekeys reads the mouse on a thread of its own, at a message-only
//! window of class `TruekeysRawMouseInput` that raw mouse input is registered to (a process has
//! one such registration, so this host cannot register another beside it). With the setting on
//! (`frame_warp_truekeys`, off unless set), that window's procedure is wrapped: each `WM_INPUT` is
//! read here as well and then goes on to truekeys unchanged.
//!
//! truekeys puts the counts into the title's look inside its camera update. That is before the
//! title's store of its shared camera, where [`frame`] is called from, so the counts gathered up
//! to there are taken as those the frame was made with. How far a count turns the camera is not
//! known here (truekeys' sensitivities, its aiming and zoom factors): Frame Warp learns it from
//! the camera's own turns, as it does when no scale is given.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};

static ON: AtomicBool = AtomicBool::new(false);
/// truekeys' window whose procedure is wrapped (0: none yet), and the procedure it had.
static WINDOW: AtomicUsize = AtomicUsize::new(0);
static OLD_PROC: AtomicIsize = AtomicIsize::new(0);
static FRAMES: AtomicU32 = AtomicU32::new(0);
static SAID: AtomicU32 = AtomicU32::new(0);

/// The setting (`frame_warp_truekeys`): on or off, while the title runs.
pub fn set(on: bool) {
    if ON.swap(on, Ordering::AcqRel) != on {
        FRAMES.store(0, Ordering::Relaxed);
        tracing::info!(on, "frame warp: the mouse read at truekeys' window (frame_warp_truekeys)");
    }
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

fn say_once(bit: u32) -> bool {
    SAID.fetch_or(bit, Ordering::Relaxed) & bit == 0
}

/// Once a frame, at the title's store of its shared camera (`apps/larp` `hooks.rs`
/// `shared_camera`): the look has taken the mouse counts gathered so far.
pub fn frame() {
    if !on() || !larp_gpu::framewarp::active() {
        return;
    }
    if crate::mouselook::installed() {
        if say_once(1) {
            tracing::warn!("frame warp: frame_warp_truekeys is on, but this host's own mouse look is on too (Enabled in bindings.ini); the setting does nothing");
        }
        return;
    }
    larp_gpu::framewarp::mark_foreign_look();
    if WINDOW.load(Ordering::Acquire) == 0 {
        // Looked for about once a second: truekeys makes its window some time after the title starts.
        let n = FRAMES.fetch_add(1, Ordering::Relaxed);
        if n % 30 == 0 {
            wrap();
        }
        if n == 1800 && say_once(2) {
            tracing::warn!("frame warp: frame_warp_truekeys is on, but truekeys' mouse window was not found; Frame Warp gets no mouse (is truekeys installed and its mouse camera on?)");
        }
    }
}

#[cfg(windows)]
fn wrap() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GWLP_WNDPROC, GetWindowThreadProcessId, HWND_MESSAGE, SetWindowLongPtrW,
    };
    let class: Vec<u16> = "TruekeysRawMouseInput".encode_utf16().chain(std::iter::once(0)).collect();
    let mut after = std::ptr::null_mut();
    loop {
        // SAFETY: plain queries with a class name that ends in 0.
        let hwnd = unsafe { FindWindowExW(HWND_MESSAGE, after, class.as_ptr(), std::ptr::null()) };
        if hwnd.is_null() {
            return;
        }
        let mut pid = 0u32;
        // SAFETY: a window handle the system just gave.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid != std::process::id() {
            // Another game's truekeys.
            after = hwnd;
            continue;
        }
        if WINDOW.compare_exchange(0, hwnd as usize, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return;
        }
        // SAFETY: a window of this process; the procedure put in its place passes every message
        // on to the one it had, which `procedure` waits for below.
        let old = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, procedure as *const () as isize) };
        if old == 0 {
            tracing::warn!(error = %std::io::Error::last_os_error(), "frame warp: truekeys' mouse window was found but its procedure could not be wrapped; Frame Warp gets no mouse");
            // `procedure` is not in place: nothing waits for OLD_PROC.
            return;
        }
        OLD_PROC.store(old, Ordering::Release);
        tracing::info!("frame warp: truekeys' mouse window found; Frame Warp reads the mouse there and learns its scale from the camera");
        return;
    }
}

#[cfg(not(windows))]
fn wrap() {}

#[cfg(windows)]
unsafe extern "system" fn procedure(hwnd: windows_sys::Win32::Foundation::HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, WM_INPUT};
    if message == WM_INPUT && on() {
        counts(lparam);
    }
    // The procedure the window had: stored right after this one was put in its place.
    let mut old = OLD_PROC.load(Ordering::Acquire);
    while old == 0 {
        std::hint::spin_loop();
        old = OLD_PROC.load(Ordering::Acquire);
    }
    // SAFETY: the window's own procedure, called as the system would have called it.
    unsafe { CallWindowProcW(std::mem::transmute::<isize, windows_sys::Win32::UI::WindowsAndMessaging::WNDPROC>(old), hwnd, message, wparam, lparam) }
}

/// One `WM_INPUT`: a mouse's relative movement, while a window of this process has the focus
/// (truekeys takes none without it).
#[cfg(windows)]
fn counts(lparam: isize) {
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut buf = [0u64; 8];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: a buffer as large as a mouse's RAWINPUT (48 bytes on x64); reading does not take
    // the input from the window's own procedure, which reads it again.
    let read = unsafe {
        GetRawInputData(lparam as HRAWINPUT, RID_INPUT, buf.as_mut_ptr().cast(), &mut size, size_of::<RAWINPUTHEADER>() as u32)
    };
    if read == u32::MAX || (read as usize) < size_of::<RAWINPUTHEADER>() {
        return;
    }
    // SAFETY: aligned, and at least the header was read.
    let raw = unsafe { &*(buf.as_ptr() as *const RAWINPUT) };
    if raw.header.dwType != RIM_TYPEMOUSE {
        return;
    }
    // SAFETY: a mouse's input.
    let mouse = unsafe { &raw.data.mouse };
    if mouse.usFlags & MOUSE_MOVE_ABSOLUTE as u16 != 0 || (mouse.lLastX == 0 && mouse.lLastY == 0) {
        return;
    }
    let mut pid = 0u32;
    // SAFETY: plain queries.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    if pid == std::process::id() {
        larp_gpu::framewarp::record_mouse_counts(mouse.lLastX, mouse.lLastY);
    }
}
