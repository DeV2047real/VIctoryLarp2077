//! [nvfix] How this program was started, where that differs from its own command line and
//! folder: `victory.exe` started by a launcher from a build folder runs the game itself, with
//! the arguments and environment the package's `launch.ps1` gave (apps/larp/src/play.rs), so
//! the game's window is the launcher's own program's (VI Launcher follows that program's window).

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::OnceLock;

/// The folder of the package's programs and files (`SDL3.dll`, `shader-replace`, `mods`, ...),
/// where it is not this program's own folder.
pub const PROGRAM_DIR: &str = "LARP_PROGRAM_DIR";

static ARGS: OnceLock<Vec<OsString>> = OnceLock::new();

/// The arguments the run was given in place of this program's own (without the program).
pub fn set_args(args: Vec<OsString>) {
    let _ = ARGS.set(args);
}

/// The run's arguments, without the program: [`set_args`]'s, else the command line's.
pub fn args_os() -> Vec<OsString> {
    ARGS.get().cloned().unwrap_or_else(|| std::env::args_os().skip(1).collect())
}

/// The folder the package's files are looked for in: [`PROGRAM_DIR`] when set, else this
/// program's own folder.
pub fn program_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(PROGRAM_DIR).filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::current_exe().ok()?.parent().map(PathBuf::from)
}
