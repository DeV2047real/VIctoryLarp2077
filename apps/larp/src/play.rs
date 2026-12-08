//! `play`: start the game the way a release package does, from a program built anywhere.
//!
//! Launchers that build a runner from source (Americas Launcher's custom runners) look for
//! `target\release\victory.exe` and start it with `play` and their own options. larp runs from a
//! package instead: `bin\` holds the program beside Microsoft's D3D12 runtime, SDL3, the DLSS, FSR
//! and XeSS files and the replacement shaders, and `bin\launch.ps1` reads `options.ini` and
//! `game-dir.txt` and starts the game with the package's `cache\` and `data\`.
//!
//! So `play` puts this program into the package as `bin\victorylarp2077.exe` (when it differs) and
//! runs the package's `launch.ps1`, waiting for the game. The package is `%LOCALAPPDATA%\larp`, or
//! the folder `LARP_HOME` names: unpack a release zip there once. Options it does not know (a
//! launcher's resolution, DLSS or frame-generation flags) are ignored: `options.ini`, the
//! package's `launcher.cmd` and the F10 menu set those.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

const PROGRAM: &str = "victorylarp2077.exe";
const TITLE: &str = "game_scarlett_master.exe";

/// The arguments after `play` when this start asks for it: `play ...`, or nothing at all when the
/// program is named `victory.exe` (a double click).
pub fn requested() -> Option<Vec<OsString>> {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(first) if first == "play" => Some(args.collect()),
        None if own_stem().is_some_and(|s| s.eq_ignore_ascii_case("victory")) => Some(Vec::new()),
        _ => None,
    }
}

fn own_stem() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.file_stem()?.to_string_lossy().into_owned())
}

/// Runs the game; the exit code is the game's (1 when it could not start).
pub fn run(args: &[OsString]) -> i32 {
    match start(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Error: {e:#}");
            1
        }
    }
}

fn start(args: &[OsString]) -> anyhow::Result<i32> {
    use anyhow::{Context, bail};

    let home = home()?;
    let launch = home.join("bin").join("launch.ps1");
    if !launch.is_file() {
        bail!(
            "no VIctoryLarp2077 package in {}: unpack the release zip (VIctoryLarp2077-1.0.zip) there once \
             (its bin\\ folder holds the files the game needs beside the program), or name another \
             package folder with LARP_HOME",
            home.display()
        );
    }

    // This build into the package, beside the files it needs.
    let me = std::env::current_exe().context("this program's own path")?;
    let target = home.join("bin").join(PROGRAM);
    if !same_file(&me, &target) && !same_contents(&me, &target) {
        std::fs::copy(&me, &target).with_context(|| {
            format!("copying this build to {} (is the game still running?)", target.display())
        })?;
        println!("This build is now {}", target.display());
    }

    // The game's folder: named on the command line, the current folder, or the launcher's setting.
    let named = args
        .iter()
        .map(PathBuf::from)
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && p.is_file())
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let here = std::env::current_dir().ok().filter(|d| d.join(TITLE).is_file());
    let game_dir_txt = home.join("game-dir.txt");
    let found = named.or(here).or_else(americas_launcher_game_folder);
    match found {
        Some(dir) => {
            let dir = dir.to_string_lossy().trim_start_matches(r"\\?\").to_string();
            let old = std::fs::read_to_string(&game_dir_txt).unwrap_or_default();
            if old.lines().next().map(str::trim) != Some(dir.as_str()) {
                std::fs::write(&game_dir_txt, format!("{dir}\r\n"))
                    .with_context(|| format!("writing {}", game_dir_txt.display()))?;
            }
        }
        None if game_dir_txt.is_file() => {}
        None => bail!(
            "the game's folder is not known: pass the path of {TITLE}, start this from its folder, \
             or run configure.cmd in {}",
            home.display()
        ),
    }

    let flag = |names: &[&str]| args.iter().any(|a| names.iter().any(|n| a.eq_ignore_ascii_case(n)));
    let mut ps = Command::new("powershell.exe");
    ps.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(&launch);
    if flag(&["--series-s", "-SeriesS", "series-s"]) {
        ps.arg("-SeriesS");
    }
    if flag(&["--intro", "-Intro"]) {
        ps.arg("-Intro");
    }
    ps.current_dir(&home);

    // Stopping this program (a launcher's Stop button) also ends the game it started.
    #[cfg(windows)]
    kill_children_with_me();

    let status = ps.status().context("starting powershell.exe for bin\\launch.ps1")?;
    Ok(status.code().unwrap_or(1))
}

/// `%LOCALAPPDATA%\larp`, or `LARP_HOME`.
fn home() -> anyhow::Result<PathBuf> {
    if let Some(h) = std::env::var_os("LARP_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(h));
    }
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| anyhow::anyhow!("LOCALAPPDATA is not set; name the package folder with LARP_HOME"))?;
    Ok(PathBuf::from(local).join("larp"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn same_contents(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
    if ma.len() != mb.len() {
        return false;
    }
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

/// The `GameFolder` of Americas Launcher's `config.json`, when it holds the game.
fn americas_launcher_game_folder() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let text = std::fs::read_to_string(PathBuf::from(local).join("AmericasLauncher").join("config.json")).ok()?;
    let key = "\"GameFolder\"";
    let rest = &text[text.find(key)? + key.len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut value = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => value.push(match chars.next()? {
                'n' => '\n',
                't' => '\t',
                other => other,
            }),
            c => value.push(c),
        }
    }
    let dir = PathBuf::from(value);
    dir.join(TITLE).is_file().then_some(dir)
}

/// Puts this process into a job that ends everything in it when this process ends; the
/// processes it starts from now on are in it too.
#[cfg(windows)]
fn kill_children_with_me() {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // SAFETY: plain Win32 calls on a job handle this function owns; the handle is kept open
    // (never closed) so the job lives exactly as long as this process.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if set != 0 {
            AssignProcessToJobObject(job, GetCurrentProcess());
        }
    }
}
