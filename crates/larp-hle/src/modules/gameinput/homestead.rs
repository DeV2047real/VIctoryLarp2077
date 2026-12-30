//! [nvfix] Whether Homestead's menu (its directory or its wheel) is up, as Homestead's own log
//! says ("directory: opened", "directory: closed"). The log is the one `homestead.dll` keeps
//! beside itself (`Homestead\homestead.log`); the runner's mod loader names it.

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static LOG: OnceLock<PathBuf> = OnceLock::new();
/// Homestead's menu is up, as its log says.
static LOG_OPEN: AtomicBool = AtomicBool::new(false);

/// Homestead's menu is up, as its log says.
pub fn log_open() -> bool {
    LOG_OPEN.load(Ordering::Relaxed)
}

/// Homestead is loaded (its log is followed).
pub fn loaded() -> bool {
    LOG.get().is_some()
}

/// How often the log is looked at.
const EVERY: Duration = Duration::from_millis(30);

/// Homestead was loaded with its log here: followed from now on.
pub fn watch_log(path: PathBuf) {
    if LOG.set(path.clone()).is_ok() {
        // From the log's end before Homestead loads.
        let from = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let _ = std::thread::Builder::new().name("larp: homestead log".into()).spawn(move || watch(path, from));
    }
}

/// What a line of Homestead's log says of its menu, if anything.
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
                        if let Some(open) = said(&rest[..end]) {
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
    use super::said;

    #[test]
    fn reads_homesteads_lines() {
        assert_eq!(said("[  379.080] directory: closed"), Some(false));
        assert_eq!(said("[  386.875] directory: opened Wheel, 38 properties, at one false, balance verified true"), Some(true));
        assert_eq!(said("[  362.966] directory: opened Menu, 38 properties, at one false, balance verified true"), Some(true));
        assert_eq!(said("[  542.306] directory: unavailable, paused false, focused true, clear true, free true"), Some(false));
        assert_eq!(said("[  377.084] directory: selected"), None);
    }
}
