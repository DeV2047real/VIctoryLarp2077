//! [nvfix] Whether Homestead's page (its directory, opened from its row in the pause menu) is up,
//! as Homestead's own log says ("directory: opened", "directory: back to pause"). While it is,
//! the pad's Back (B, Circle) is Homestead's alone: the title does not see it, so it takes the
//! page back to the pause menu and does not close the pause menu too. Options still goes to the
//! title (Resume, as in the title's own pages). The log is the one `homestead.dll` keeps beside
//! itself (`Homestead\homestead.log`); the runner's mod loader names it.

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static LOG: OnceLock<PathBuf> = OnceLock::new();
static OPEN: AtomicBool = AtomicBool::new(false);
static HOLDING: AtomicBool = AtomicBool::new(false);
/// Homestead has said whether its pause-menu hook is in ("directory: native menu installed", or that it found no
/// entry for it).
static MENU_SETTLED: AtomicBool = AtomicBool::new(false);
/// Homestead's page is rc25's own, in the pause menu ("directory: native menu installed"): its pad
/// is remapped (`page_buttons`). A later Homestead has its own tabs on LB and RB.
static NATIVE_PAGE: AtomicBool = AtomicBool::new(false);
/// Homestead's menu is up, as its log says (whatever the title does).
static LOG_OPEN: AtomicBool = AtomicBool::new(false);
/// Homestead's menu was asked for over the title's pause menu (the runner's row), when, and
/// whether it has come up since: the pad and the keys are Homestead's alone until it closes (or
/// has not come up in time, or the title is playing again), but for Options.
static OVER_PAUSE: std::sync::Mutex<Option<(std::time::Instant, bool)>> = std::sync::Mutex::new(None);
/// How long the row's request waits for Homestead's menu to come up.
const OVER_PAUSE_WAIT: Duration = Duration::from_millis(4000);
/// The folder of the owners' records Homestead's log names (its settings are there).
static RECORDS: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Homestead's menu is up, as its log says.
pub fn log_open() -> bool {
    LOG_OPEN.load(Ordering::Relaxed)
}

/// Homestead's menu is (or is no longer) asked for over the title's pause menu, from the runner's row.
pub fn set_over_pause(on: bool) {
    *OVER_PAUSE.lock().unwrap_or_else(|e| e.into_inner()) = on.then(|| (std::time::Instant::now(), false));
}

/// Whether the pad and the keys are Homestead's alone, its menu over the title's pause menu (or on
/// its way there).
pub fn over_pause() -> bool {
    let mut g = OVER_PAUSE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((at, seen)) = *g else { return false };
    let up = LOG_OPEN.load(Ordering::Relaxed);
    let on = crate::mouselook::menu_or_paused().is_some() && (up || (!seen && at.elapsed() < OVER_PAUSE_WAIT));
    *g = on.then_some((at, seen || up));
    on
}

/// The folder of the owners' records, as Homestead's log names it.
pub fn records() -> Option<PathBuf> {
    RECORDS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// How often the log is looked at.
const EVERY: Duration = Duration::from_millis(30);

/// Homestead was loaded with its log here: followed from now on.
pub fn watch_log(path: PathBuf) {
    if LOG.set(path.clone()).is_ok() {
        // From the log's end before Homestead loads: its first lines (and its pause hook's) are read.
        let from = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let _ = std::thread::Builder::new().name("larp: homestead page".into()).spawn(move || watch(path, from));
    }
}

/// Waits (at most `limit`) for Homestead to hook the pause menu's input routing, where it is loaded: it hooks it only
/// while the function is still the title's own, and gives up its row in the pause menu when another hook is there
/// first. The runner's hook goes in front of Homestead's after it. Whether Homestead said it is done.
pub fn wait_for_menu(limit: Duration) -> bool {
    if LOG.get().is_none() {
        return true;
    }
    let until = std::time::Instant::now() + limit;
    while !MENU_SETTLED.load(Ordering::Acquire) {
        if std::time::Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

// ---- the pad on Homestead's page

/// XInput's `wButtons` bits Homestead's page reads.
const LB: u16 = 0x0100;
const RB: u16 = 0x0200;
const X: u16 = 0x4000;
/// How long each made-up button state lasts: a few of the page's frames, so it sees each one.
const STEP: Duration = Duration::from_millis(50);
/// L1: Homestead has no previous-tab action, only X's next tab; with its four tabs, three of them.
const PREVIOUS_TAB: &[u16] = &[X, 0, X, 0, X, 0];
/// The page just opened from the pad: R1 then L1, a page on and a page back (no change whether its lists stop at their
/// ends or go round), and the page shows the pad's prompts, which it does from its first pad action.
const PAD_PROMPTS: &[u16] = &[RB, 0, LB, 0];
/// How recent a pad press makes the pad the device in use when the page opens.
const PAD_RECENT: Duration = Duration::from_secs(5);

/// The page's own handling of the pad, remapped as the pause menu's pages have it.
#[derive(Default)]
pub struct Remap {
    was_open: bool,
    held: u16,
    script: Option<(&'static [u16], std::time::Instant)>,
}

impl Remap {
    /// The buttons Homestead's page gets for `real` at `now`, with the page `open` and the pad in use lately
    /// (`pad_recent`): L1 and R1 are the previous and next tab (R2 nothing of its own), and an opening from the pad
    /// shows the pad's prompts at once. Closed, the buttons as they are.
    pub fn buttons(&mut self, real: u16, open: bool, pad_recent: bool, now: std::time::Instant) -> u16 {
        if !open {
            self.was_open = false;
            self.script = None;
            self.held = real;
            return real;
        }
        let pressed = real & !self.held;
        self.held = real;
        if !self.was_open {
            self.was_open = true;
            // The press that opened the page is not one of the page's.
            if pad_recent {
                self.script = Some((PAD_PROMPTS, now));
            }
        } else if pressed & LB != 0 {
            self.script = Some((PREVIOUS_TAB, now));
        }
        let mut out = real & !(LB | RB);
        if real & RB != 0 {
            out |= X;
        }
        if let Some((steps, from)) = self.script {
            let step = (now.saturating_duration_since(from).as_millis() / STEP.as_millis()) as usize;
            match steps.get(step) {
                Some(&b) => out = (out & !X) | b,
                None => self.script = None,
            }
        }
        out
    }
}

/// [`Remap::buttons`] for the one page there is.
pub fn page_buttons(real: u16) -> u16 {
    static REMAP: std::sync::Mutex<Option<Remap>> = std::sync::Mutex::new(None);
    let mut g = REMAP.lock().unwrap_or_else(|e| e.into_inner());
    if !NATIVE_PAGE.load(Ordering::Relaxed) {
        return real;
    }
    let pad = super::pad_used_within(PAD_RECENT);
    g.get_or_insert_with(Remap::default).buttons(real, page_open(), pad, std::time::Instant::now())
}

/// A line of Homestead's log says its pause-menu hook is settled (in, or none to be had). A
/// Homestead with no pause-menu hook of its own says its script tick is in instead.
fn menu_settled(line: &str) -> bool {
    line.contains("script tick installed")
        || line
            .split_once("directory: ")
            .is_some_and(|(_, rest)| rest.starts_with("native menu installed") || rest.starts_with("no native entry"))
}

/// Homestead's page is up (and the title still paused under it).
pub fn page_open() -> bool {
    OPEN.load(Ordering::Relaxed) && crate::mouselook::menu_or_paused().is_some()
}

/// Takes `back` out of the buttons the title sees while Homestead's page is up, and while a press
/// made there is held (the page closes on the press; its release is the page's too).
pub fn hold_back_from_title(buttons: &mut u32, back: u32) {
    if OPEN.load(Ordering::Relaxed) && crate::mouselook::menu_or_paused().is_none() {
        // The title went back to play (Options: Resume) with the page up; it is gone with it.
        OPEN.store(false, Ordering::Relaxed);
    }
    let pressed = *buttons & back != 0;
    let hold = pressed && (HOLDING.load(Ordering::Relaxed) || page_open());
    HOLDING.store(hold, Ordering::Relaxed);
    if hold {
        *buttons &= !back;
    }
}

/// What a line of Homestead's log says of its page, if anything.
pub fn said(line: &str) -> Option<bool> {
    let rest = line.split_once("directory: ")?.1;
    if rest.starts_with("opened") {
        Some(true)
    } else if ["back to pause", "closed", "unavailable", "still paused after Escape"].iter().any(|s| rest.starts_with(s)) {
        Some(false)
    } else {
        None
    }
}

/// Follows the lines added to the log from now on.
fn watch(path: PathBuf, from: u64) {
    let mut at: Option<u64> = Some(from);
    let mut rest = String::new();
    loop {
        if let Ok(mut file) = std::fs::File::open(&path) {
            let len = file.metadata().map(|m| m.len()).unwrap_or(0);
            let from = *at.get_or_insert(len);
            let from = if len < from { 0 } else { from };
            if len > from && file.seek(SeekFrom::Start(from)).is_ok() {
                let mut bytes = Vec::new();
                if file.take(len - from).read_to_end(&mut bytes).is_ok() {
                    at = Some(from + bytes.len() as u64);
                    rest.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(end) = rest.find('\n') {
                        let line = &rest[..end];
                        if menu_settled(line) {
                            MENU_SETTLED.store(true, Ordering::Release);
                        }
                        if line.contains("directory: native menu installed") {
                            NATIVE_PAGE.store(true, Ordering::Relaxed);
                        }
                        if let Some((_, dir)) = line.split_once("owners' records in ") {
                            *RECORDS.lock().unwrap_or_else(|e| e.into_inner()) = Some(PathBuf::from(dir.trim()));
                        }
                        if let Some(open) = said(line) {
                            OPEN.store(open, Ordering::Relaxed);
                            LOG_OPEN.store(open, Ordering::Relaxed);
                        }
                        rest.drain(..=end);
                    }
                }
            } else {
                at = Some(from);
            }
        }
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::{LB, RB, Remap, STEP, X};

    #[test]
    fn l1_and_r1_are_the_tabs_on_the_page() {
        let t = std::time::Instant::now();
        let mut r = Remap::default();
        assert_eq!(r.buttons(0, true, false, t), 0);
        // R1 is X while held; R2 nothing of its own (the triggers are not buttons here).
        assert_eq!(r.buttons(RB, true, false, t), X);
        assert_eq!(r.buttons(0, true, false, t), 0);
        // L1: three taps of X, a step each, then nothing.
        let seen: Vec<u16> = (0..7).map(|i| r.buttons(if i == 0 { LB } else { 0 }, true, false, t + STEP * i)).collect();
        assert_eq!(seen, [X, 0, X, 0, X, 0, 0]);
        // Closed: as they are.
        assert_eq!(r.buttons(LB | RB, false, false, t), LB | RB);
    }

    #[test]
    fn opening_from_the_pad_nudges_a_page_on_and_back() {
        let t = std::time::Instant::now();
        let mut r = Remap::default();
        let seen: Vec<u16> = (0..5).map(|i| r.buttons(0, true, true, t + STEP * i)).collect();
        assert_eq!(seen, [RB, 0, LB, 0, 0]);
        let mut k = Remap::default();
        assert_eq!(k.buttons(0, true, false, t), 0);
    }

    #[test]
    fn the_press_held_at_opening_is_no_previous_tab() {
        let t = std::time::Instant::now();
        let mut r = Remap::default();
        assert_eq!(r.buttons(LB, false, false, t), LB);
        assert_eq!(r.buttons(LB, true, false, t), 0);
        assert_eq!(r.buttons(LB, true, false, t + STEP), 0);
    }

    use super::{menu_settled, said};

    #[test]
    fn reads_homesteads_lines() {
        assert_eq!(said("[  377.089] directory: opened, 33 properties, balance verified true"), Some(true));
        assert_eq!(said("[  419.971] directory: back to pause"), Some(false));
        // 0.4.0 says "closed" where rc25 said "back to pause": its page is down, Back the title's again.
        assert_eq!(said("[  825.638] directory: closed"), Some(false));
        assert_eq!(said("[  755.056] directory: opened Wheel, 34 properties, at one false, balance verified true"), Some(true));
        assert_eq!(said("[  542.306] directory: unavailable, paused false, focused true, clear true, free true"), Some(false));
        assert_eq!(said("[  377.084] directory: selected"), None);
        assert_eq!(said("[    0.565] directory: native menu installed"), None);
        assert!(menu_settled("[    0.565] directory: native menu installed"));
        assert!(menu_settled("[    1.119] directory: no native entry (unknown UI entry 22bee30). Pause in free roam and press H."));
        assert!(!menu_settled("[  333.213] directory: native row after Settings (133718 bytes)"));
    }
}
