//! [nvfix] The files the title opens by name, once each, to `logs\files.log` in the package
//! (`%LOCALAPPDATA%\larp`): when (ms from the first), whether the title was paused or on a
//! menu then (`crate::mousehook`), and the path as the title gave it. For finding the pause
//! menu's layout among the title's archives, whose table of contents is encrypted on disk.
//! The hook: `apps/larp` `hooks.rs` `file_log` (`rage::fiDevice::GetDevice`).

use std::collections::HashSet;
use std::ffi::{CStr, c_char};
use std::io::Write;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

struct Log {
    seen: HashSet<Vec<u8>>,
    file: Option<std::fs::File>,
}

static LOG: LazyLock<Mutex<Log>> = LazyLock::new(|| {
    let file = std::env::var_os("LOCALAPPDATA")
        .map(|d| std::path::PathBuf::from(d).join("larp").join("logs").join("files.log"))
        .and_then(|path| std::fs::File::create(path).ok());
    Mutex::new(Log { seen: HashSet::new(), file })
});
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The longest path logged; past it the name is cut.
const LONGEST: usize = 512;

/// The line for `path`, opened `ms` in, with the title's pause state `paused`.
fn line(ms: u128, paused: &str, path: &[u8]) -> String {
    format!("{ms}\t{paused}\t{}\n", String::from_utf8_lossy(path))
}

/// The title asks for the device of `path`: logged the first time it is seen.
///
/// # Safety
/// `path` is null or a NUL-terminated string the title passed.
pub unsafe fn opened(path: *const c_char) {
    if path.is_null() {
        return;
    }
    // SAFETY: the title's NUL-terminated path.
    let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
    let bytes = &bytes[..bytes.len().min(LONGEST)];
    let ms = EPOCH.elapsed().as_millis();
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if log.file.is_none() || log.seen.contains(bytes) {
        return;
    }
    log.seen.insert(bytes.to_vec());
    let paused = crate::mousehook::menu_or_paused_cause().unwrap_or("-");
    let text = line(ms, paused, bytes);
    if let Some(f) = log.file.as_mut() {
        let _ = f.write_all(text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_time_state_and_path() {
        assert_eq!(line(1234, "hud_pause_menu", b"platform:/data/ui/x.xml"), "1234\thud_pause_menu\tplatform:/data/ui/x.xml\n");
    }

    #[test]
    fn a_null_path_is_passed_over() {
        // SAFETY: null is allowed.
        unsafe { opened(std::ptr::null()) };
    }
}
