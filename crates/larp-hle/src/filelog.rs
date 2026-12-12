//! [nvfix] The files the title opens by name, once each, to `logs\files.log` in the build's
//! data folder (`LARP_DATA_DIR`, which VI Launcher sets per build), or in the package
//! (`%LOCALAPPDATA%\larp`) without one: when (ms from the first), whether the title was paused
//! or on a menu then (`crate::mousehook`), and the path as the title gave it. For finding the pause
//! menu's layout among the title's archives, whose table of contents is encrypted on disk.
//! The hook: `apps/larp` `hooks.rs` `file_log` (`rage::fiDevice::GetDevice`).
//!
//! The title also opens data it has already unpacked as `memory:$<address>,<length>,0:`, with
//! no name: the pause menu's files come this way. Those opened while paused or on a menu
//! (not while loading) are copied to `logs\files\<ms>_<length>.bin`, up to [`DUMP_LIMIT`]
//! bytes in all, and their log line ends with `\tsaved`. The UI's own files (layouts and movies,
//! [`is_ui`]) are copied whenever they are opened, each content once: the settings screen is
//! read while the title loads, before any menu.

use std::collections::HashSet;
use std::ffi::{CStr, c_char};
use std::io::Write;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

struct Log {
    seen: HashSet<Vec<u8>>,
    file: Option<std::fs::File>,
    dir: Option<std::path::PathBuf>,
    dumped: usize,
    /// The contents of the UI files copied (their hash and length).
    ui: HashSet<(u64, usize)>,
}

static LOG: LazyLock<Mutex<Log>> = LazyLock::new(|| {
    let logs = std::env::var_os("LARP_DATA_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| std::path::PathBuf::from(d).join("logs"))
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("larp").join("logs")))
        .filter(|l| std::fs::create_dir_all(l).is_ok());
    let file = logs.as_ref().and_then(|l| std::fs::File::create(l.join("files.log")).ok());
    let dir = logs.map(|l| l.join("files")).filter(|d| {
        // A fresh folder each run: the old copies go first.
        let _ = std::fs::remove_dir_all(d);
        std::fs::create_dir_all(d).is_ok()
    });
    Mutex::new(Log { seen: HashSet::new(), file, dir, dumped: 0, ui: HashSet::new() })
});

/// The most bytes copied to `logs\\files` in one run.
const DUMP_LIMIT: usize = 256 << 20;
/// The largest single in-memory file copied.
const DUMP_LARGEST: usize = 32 << 20;

/// Whether a file that begins with `head` is the UI's: a layout (`RBF0`) or a movie (`GFX`).
fn is_ui(head: &[u8]) -> bool {
    head.starts_with(b"RBF0") || head.starts_with(b"GFX")
}

fn hash(data: &[u8]) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut h = DefaultHasher::new();
    h.write(data);
    h.finish()
}

/// The address and length in `memory:$<address hex>,<length>,...`.
fn memory_file(path: &[u8]) -> Option<(usize, usize)> {
    let rest = std::str::from_utf8(path.strip_prefix(b"memory:$")?).ok()?;
    let mut parts = rest.split(',');
    let at = usize::from_str_radix(parts.next()?, 16).ok()?;
    let len = parts.next()?.parse::<usize>().ok()?;
    (at != 0 && len != 0).then_some((at, len))
}

/// `len` bytes at `at`, read through the kernel: `None` where not all are readable.
fn copy(at: usize, len: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out = vec![0u8; len];
    let mut done = 0usize;
    // SAFETY: into our vector of that length; the kernel checks the source.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const std::ffi::c_void, out.as_mut_ptr().cast(), len, &mut done) };
    (ok != 0 && done == len).then_some(out)
}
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
    let mut text = line(ms, paused, bytes);
    let on_menu = paused != "no_local_player" && paused != "-";
    if let Some((at, len)) = memory_file(bytes)
        && len <= DUMP_LARGEST
        && log.dumped + len <= DUMP_LIMIT
        && let ui = len >= 4 && copy(at, 4).is_some_and(|head| is_ui(&head))
        && (on_menu || ui)
        && let Some(dir) = log.dir.clone()
        && let Some(data) = copy(at, len)
        && (!ui || log.ui.insert((hash(&data), len)))
        && std::fs::write(dir.join(format!("{ms}_{len}.bin")), &data).is_ok()
    {
        log.dumped += len;
        text.insert_str(text.len() - 1, "\tsaved");
    }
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
    fn memory_files_give_their_address_and_length() {
        assert_eq!(memory_file(b"memory:$0000000EBC9EB000,8711,0:"), Some((0xE_BC9E_B000, 8711)));
        assert_eq!(memory_file(b"common:/data/x.meta"), None);
        assert_eq!(memory_file(b"memory:$0,5,0:"), None);
    }

    #[test]
    fn the_ui_s_files_are_known_by_their_first_bytes() {
        assert!(is_ui(b"RBF0") && is_ui(b"GFX\x0b"));
        assert!(!is_ui(b"PAMH") && !is_ui(b"{\"$0"));
    }

    #[test]
    fn copies_read_our_own_memory_and_refuse_unmapped() {
        let data = [1u8, 2, 3, 4];
        assert_eq!(copy(data.as_ptr() as usize, 4).as_deref(), Some(&data[..]));
        assert_eq!(copy(8, 4), None);
    }

    #[test]
    fn a_null_path_is_passed_over() {
        // SAFETY: null is allowed.
        unsafe { opened(std::ptr::null()) };
    }
}
