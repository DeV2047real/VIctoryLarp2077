//! [nvfix] A mod's app in the phone's dock: the middle icon there (Safari, it, Spotify), for a VISE plugin's phone app
//! (`apps/larp` `mods::vise_gameui`, VISE's `phone_app_add`).
//!
//! The icon is drawn from a file of the player's (`crate::phonelayout::dock_icon`), so the dock
//! has it only where a mod brings one. Its screen is a sub-screen as the browser's is, and the
//! live picture is the mod's frames ([`present`]) while it has the focus ([`focus`], from
//! `crate::pausemenu`). The name under the dock is the one the mod registered ([`label`]).
//!
//! What a VISE plugin asks of its phone app is answered from here: whether the phone is open
//! (the app's screen is), a launch (the focus came), the screen's state and who holds it
//! ([`overlay`]). The pad is the mod's while it holds the screen and draws it ([`back_to_title`]):
//! the title gets Back once the mod lets the screen go, which then closes it. A mod that holds
//! nothing, or stops drawing, leaves the whole pad to the title, so Back always closes the screen.

use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The id the app gets: one app, so one id.
pub const ID: u32 = 0x4C58_0001;

/// How long Back is held for the title once the mod lets the screen go.
const BACK_HELD: Duration = Duration::from_millis(160);
/// How long a mod that holds the screen may go without drawing it before the pad is the title's.
const STALE: Duration = Duration::from_millis(2500);

struct Registered {
    name: String,
    label: String,
}

static APP: Mutex<Option<Registered>> = Mutex::new(None);
/// The name the title shows, as text it reads (leaked; replaced when the name changes).
static LABEL: AtomicPtr<u8> = AtomicPtr::new(c"".as_ptr().cast_mut().cast());
/// The app's screen has the focus.
static FOCUS: AtomicBool = AtomicBool::new(false);
/// A launch the mod has not polled yet.
static LAUNCH: AtomicBool = AtomicBool::new(false);
/// Who holds the screen (0: nobody).
static TOKEN: AtomicU32 = AtomicU32::new(0);
/// Counts each change of focus or holder.
static CHANGES: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Times {
    focused: Option<Instant>,
    released: Option<Instant>,
    /// The mod's last frame of this focus (None: none yet; the live picture is not shown).
    drawn: Option<Instant>,
}

static TIMES: Mutex<Times> = Mutex::new(Times { focused: None, released: None, drawn: None });

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A mod's app, by its registration `name`, with `label` under the dock. Its id ([`ID`]).
pub fn register(name: &str, label: &str) -> u32 {
    let mut app = lock(&APP);
    if app.as_ref().is_some_and(|a| a.label == label && a.name == name) {
        return ID;
    }
    tracing::info!(name, label, "mod app: in the phone's dock");
    let text = CString::new(label.replace('\0', "")).unwrap_or_default();
    LABEL.store(Box::leak(text.into_boxed_c_str()).as_ptr().cast_mut().cast(), Ordering::Release);
    *app = Some(Registered { name: name.to_owned(), label: label.to_owned() });
    ID
}

/// Whether an app is registered under `id`.
pub fn registered(id: u32) -> bool {
    id == ID && lock(&APP).is_some()
}

/// The app goes: its icon stays (the layout is the title's now), and opens nothing.
pub fn remove(id: u32) -> bool {
    if !registered(id) {
        return false;
    }
    *lock(&APP) = None;
    true
}

/// The app's registration name (empty: none).
pub fn name() -> String {
    lock(&APP).as_ref().map(|a| a.name.clone()).unwrap_or_default()
}

/// The text of the app's name, for the title's text lookup (`crate::pausemenu`).
pub fn label() -> *const u8 {
    LABEL.load(Ordering::Acquire)
}

/// The app's screen took the focus, or lost it. On the title's thread.
pub fn focus(on: bool) {
    if FOCUS.swap(on, Ordering::AcqRel) == on {
        return;
    }
    tracing::info!(on, "mod app: its screen on the phone has the focus");
    let mut t = lock(&TIMES);
    t.focused = on.then(Instant::now);
    t.released = None;
    let shown = t.drawn.take().is_some();
    let app = lock(&APP).is_some();
    LAUNCH.store(on && app, Ordering::Release);
    if on && !app {
        tracing::warn!("mod app: no mod registered an app (is its VISE plugin running?); the title keeps the pad");
    }
    TOKEN.store(0, Ordering::Release);
    CHANGES.fetch_add(1, Ordering::AcqRel);
    // The live picture is the mod's from its first frame ([`present`]).
    if !on && shown {
        larp_gpu::live::show(false);
    }
}

/// Whether the app's screen is up.
pub fn open() -> bool {
    FOCUS.load(Ordering::Acquire)
}

/// A launch of app `id`, once: `Some(true)` launched, `Some(false)` none, `None` no such app.
pub fn poll(id: u32) -> Option<bool> {
    registered(id).then(|| LAUNCH.swap(false, Ordering::AcqRel))
}

/// What a VISE plugin hears of the phone's state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub home: bool,
    pub token: u32,
    pub changes: u64,
}

pub fn state() -> State {
    State { home: open(), token: TOKEN.load(Ordering::Acquire), changes: CHANGES.load(Ordering::Acquire) }
}

/// Why a hold or release was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The screen is not up.
    Closed,
    /// Someone else holds it.
    Held,
}

/// `token` takes the screen (`active`) or lets it go. Token 0 lets go of anyone's.
pub fn overlay(token: u32, active: bool) -> Result<(), Refused> {
    if active {
        if token == 0 || !open() {
            return Err(Refused::Closed);
        }
        match TOKEN.compare_exchange(0, token, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                CHANGES.fetch_add(1, Ordering::AcqRel);
                Ok(())
            }
            Err(t) if t == token => Ok(()),
            Err(_) => Err(Refused::Held),
        }
    } else {
        let held = TOKEN.load(Ordering::Acquire);
        if held == 0 {
            return Ok(());
        }
        if token != 0 && token != held {
            return Err(Refused::Held);
        }
        TOKEN.store(0, Ordering::Release);
        CHANGES.fetch_add(1, Ordering::AcqRel);
        if open() {
            // The mod is done with its screen: Back goes to the title, which closes it.
            lock(&TIMES).released = Some(Instant::now());
            tracing::info!("mod app: the mod let its screen go; Back closes it");
        }
        Ok(())
    }
}

/// The mod's picture of its screen: rows of blue, green, red, alpha, the phone's screen's size.
pub fn present(width: u32, height: u32, bgra: &[u8]) -> bool {
    if !open() {
        return false;
    }
    let first = lock(&TIMES).drawn.replace(Instant::now()).is_none();
    if first {
        larp_gpu::live::show(true);
    }
    larp_gpu::live::frame(width, height, bgra)
}

/// While the mod holds the app's screen, whether the title gets Back now (`Some(true)` for a
/// moment once the mod let the screen go). `None`: the title gets the whole pad, as when the
/// screen is not up, nobody holds it, or the mod stopped drawing it ([`STALE`]).
pub fn back_to_title() -> Option<bool> {
    if !open() {
        return None;
    }
    let t = lock(&TIMES);
    let now = Instant::now();
    if t.released.is_some_and(|r| now.saturating_duration_since(r) < BACK_HELD) {
        return Some(true);
    }
    let drawing = t.drawn.is_some_and(|d| now.saturating_duration_since(d) < STALE);
    (TOKEN.load(Ordering::Acquire) != 0 && drawing).then_some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_a_hold_and_its_release() {
        assert_eq!(register("stocks", "Stocks"), ID);
        assert_eq!(poll(ID), Some(false));
        assert_eq!(overlay(ID, true), Err(Refused::Closed));
        FOCUS.store(true, Ordering::Release);
        LAUNCH.store(true, Ordering::Release);
        assert_eq!(poll(ID), Some(true));
        assert_eq!(poll(ID), Some(false));
        assert_eq!(overlay(ID, true), Ok(()));
        assert_eq!(overlay(7, true), Err(Refused::Held));
        assert_eq!(state().token, ID);
        // Held, but nothing drawn yet: the pad is the title's.
        assert_eq!(back_to_title(), None);
        lock(&TIMES).drawn = Some(Instant::now());
        assert_eq!(back_to_title(), Some(false));
        lock(&TIMES).drawn = Instant::now().checked_sub(STALE * 2);
        assert_eq!(back_to_title(), None);
        lock(&TIMES).drawn = Some(Instant::now());
        assert_eq!(overlay(7, false), Err(Refused::Held));
        assert_eq!(overlay(ID, false), Ok(()));
        assert_eq!(back_to_title(), Some(true));
        assert_eq!(poll(9), None);
        // SAFETY: the text leaked by `register`.
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(label().cast()) }.to_str(), Ok("Stocks"));
        FOCUS.store(false, Ordering::Release);
        assert_eq!(back_to_title(), None);
    }
}
