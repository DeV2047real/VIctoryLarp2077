//! The classic page in the game: what the painter hook (`hs040`) and the pad (`mods::xinput`) share.
//! The page 0.4.0 last drew, its picture with rc25's look, and 0.4.0's window, found as the
//! painter's thread's visible window the size of its canvas; while that window is up, the pad is
//! rc25's (`pad`). A change of ours alone (the order button's focus, a column's) is drawn and shown in the window
//! at once, as 0.4.0 has nothing new to draw.

use super::pad::{Pad, State};
use super::paint::{draw, Pictures};
use super::sound::{play, Cue};
use super::{Cols, Page};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Default)]
struct Shown {
    pictures: Pictures,
    /// The page 0.4.0 shows, and the one drawn (they differ on the way to a tab, `over_canvas`).
    page: Option<Page>,
    drawn: Option<Page>,
    order: bool,
    /// The pad's two columns' focus, as drawn.
    cols: Option<Cols>,
    /// How many of 0.4.0's car photos were kept when drawn (a new one is drawn as it comes).
    photos: usize,
    /// The tab lit in the header ahead of 0.4.0's page (L1 or R1 on the way), as drawn.
    heading: Option<usize>,
    picture: Vec<u32>,
    size: (usize, usize),
    pad: Pad,
    /// A press 0.4.0 was given, its cue, when, and the page as it was: the cue is played once the
    /// page shows a change (`over_canvas`), or dropped after `CUE_WAIT`.
    cue: Option<(Cue, Instant, Page)>,
}

/// How long a press's cue waits for 0.4.0's page to change.
const CUE_WAIT: std::time::Duration = std::time::Duration::from_millis(600);
/// The help 0.4.0 shows once a property is bought.
const BOUGHT: &str = "The keys are yours";

/// `page` as far as a sound goes: what 0.4.0 has chosen on Vehicles (and its label and help) moves
/// as the pad learns its grid, unseen.
fn heard(page: &Page) -> Page {
    let vehicles = matches!(page.body, super::Body::Vehicles(_));
    Page {
        pick: None,
        chosen: if vehicles { String::new() } else { page.chosen.clone() },
        help: if vehicles { String::new() } else { page.help.clone() },
        ..page.clone()
    }
}

// SAFETY: GDI+ images kept by address, used only under the lock.
unsafe impl Send for Shown {}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
/// When the pause menu's Homestead row asked for 0.4.0's menu (`open`).
static OPENING: Mutex<Option<Instant>> = Mutex::new(None);
/// How long 0.4.0 is shown both sticks pressed for its menu. Its shortcut (`FUN_180344e70`) opens
/// the menu only once both have been held 650 ms with the game in front; a shorter press does
/// nothing, so the hold has room for a slow script tick on top.
const OPEN_HOLD: std::time::Duration = std::time::Duration::from_millis(900);
/// The sticks let go between holds, so 0.4.0 takes the next as a new one.
const OPEN_GAP: std::time::Duration = std::time::Duration::from_millis(250);
/// Holds tried before the row's request is given up (each one when the last opened nothing).
const OPEN_TRIES: u32 = 3;
/// The sticks' buttons in XInput.
const STICKS: u16 = 0x0040 | 0x0080;

/// 0.4.0's menu asked for (the pause menu's Homestead row): its own "open" event is given it
/// (`hs040::open_menu`) on the next pad read, or, where that cannot be done, it sees both sticks
/// pressed a moment, as when they are held and let go. Whether it was asked (always).
pub fn open() -> bool {
    let now = Instant::now();
    *OPENING.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    *FROM_PAUSE.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, false));
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    true
}

/// When 0.4.0 was last given its "open" event for the row's request.
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
/// How long an "open" event given is waited on before it is given again.
const ASK_AGAIN: std::time::Duration = std::time::Duration::from_millis(1200);

/// The pause menu's row asked for 0.4.0's menu (when), and whether it has come up since.
static FROM_PAUSE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
/// How long the row's request waits for the menu to come up.
const FROM_PAUSE_WAIT: std::time::Duration = std::time::Duration::from_millis(4000);

/// Whether 0.4.0 is to take the game as not paused: from the row's press until the menu it opened
/// is closed again (or has not come up in time). 0.4.0 opens nothing while the game is paused.
pub fn from_pause() -> bool {
    let mut g = FROM_PAUSE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((at, seen)) = *g else { return false };
    let up = menu_up();
    let on = up || (!seen && at.elapsed() < FROM_PAUSE_WAIT);
    if up && !seen {
        tracing::info!(after_ms = at.elapsed().as_millis() as u64, "homestead 0.4.0: its menu came up for the pause menu's row");
    } else if !on && seen {
        tracing::info!("homestead 0.4.0: its menu from the pause menu's row closed");
    } else if !on {
        tracing::warn!("homestead 0.4.0: its menu did not come up for the pause menu's row");
    }
    *g = on.then_some((at, seen || up));
    on
}

/// Whether 0.4.0's menu is up, or on its way up for the pause menu's row (its window not shown yet).
pub fn menu_up_or_coming() -> bool {
    let asked = FROM_PAUSE.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|(at, seen)| !seen && at.elapsed() < FROM_PAUSE_WAIT);
    asked || menu_up()
}

/// Whether 0.4.0 is being shown both sticks for `open` (held `OPEN_HOLD`, let go `OPEN_GAP`, up
/// to `OPEN_TRIES` times, until its menu is up), where its own "open" event could not be given.
fn opening() -> bool {
    let mut g = OPENING.lock().unwrap_or_else(|e| e.into_inner());
    let up = menu_up();
    let held = match *g {
        None => None,
        Some(at) => hold_at(at.elapsed(), up),
    };
    if held.is_none() {
        *g = None;
        crate::mods::hs040::quick_hold(false);
        return false;
    }
    // Its own event first: given once, and again only after a while without the menu.
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if asked.is_some_and(|t| t.elapsed() < ASK_AGAIN) {
        return false;
    }
    if crate::mods::hs040::open_menu() {
        *asked = Some(Instant::now());
        return false;
    }
    // While the row's request lasts, 0.4.0 takes the sticks at once (no 650 ms hold).
    crate::mods::hs040::quick_hold(true);
    held.unwrap_or(false)
}

/// `elapsed` since the row's press: whether both sticks are held then, or `None` once the request
/// is over (the menu up, or every try made).
fn hold_at(elapsed: std::time::Duration, up: bool) -> Option<bool> {
    let each = OPEN_HOLD + OPEN_GAP;
    if up || elapsed >= each * OPEN_TRIES {
        return None;
    }
    let into = elapsed.as_nanos() % each.as_nanos();
    Some(into < OPEN_HOLD.as_nanos())
}
/// The thread 0.4.0 draws its menu on.
static PAINTER_THREAD: AtomicU32 = AtomicU32::new(0);

fn shown<R>(f: impl FnOnce(&mut Shown) -> R) -> R {
    let mut g = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Shown::default))
}

/// `page` drawn with rc25's look over the canvas 0.4.0 just drew (`len` pixels at `pixels`,
/// `width` x `height`). `None`: 0.4.0 is between pages; the last stands in.
///
/// # Safety
/// `pixels` is 0.4.0's canvas, `len` writable pixels, on the thread that drew it.
pub unsafe fn over_canvas(page: Option<Page>, pixels: *mut u32, len: usize, width: usize, height: usize) {
    // SAFETY: a plain call.
    PAINTER_THREAD.store(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }, Ordering::Relaxed);
    shown(|s| {
        let page = page.or_else(|| s.page.clone());
        let Some(page) = page else { return };
        let bought = page.help.starts_with(BOUGHT) && s.page.as_ref().is_none_or(|p| !p.help.starts_with(BOUGHT));
        if bought {
            s.cue = None;
            play(Cue::Buy);
        } else if let Some((cue, at, was)) = &s.cue {
            if at.elapsed() >= CUE_WAIT {
                s.cue = None;
            } else if heard(&page) != *was {
                play(*cue);
                s.cue = None;
            }
        }
        s.page = Some(page.clone());
        // On the way to the tab L1 or R1 chose, or to the choice the D-pad chose, the pages 0.4.0
        // passes are not shown: the last stands, with the tab on the way lit at once.
        let passing = s.pad.heading().is_some_and(|to| super::top_tab(&page) != Some(to)) || s.pad.passing_button(&page);
        let shown = match (&s.drawn, passing) {
            (Some(d), true) => d.clone(),
            _ => page,
        };
        let heading = s.pad.heading().filter(|to| super::top_tab(&shown) != Some(*to));
        let order = s.pad.order_focused();
        let cols = s.pad.cols();
        let photos = super::photos::generation();
        let stale = s.drawn.as_ref() != Some(&shown) || s.order != order || s.heading != heading || s.cols != cols || s.photos != photos;
        let fits = s.size == (width, height) && s.picture.len() == len;
        if !fits || stale {
            s.picture.resize(len, 0);
            if !draw(&shown, &mut s.picture, width, height, &mut s.pictures, order, heading, cols.as_ref()) {
                return;
            }
            s.size = (width, height);
            s.drawn = Some(shown);
            s.order = order;
            s.cols = cols;
            s.photos = photos;
            s.heading = heading;
        }
        // SAFETY: the caller's canvas, `len` pixels.
        unsafe { std::ptr::copy_nonoverlapping(s.picture.as_ptr(), pixels, len) };
    });
}

/// Whether 0.4.0's menu is up.
pub fn menu_up() -> bool {
    menu_window().is_some()
}

/// 0.4.0's menu window, if it is up: the painter's thread's visible window as wide as half the screen or more.
fn menu_window() -> Option<HWND> {
    let thread = PAINTER_THREAD.load(Ordering::Relaxed);
    if thread == 0 {
        return None;
    }
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> i32 {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: a window the system enumerates; `found` is ours.
        unsafe {
            if IsWindowVisible(hwnd) != 0 && GetWindowRect(hwnd, &mut r) != 0 && r.right - r.left >= GetSystemMetrics(SM_CXSCREEN) / 2 {
                *(found as *mut HWND) = hwnd;
                return 0;
            }
        }
        1
    }
    let mut found: HWND = std::ptr::null_mut();
    // SAFETY: `found` outlives the enumeration.
    unsafe { EnumThreadWindows(thread, Some(each), &mut found as *mut HWND as LPARAM) };
    (!found.is_null()).then_some(found)
}

/// The XInput state at `out` (16 bytes, as XInput filled it for 0.4.0), made rc25's pad's while
/// 0.4.0's menu is up. False: it is not up and the state was left alone.
///
/// # Safety
/// `out` is an `XINPUT_STATE` just filled.
pub unsafe fn pad(out: *mut u8) -> bool {
    let window = menu_window();
    // SAFETY: the caller's XINPUT_STATE.
    let real = unsafe {
        State {
            buttons: out.add(4).cast::<u16>().read_unaligned(),
            lt: out.add(6).read(),
            rt: out.add(7).read(),
            lx: out.add(8).cast::<i16>().read_unaligned(),
            ly: out.add(10).cast::<i16>().read_unaligned(),
        }
    };
    let (state, refocused) = shown(|s| {
        let page = window.and(s.page.clone());
        let before = (s.pad.order_focused(), s.pad.heading(), s.pad.cols());
        s.pad.layout = super::paint::buttons();
        let now = Instant::now();
        let state = s.pad.state(real, page.as_ref(), now);
        match (s.pad.take_cue(), &page) {
            (Some((cue, true)), Some(_)) => play(cue),
            (Some((cue, false)), Some(p)) => s.cue = Some((cue, now, heard(p))),
            _ => {}
        }
        // Our own change (the order button's focus, a tab chosen with L1 or R1) is shown at once.
        (state, before != (s.pad.order_focused(), s.pad.heading(), s.pad.cols()))
    });
    if window.is_some() {
        // Up: the player's own L3+R3 waits 0.4.0's 650 ms again.
        crate::mods::hs040::quick_hold(false);
    }
    if window.is_none() {
        // The menu closed: both sticks only from the pause menu's row, so the game keeps L3+R3 (Focus).
        let mut b = real.buttons;
        if opening() {
            b |= STICKS;
        } else if b & STICKS == STICKS {
            b &= !STICKS;
        }
        if b == real.buttons {
            return false;
        }
        // SAFETY: the caller's XINPUT_STATE.
        unsafe { out.add(4).cast::<u16>().write_unaligned(b) };
        return true;
    }
    // SAFETY: the caller's XINPUT_STATE.
    unsafe {
        out.add(4).cast::<u16>().write_unaligned(state.buttons);
        out.add(6).write(state.lt);
        out.add(7).write(state.rt);
        out.add(8).cast::<i16>().write_unaligned(state.lx);
        out.add(10).cast::<i16>().write_unaligned(state.ly);
        out.add(12).cast::<i16>().write_unaligned(0);
        out.add(14).cast::<i16>().write_unaligned(0);
    }
    if refocused && let Some(w) = window {
        redraw(w);
    }
    true
}

/// The page drawn again with our focus and put in 0.4.0's window as it stands.
fn redraw(window: HWND) {
    shown(|s| {
        let (w, h) = s.size;
        let Some(page) = s.drawn.clone().or_else(|| s.page.clone()) else { return };
        if w == 0 || h == 0 {
            return;
        }
        let order = s.pad.order_focused();
        let cols = s.pad.cols();
        let heading = s.pad.heading().filter(|to| super::top_tab(&page) != Some(*to));
        s.picture.resize(w * h, 0);
        if !draw(&page, &mut s.picture, w, h, &mut s.pictures, order, heading, cols.as_ref()) {
            return;
        }
        s.order = order;
        s.cols = cols;
        s.heading = heading;
        // SAFETY: GDI objects made and freed here; a top-down 32-bit DIB of the picture's size.
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w as i32;
            info.bmiHeader.biHeight = -(h as i32);
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if !dib.is_null() && !bits.is_null() {
                std::ptr::copy_nonoverlapping(s.picture.as_ptr(), bits.cast::<u32>(), w * h);
                let old = SelectObject(dc, dib as HGDIOBJ);
                let size = SIZE { cx: w as i32, cy: h as i32 };
                let from = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                UpdateLayeredWindow(window, screen, std::ptr::null(), &size, dc, &from, 0, &blend, ULW_ALPHA);
                SelectObject(dc, old);
                DeleteObject(dib as HGDIOBJ);
            }
            DeleteDC(dc);
            ReleaseDC(std::ptr::null_mut(), screen);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_row_holds_both_sticks_lets_go_and_tries_again_until_the_menu_is_up() {
        let ms = Duration::from_millis;
        assert_eq!(hold_at(ms(0), false), Some(true));
        assert_eq!(hold_at(ms(899), false), Some(true));
        assert_eq!(hold_at(ms(900), false), Some(false));
        assert_eq!(hold_at(ms(1149), false), Some(false));
        assert_eq!(hold_at(ms(1150), false), Some(true));
        assert_eq!(hold_at(ms(2300), false), Some(true));
        assert_eq!(hold_at(ms(3449), false), Some(false));
        assert_eq!(hold_at(ms(3450), false), None);
        assert_eq!(hold_at(ms(500), true), None);
        assert!(each_try_fits_the_wait());
    }

    fn each_try_fits_the_wait() -> bool {
        (OPEN_HOLD + OPEN_GAP) * OPEN_TRIES < FROM_PAUSE_WAIT
    }
}
