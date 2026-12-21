//! Controller skip: hold d-pad left (the radio wheel) and press B for Spotify's next song, X to go back. Read
//! straight from the controller through XInput (as larp reads it), only while the game window is in front; link.rs
//! acts on a press only while the player's car radio plays our station. `controller_skip = false` in vi_radio.toml
//! turns it off. With the wheel open, the right / left trigger (R2 / L2; up / down arrow)
//! turn the radio up / down (volume.rs): not Y / A, as A is the wheel's own on / off. The game sees the buttons too:
//! with the wheel open X and B do nothing there, and a trigger still drives the car.

use crate::log;
use crate::volume::Turn;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Threading::WaitForSingleObject;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_DOWN, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

// XINPUT_GAMEPAD wButtons
const DPAD_LEFT: u16 = 0x0004;
const B: u16 = 0x2000;
const X: u16 = 0x4000;
/// A trigger (0..=255) is pressed from here on ...
const PULLED: u8 = 128;
/// ... until it is back below this: one held near the edge is one press.
const LET_GO: u8 = 64;
/// A press waits this long for link.rs (a busy tick can take a moment); older ones are dropped, never acted on late.
const FRESH: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(10);
/// An empty controller slot is slow to ask (XInput); empty ones are looked at this often.
const SCAN: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Skip { Next, Previous }

/// vi_radio.toml `controller_skip`
pub static SKIP: AtomicBool = AtomicBool::new(true);
static STOP: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static PRESSES: Mutex<Vec<(Instant, Skip)>> = Mutex::new(Vec::new());

/// XINPUT_STATE
#[repr(C)]
#[derive(Default)]
struct State { packet: u32, buttons: u16, lt: u8, rt: u8, lx: i16, ly: i16, rx: i16, ry: i16 }
type GetState = unsafe extern "system" fn(u32, *mut State) -> u32;

fn presses() -> std::sync::MutexGuard<'static, Vec<(Instant, Skip)>> { PRESSES.lock().unwrap_or_else(|p| p.into_inner()) }

/// The presses waiting for link.rs, oldest first, with when each was made; each is handed out once.
pub fn take() -> Vec<(Instant, Skip)> {
    presses().drain(..).filter(|(t, _)| fresh(*t)).collect()
}

/// A press made at `t` may still be acted on (link.rs checks again right before it skips).
pub fn fresh(t: Instant) -> bool { t.elapsed() < FRESH }

/// A press is waiting (link.rs then ticks at once).
pub fn pending() -> bool { presses().iter().any(|(t, _)| fresh(*t)) }

pub fn start() {
    let mut t = match THREAD.lock() { Ok(t) => t, Err(_) => return };
    // an unload has begun (vi_link_stop): nothing new starts (checked under the lock stop() takes)
    if t.is_some() || crate::QUIT.load(Ordering::SeqCst) { return; }
    STOP.store(false, Ordering::SeqCst);
    match std::thread::Builder::new().name("vi_radio pad".into()).spawn(run) {
        Ok(h) => { *t = Some(h); }
        Err(e) => log(&format!("pad: thread spawn failed: {e}")),
    }
}

/// Stop the thread and wait for it (up to 5 s). true = gone.
pub fn stop() -> bool {
    STOP.store(true, Ordering::SeqCst);
    let h = match THREAD.lock() { Ok(mut t) => t.take(), Err(_) => return false };
    let Some(h) = h else { return true };
    use std::os::windows::io::AsRawHandle;
    if unsafe { WaitForSingleObject(h.as_raw_handle() as _, 5000) } != WAIT_OBJECT_0 {
        log("pad: thread did not stop within 5 s");
        if let Ok(mut t) = THREAD.lock() { *t = Some(h); }
        return false;
    }
    let _ = h.join();
    true
}

/// XInput, loaded here (no import of ours, so no load failure where it is missing); run() frees it when it ends.
fn xinput() -> Option<(HMODULE, GetState)> {
    for name in ["xinput1_4.dll", "xinput9_1_0.dll"] {
        let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let m = LoadLibraryW(w.as_ptr());
            if m.is_null() { continue; }
            if let Some(f) = GetProcAddress(m, b"XInputGetState\0".as_ptr()) {
                return Some((m, std::mem::transmute::<unsafe extern "system" fn() -> isize, GetState>(f)));
            }
            FreeLibrary(m);
        }
    }
    None
}

/// The foreground window belongs to this process (the game), so a press meant for another window is not taken.
fn game_in_front() -> bool {
    unsafe {
        let w = GetForegroundWindow();
        if w.is_null() { return false; }
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, &mut pid);
        pid == std::process::id()
    }
}

/// The skips a controller's new reading asks for: X / B pressed since the last one (`last`), with d-pad left held.
fn skips(last: u16, now: u16) -> impl Iterator<Item = Skip> {
    let down = now & !last;
    let held = now & DPAD_LEFT != 0;
    [(B, Skip::Next), (X, Skip::Previous)].into_iter().filter(move |&(bit, _)| held && down & bit != 0).map(|(_, s)| s)
}

/// Whether a trigger is down at `value`, having been so or not before.
fn pulled(was: bool, value: u8) -> bool { value >= if was { LET_GO } else { PULLED } }

/// The volume steps of the triggers (right, left; down or not): pulled since the last reading, with d-pad left held.
/// One already down when the wheel opens is the gas or the brake, no step.
fn turns(last: [bool; 2], now: [bool; 2], buttons: u16) -> impl Iterator<Item = Turn> {
    let held = buttons & DPAD_LEFT != 0;
    [Turn::Up, Turn::Down].into_iter().enumerate().filter(move |&(i, _)| held && now[i] && !last[i]).map(|(_, t)| t)
}

/// The arrow keys, as `last` had them (up, down): a step for each pressed since.
fn arrows(last: &mut [bool; 2], front: bool) {
    for (i, (key, t)) in [(VK_UP, Turn::Up), (VK_DOWN, Turn::Down)].into_iter().enumerate() {
        let down = unsafe { GetAsyncKeyState(key as i32) } < 0;
        if down && !last[i] && front { crate::volume::turn(t); }
        last[i] = down;
    }
}

fn run() {
    let Some((module, get)) = xinput() else { log("pad: XInput not found; no controller skip or volume"); return };
    log("pad: hold d-pad left (radio wheel) and press B = next song, X = previous, right / left trigger = volume up / down");
    let mut keys = [true; 2]; // down already at the start: no press
    let mut last = [0u16; 4];
    let mut triggers = [[false; 2]; 4]; // right, left
    let mut connected = [false; 4];
    let mut next_scan = Instant::now();
    while !STOP.load(Ordering::SeqCst) {
        let scan = Instant::now() >= next_scan;
        if scan { next_scan = Instant::now() + SCAN; }
        let front = game_in_front();
        arrows(&mut keys, front);
        for i in 0..4 {
            if !connected[i] && !scan { continue; }
            let mut s = State::default();
            let ok = unsafe { get(i as u32, &mut s) } == 0;
            let now = if ok { s.buttons } else { 0 };
            // a failed reading leaves both at 0: up
            let pull = [pulled(triggers[i][0], s.rt), pulled(triggers[i][1], s.lt)];
            if ok != connected[i] {
                log(&format!("pad: controller {} {}", i + 1, if ok { "connected" } else { "gone" }));
                connected[i] = ok;
                // the first reading is the baseline: buttons already down then (held through a reconnect, or at
                // start) are not new presses
                last[i] = now;
                triggers[i] = pull;
                continue;
            }
            if front { turns(triggers[i], pull, now).for_each(crate::volume::turn); }
            if front && SKIP.load(Ordering::Relaxed) {
                let new: Vec<Skip> = skips(last[i], now).collect();
                if !new.is_empty() {
                    let mut p = presses();
                    p.retain(|(t, _)| t.elapsed() < FRESH); // none taken (the link thread gone): no pile-up
                    p.extend(new.into_iter().map(|s| (Instant::now(), s)));
                }
            }
            last[i] = now;
            triggers[i] = pull;
        }
        std::thread::sleep(POLL);
    }
    unsafe { FreeLibrary(module); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_triggers_turn_the_volume_only_with_dpad_left_held() {
        let v = |last, now, buttons| turns(last, now, buttons).collect::<Vec<_>>();
        let (none, right, left) = ([false, false], [true, false], [false, true]);
        assert_eq!(v(none, right, 0), vec![]);                  // no wheel: the gas
        assert_eq!(v(none, right, DPAD_LEFT), vec![Turn::Up]);
        assert_eq!(v(none, left, DPAD_LEFT), vec![Turn::Down]);
        assert_eq!(v(right, right, DPAD_LEFT), vec![]);         // held, also from before the wheel: no step
        assert_eq!(v(right, none, DPAD_LEFT), vec![]);          // let go
        assert_eq!(v(none, none, DPAD_LEFT | 0x1000 | 0x8000), vec![]); // A and Y are the game's
    }

    #[test]
    fn a_trigger_near_the_edge_is_one_press() {
        let mut was = false;
        let steps: Vec<bool> = [0, 100, 128, 120, 130, 64, 63, 100, 255].into_iter().map(|v| { was = pulled(was, v); was }).collect();
        assert_eq!(steps, [false, false, true, true, true, true, false, false, true]);
    }

    #[test]
    fn x_and_b_skip_only_with_dpad_left_held() {
        let v = |last, now| skips(last, now).collect::<Vec<_>>();
        assert_eq!(v(0, X), vec![]);                                   // X alone: the game's
        assert_eq!(v(DPAD_LEFT, DPAD_LEFT | X), vec![Skip::Previous]);
        assert_eq!(v(DPAD_LEFT, DPAD_LEFT | B), vec![Skip::Next]);
        assert_eq!(v(0, DPAD_LEFT | X), vec![Skip::Previous]);             // both in the same poll
        assert_eq!(v(DPAD_LEFT | X, DPAD_LEFT | X), vec![]);           // held: once, not every poll
        assert_eq!(v(X, DPAD_LEFT | X), vec![]);                       // X first, then the wheel: not a new press
        assert_eq!(v(DPAD_LEFT, DPAD_LEFT | X | B), vec![Skip::Next, Skip::Previous]);
    }
}
