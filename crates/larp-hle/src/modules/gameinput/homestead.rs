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

/// How often the log is looked at.
const EVERY: Duration = Duration::from_millis(30);

/// Homestead was loaded with its log here: followed from now on.
pub fn watch_log(path: PathBuf) {
    if LOG.set(path.clone()).is_ok() {
        let _ = std::thread::Builder::new().name("larp: homestead page".into()).spawn(move || watch(path));
    }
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
    } else if ["back to pause", "unavailable", "still paused after Escape"].iter().any(|s| rest.starts_with(s)) {
        Some(false)
    } else {
        None
    }
}

/// Follows the lines added to the log from now on.
fn watch(path: PathBuf) {
    let mut at: Option<u64> = None;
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
                        if let Some(open) = said(&rest[..end]) {
                            OPEN.store(open, Ordering::Relaxed);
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
    use super::said;

    #[test]
    fn reads_homesteads_lines() {
        assert_eq!(said("[  377.089] directory: opened, 33 properties, balance verified true"), Some(true));
        assert_eq!(said("[  419.971] directory: back to pause"), Some(false));
        assert_eq!(said("[  542.306] directory: unavailable, paused false, focused true, clear true, free true"), Some(false));
        assert_eq!(said("[  377.084] directory: selected"), None);
        assert_eq!(said("[    0.565] directory: native menu installed"), None);
    }
}
