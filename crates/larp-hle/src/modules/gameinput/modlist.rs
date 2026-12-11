//! [nvfix] Whether a mod's list overlay is open, as the mod itself tells it. Meritline (the
//! achievements mod) writes each open and close to its `achievements.log`
//! ("menu toggle: open=true", "menu closed by controller B"); the runner reads the lines added
//! during the run, so its close of the overlay (presses of B in the mod's XInput, see
//! `close_mod_overlays`) goes on until the mod says it closed, and is not sent to a closed one.
//! Without the log the state is unknown, and the close is two presses as before.

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

/// What the mod's log says of its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No log (no such mod, or it is elsewhere).
    Unknown,
    Open,
    Closed,
}

const UNKNOWN: u8 = 0;
const OPEN: u8 = 1;
const CLOSED: u8 = 2;

static STATE: AtomicU8 = AtomicU8::new(UNKNOWN);
static WATCH: Once = Once::new();

/// How often the log is looked at.
const EVERY: Duration = Duration::from_millis(40);

/// The list's state now (the log is watched from the first call on).
pub fn state() -> State {
    WATCH.call_once(|| {
        if let Some(path) = log_path() {
            let _ = std::thread::Builder::new()
                .name("larp: mod list state".into())
                .spawn(move || watch(path));
        }
    });
    match STATE.load(Ordering::Relaxed) {
        OPEN => State::Open,
        CLOSED => State::Closed,
        _ => State::Unknown,
    }
}

#[cfg(test)]
pub fn set_for_test(state: State) {
    WATCH.call_once(|| {});
    STATE.store(
        match state {
            State::Unknown => UNKNOWN,
            State::Open => OPEN,
            State::Closed => CLOSED,
        },
        Ordering::Relaxed,
    );
}

/// Meritline's log: in `VICTORY_ACH_DIR`, else `%LOCALAPPDATA%\victory\Achievements`.
fn log_path() -> Option<PathBuf> {
    let dir = std::env::var_os("VICTORY_ACH_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("victory").join("Achievements"))
        })?;
    Some(dir.join("achievements.log"))
}

/// What a line of the log says of the list, if anything.
pub fn said(line: &str) -> Option<bool> {
    if line.contains("menu toggle: open=true") {
        Some(true)
    } else if line.contains("menu toggle: open=false") || line.contains("menu closed") || line.contains("closed safely") {
        Some(false)
    } else {
        None
    }
}

/// Follows the lines added to the log from now on (earlier runs' are not this one's).
fn watch(path: PathBuf) {
    let mut at: Option<u64> = None;
    let mut rest = String::new();
    loop {
        if let Ok(mut file) = std::fs::File::open(&path) {
            let len = file.metadata().map(|m| m.len()).unwrap_or(0);
            let from = *at.get_or_insert_with(|| {
                // The list starts closed; from here on the log says.
                STATE.store(CLOSED, Ordering::Relaxed);
                len
            });
            let from = if len < from { 0 } else { from };
            if len > from && file.seek(SeekFrom::Start(from)).is_ok() {
                let mut bytes = Vec::new();
                if file.take(len - from).read_to_end(&mut bytes).is_ok() {
                    at = Some(from + bytes.len() as u64);
                    rest.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(end) = rest.find('\n') {
                        if let Some(open) = said(&rest[..end]) {
                            STATE.store(if open { OPEN } else { CLOSED }, Ordering::Relaxed);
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
    fn reads_meritlines_lines() {
        assert_eq!(said("[1796816246] menu toggle: open=true source=Xbox Guide"), Some(true));
        assert_eq!(said("[1796816248] menu closed by controller B"), Some(false));
        assert_eq!(said("[1] menu toggle: open=false source=keyboard"), Some(false));
        assert_eq!(said("[1] menu render unavailable; closed safely"), Some(false));
        assert_eq!(said("[1] menu present result=true"), None);
    }
}
