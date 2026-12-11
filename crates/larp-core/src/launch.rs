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

/// [nvfix] A folder of the package's libraries (`dlss`, `fsr`): the variable `var` when set (the
/// package's `launch.ps1` sets it), else `sub` in [`program_dir`] when that folder is there. A
/// launcher that starts the package's program itself (VI Launcher with a release link) runs no
/// `launch.ps1`, and DLSS, FSR and frame generation were then off.
pub fn library_dir(var: &str, sub: &str) -> Option<String> {
    if let Some(dir) = std::env::var(var).ok().filter(|d| !d.trim().is_empty()) {
        return Some(dir);
    }
    let dir = program_dir()?.join(sub);
    dir.is_dir().then(|| dir.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_library_folder_is_found_beside_the_program() {
        // The test program's folder has no `no-such-folder`; the variable wins when set.
        assert_eq!(super::library_dir("LARP_TEST_UNSET_LIBRARY_DIR", "no-such-folder"), None);
        // SAFETY: this test alone reads the variable.
        unsafe { std::env::set_var("LARP_TEST_SET_LIBRARY_DIR", r"C:\x\fsr") };
        assert_eq!(super::library_dir("LARP_TEST_SET_LIBRARY_DIR", "deps").as_deref(), Some(r"C:\x\fsr"));
        // A folder beside the program is found: one made beside this test program.
        let dir = std::env::current_exe().unwrap().parent().unwrap().join("larp-test-library-dir");
        std::fs::create_dir_all(&dir).unwrap();
        let found = super::library_dir("LARP_TEST_UNSET_LIBRARY_DIR", "larp-test-library-dir");
        let _ = std::fs::remove_dir(&dir);
        assert_eq!(found.as_deref(), Some(&*dir.to_string_lossy()));
    }
}
