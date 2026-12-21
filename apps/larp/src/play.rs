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
//! the folder `LARP_HOME` names; on the first start, with no package there yet, the newest
//! release's zip is downloaded and unpacked there (`set_up`). Options it does not know (a
//! launcher's resolution, DLSS or frame-generation flags) are ignored: `options.ini`, the
//! package's `launcher.cmd` and the F10 menu set those.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

const PROGRAM: &str = "victorylarp2077.exe";
const TITLE: &str = "game_scarlett_master.exe";

/// What a start through the package asks for.
pub enum Request {
    /// `play ...`, or a bare start of `victory.exe` (a double click): the package's `launch.ps1`
    /// starts the game in `bin\victorylarp2077.exe` and this waits for it.
    Play(Vec<OsString>),
    /// [nvfix] `run <title> --execute` from a build folder (VI Launcher, Americas Launcher):
    /// `launch.ps1` sets the run up and hands its arguments and environment back
    /// ([`prepare_here`]), and the game runs in this program, so the launcher that started it
    /// sees the game's window as its program's (VI Launcher's splash fades on that).
    Here(Vec<OsString>),
}

/// The environment variable that has the package's program hand its run back to the program
/// that started `launch.ps1` (a file to write it to), instead of starting the game. Not
/// `LARP_`: `launch.ps1` clears those.
const HANDOFF: &str = "VLARP_HANDOFF";

/// Whether a start asks only for help or a version (a launcher reading `play --help` or
/// `run --help`): never a start of the game.
fn asks_for_help(args: &[OsString]) -> bool {
    args.iter()
        .take_while(|a| *a != "--")
        .any(|a| ["--help", "-h", "--version", "-V", "help"].iter().any(|h| a == h))
}

/// What this start asks of the package, if anything: see [`Request`].
///
/// `run <title> --execute` from a program that is not in a package (a build's `target\release`):
/// without the package's files beside it the title cannot start, so the package sets it up, as
/// `play` does, `--console series-s` kept.
pub fn requested() -> Option<Request> {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(first) if first == "play" => {
            let rest: Vec<OsString> = args.collect();
            // [nvfix] VI Launcher asks `play --help` before the first Play of a session: that
            // started the whole game, which it waited out before its own start (a second game).
            (!asks_for_help(&rest)).then_some(Request::Play(rest))
        }
        Some(first) if first == "run" => {
            let rest: Vec<OsString> = args.collect();
            if asks_for_help(&rest) {
                return None;
            }
            let before_title_args = rest.iter().take_while(|a| *a != "--");
            let execute = before_title_args.clone().any(|a| a == "--execute");
            if !execute || in_package() {
                return None;
            }
            let mut play: Vec<OsString> = Vec::new();
            let mut it = before_title_args.peekable();
            while let Some(a) = it.next() {
                let s = a.to_string_lossy();
                if s == "--console" {
                    if it.peek().is_some_and(|v| v.to_string_lossy().eq_ignore_ascii_case("series-s")) {
                        play.push("--series-s".into());
                    }
                } else if s.eq_ignore_ascii_case("--console=series-s") {
                    play.push("--series-s".into());
                } else if !s.starts_with('-') {
                    play.push(a.clone());
                }
            }
            Some(Request::Here(play))
        }
        None if own_stem().is_some_and(|s| s.eq_ignore_ascii_case("victory")) => Some(Request::Play(Vec::new())),
        _ => None,
    }
}

/// Whether this run was set up already, so `run` is left as it is: the package's `launch.ps1`
/// started it (it always sets `LARP_CACHE_DIR`), it runs the game here after one
/// (`LARP_PROGRAM_DIR`), a launcher named the replacement shaders (`LARP_SHADER_REPLACE`), or it
/// is the package's own program (`%LOCALAPPDATA%\larp\bin`).
///
/// [nvfix] A copy of the package elsewhere is not enough: VI Launcher, given the release link,
/// unpacks the zip into its own folder and starts that `bin\victorylarp2077.exe` with `run`.
/// Taken as set up, that run had no `launch.ps1`: no `options.ini` (XeSS frame generation and
/// the rest), no DLSS or FSR folders, so no upscaler and no frame generation at all.
fn in_package() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if set(larp_core::launch::PROGRAM_DIR) || set("LARP_SHADER_REPLACE") || set("LARP_CACHE_DIR") {
        return true;
    }
    let (Ok(me), Ok(home)) = (std::env::current_exe(), home()) else {
        return false;
    };
    me.parent().is_some_and(|dir| same_file(dir, &home.join("bin")))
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
    use anyhow::Context;

    let (_, mut ps) = package_launch(args)?;
    // Stopping this program (a launcher's Stop button) also ends the game it started.
    #[cfg(windows)]
    kill_children_with_me();

    let status = ps.status().context("starting powershell.exe for bin\\launch.ps1")?;
    Ok(status.code().unwrap_or(1))
}

/// [nvfix] [`Request::Here`]: runs the package's `launch.ps1` (`options.ini`, the game's folder,
/// XeSS, `system.log`), whose start of `bin\victorylarp2077.exe` writes its arguments, folder and
/// environment to a file and ends ([`hand_back`]). This process takes them, writes the game's
/// output to the package's `logs\play.log` as `launch.ps1` does, and returns the command line to
/// run the game with here.
pub fn prepare_here(args: &[OsString]) -> anyhow::Result<Vec<OsString>> {
    use anyhow::{Context, bail};

    let (home, mut ps) = package_launch(args)?;
    let file = std::env::temp_dir().join(format!("victorylarp-handoff-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&file);
    ps.env(HANDOFF, &file);
    let status = ps.status().context("starting powershell.exe for bin\\launch.ps1")?;
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    let Ok(text) = text else {
        bail!("bin\\launch.ps1 ended ({status}) without starting the game: its output above says why");
    };
    let run = Handoff::parse(&text).context("the run bin\\launch.ps1 handed back")?;

    // The run's environment, as launch.ps1 made it (its LARP_ switches, and only those).
    let stale: Vec<OsString> = std::env::vars_os()
        .map(|(k, _)| k)
        .filter(|k| k.to_string_lossy().to_ascii_uppercase().starts_with("LARP_"))
        .collect();
    // SAFETY: no other thread runs yet: this is the start of main, before logging or the title.
    unsafe {
        for k in stale {
            std::env::remove_var(k);
        }
        for (k, v) in &run.env {
            if !k.is_empty() && !k.contains('=') && k != HANDOFF {
                std::env::set_var(k, v);
            }
        }
        std::env::remove_var(HANDOFF);
        // The package's files (SDL3, replacement shaders, mods, bindings) are in its bin\.
        std::env::set_var(larp_core::launch::PROGRAM_DIR, home.join("bin"));
    }
    if let Some(dir) = &run.dir {
        std::env::set_current_dir(dir).with_context(|| format!("going to {}", dir.display()))?;
    }
    let logs = home.join("logs");
    std::fs::create_dir_all(&logs).with_context(|| format!("making {}", logs.display()))?;
    #[cfg(windows)]
    output_to(&logs.join("play.log"))?;
    println!("victory: the game runs in this program (started by a launcher from a build folder)");

    let me = std::env::current_exe().context("this program's own path")?;
    Ok(std::iter::once(me.into_os_string())
        .chain(run.args.into_iter().map(OsString::from))
        .collect())
}

/// [nvfix] A `run --execute` a launcher set up itself from a build folder (VI Launcher 2.5.0: its
/// own `LARP_CACHE_DIR` and `LARP_DATA_DIR`, so no `launch.ps1`, see [`in_package`]): that folder
/// has the program alone, so there was no DLSS, FSR or XeSS and no SDL3 for the pads. They are in
/// the package's `bin\` when one is set up; this names it, with the two frame-generation
/// options of its `options.ini`. What the launcher set stays as it set it.
pub fn use_package_files() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let runs = args.first().is_some_and(|a| a == "run") && args.iter().take_while(|a| *a != "--").any(|a| a == "--execute");
    let (true, Ok(me), Ok(home)) = (runs, std::env::current_exe(), home()) else { return };
    let options = std::fs::read_to_string(home.join("options.ini")).unwrap_or_default();
    let Some(own) = me.parent() else { return };
    for (name, value) in package_env(own, &home.join("bin"), &options) {
        if std::env::var_os(name).is_none_or(|v| v.is_empty()) {
            println!("package        {name}={}", value.to_string_lossy());
            // SAFETY: no other thread runs yet: this is the start of main, before logging or the title.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

/// What [`use_package_files`] sets for a program in `own`, with the package's files in `bin`:
/// nothing when `own` has files of its own, or `bin` has none.
fn package_env(own: &Path, bin: &Path, options: &str) -> Vec<(&'static str, OsString)> {
    let has_files = |dir: &Path| dir.join("SDL3.dll").is_file() || dir.join("dlss").is_dir() || dir.join("fsr").is_dir();
    if has_files(own) || !has_files(bin) {
        return Vec::new();
    }
    let option = |key: &str| {
        options.lines().find_map(|line| {
            let (k, v) = line.split_once('=')?;
            (k.trim() == key).then(|| v.trim().to_owned())
        })
    };
    let mut env: Vec<(&'static str, OsString)> = vec![(larp_core::launch::PROGRAM_DIR, bin.into())];
    let xess = bin.join("xess");
    if xess.join("libxess_fg.dll").is_file() && xess.join("libxell.dll").is_file() {
        env.push(("LARP_XESS_PATH", xess.into()));
        if let Some(times) = option("xess_fg").filter(|v| matches!(v.as_str(), "2" | "3" | "4")) {
            env.push(("LARP_XESS_FG", times.into()));
        }
    }
    if option("fg_proxy").as_deref() == Some("on") {
        env.push(("LARP_FSR_FG_PROXY", "1".into()));
    }
    env
}

/// What the package's program was started with ([`HANDOFF`]): one line each, a tag, a tab and
/// the value, with `\` and line breaks escaped.
#[derive(Debug, Default, PartialEq)]
struct Handoff {
    dir: Option<PathBuf>,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

impl Handoff {
    fn of_this_process() -> Self {
        Self {
            dir: std::env::current_dir().ok(),
            args: std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect(),
            env: std::env::vars_os()
                .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
                .filter(|(k, _)| k != HANDOFF)
                .collect(),
        }
    }

    fn text(&self) -> String {
        fn esc(s: &str) -> String {
            s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r")
        }
        let mut out = String::new();
        if let Some(dir) = &self.dir {
            out += &format!("dir\t{}\n", esc(&dir.to_string_lossy()));
        }
        for a in &self.args {
            out += &format!("arg\t{}\n", esc(a));
        }
        for (k, v) in &self.env {
            out += &format!("env\t{}\t{}\n", esc(k), esc(v));
        }
        out += "end\t\n";
        out
    }

    fn parse(text: &str) -> anyhow::Result<Self> {
        fn unesc(s: &str) -> String {
            let mut out = String::with_capacity(s.len());
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                if c != '\\' {
                    out.push(c);
                    continue;
                }
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some(other) => out.push(other),
                    None => out.push('\\'),
                }
            }
            out
        }
        let mut run = Self::default();
        let mut ended = false;
        for line in text.lines() {
            let (tag, rest) = line.split_once('\t').unwrap_or((line, ""));
            match tag {
                "dir" => run.dir = Some(PathBuf::from(unesc(rest))),
                "arg" => run.args.push(unesc(rest)),
                "env" => {
                    let (k, v) = rest.split_once('\t').unwrap_or((rest, ""));
                    run.env.push((unesc(k), unesc(v)));
                }
                "end" => ended = true,
                _ => {}
            }
        }
        if !ended {
            anyhow::bail!("it was cut short");
        }
        if run.args.first().map(String::as_str) != Some("run") {
            anyhow::bail!("it is not a run of the game: {:?}", run.args);
        }
        Ok(run)
    }
}

/// [nvfix] The package's program, started by `launch.ps1` for [`prepare_here`]: writes the run it
/// was given to the file [`HANDOFF`] names and ends, without starting the game. `None` when this
/// start is not one.
pub fn hand_back() -> Option<i32> {
    let file = std::env::var_os(HANDOFF).filter(|f| !f.is_empty())?;
    Some(match std::fs::write(&file, Handoff::of_this_process().text()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Error: writing {}: {e}", PathBuf::from(&file).display());
            1
        }
    })
}

/// [nvfix] This process's output and errors (its own and the title's) into the package's
/// `logs\play.log`, in the order written (`launch.ps1` adds the errors after the output).
#[cfg(windows)]
fn output_to(log: &Path) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};

    let file = std::fs::File::create(log).with_context(|| format!("making {}", log.display()))?;
    let _ = std::fs::remove_file(log.with_extension("log.err"));
    let handle = file.into_raw_handle();
    // SAFETY: a handle of a file this process owns from here on (never closed: the run's output).
    unsafe {
        SetStdHandle(STD_OUTPUT_HANDLE, handle);
        SetStdHandle(STD_ERROR_HANDLE, handle);
    }
    Ok(())
}

/// The package's folder and the PowerShell start of its `launch.ps1`, after putting this build
/// into the package and noting the game's folder.
fn package_launch(args: &[OsString]) -> anyhow::Result<(PathBuf, Command)> {
    use anyhow::{Context, bail};

    let home = home()?;
    let launch = home.join("bin").join("launch.ps1");
    if !launch.is_file() {
        // The first start: the newest release's zip, unpacked here (files already here are kept).
        set_up(&home)?;
    }
    if !launch.is_file() {
        bail!(
            "no VIctoryLarp2077 package in {}: unpack the release zip (VIctoryLarp2077-*.zip) there \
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
    // Its replacement shaders with it: they and the program are of one version, or it refuses to start.
    if let Some(own) = me.parent().map(|dir| dir.join("shader-replace")).filter(|dir| dir.is_dir()) {
        let theirs = home.join("bin").join("shader-replace");
        if !same_file(&own, &theirs) && !same_folder(&own, &theirs) {
            replace_folder(&own, &theirs).with_context(|| format!("copying this build's shaders to {}", theirs.display()))?;
        }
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
    Ok((home, ps))
}

/// Where the releases are read from, in order, `;` between them (GitHub's API, then the
/// gtahub mirror's Forgejo API, which answer alike, newest first): `LARP_RELEASES_URL` names others.
const RELEASES: &str = "https://api.github.com/repos/DeV2047real/VIctoryLarp2077/releases;https://git.gtahub.st/api/v1/repos/DeV2047/VIctoryLarp2077/releases";

/// Which of the repository's releases are this runner's: the VODKA-based runner's tags end in
/// `-vodka` (`v1.4-vodka`), the other runner's do not. Both are published in one repository.
const FLAVOR: &str = "vodka";

/// Downloads the newest release's `VIctoryLarp2077*.zip`, checks it against the SHA-256 its
/// release notes give ("SHA-256 of the zip: `...`"), and unpacks it into `home`. Files already in
/// `home` (saves, cache, an `options.ini` of the user's) are kept.
const SET_UP: &str = r#"
$ErrorActionPreference = 'Stop'
trap { Write-Host "Setup failed: $($_.Exception.Message)"; exit 1 }
$dest = $env:VLARP_SETUP_HOME
$api = $env:VLARP_SETUP_RELEASES
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
$ProgressPreference = 'SilentlyContinue'
Write-Host "First start: VIctoryLarp2077 is set up in $dest from the newest release ($api)."
$rel = $null; $asset = $null; $why = @()
foreach ($url in ($api -split ';' | Where-Object { $_ })) {
    try {
        $resp = Invoke-RestMethod -Uri $url -UseBasicParsing -TimeoutSec 60 -Headers @{ 'User-Agent' = 'VIctoryLarp2077-setup' }
        # Windows PowerShell 5.1 gives a JSON array as one item: unrolled here
        $all = @($resp | ForEach-Object { $_ })
        # newest first; drafts, pre-releases and the other runner's releases are passed over
        $vodka = $env:VLARP_SETUP_FLAVOR -eq 'vodka'
        $r = $all | Where-Object { -not $_.draft -and -not $_.prerelease -and (("$($_.tag_name)" -like '*-vodka*') -eq $vodka) } | Select-Object -First 1
        if (-not $r) { $why += "$url : no release of this runner ($env:VLARP_SETUP_FLAVOR)"; continue }
        $a = @($r.assets | Where-Object { $_.name -like 'VIctoryLarp2077*.zip' })[0]
        if ($a) { $rel = $r; $asset = $a; Write-Host "Release $($r.tag_name) from $url"; break }
        $why += "$url : release $($r.tag_name) has no VIctoryLarp2077*.zip attached"
    } catch { $why += "$url : $($_.Exception.Message)" }
}
if (-not $asset) { throw "no release with a VIctoryLarp2077*.zip could be read ($($why -join '; ')). Has a release been published?" }
$tmp = Join-Path $env:TEMP "victorylarp-setup-$(Get-Random)"
New-Item -ItemType Directory -Force $tmp | Out-Null
try {
    $zip = Join-Path $tmp $asset.name
    Write-Host ("Downloading {0} of release {1} ({2:N0} MB) ..." -f $asset.name, $rel.tag_name, ($asset.size / 1MB))
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $zip -UseBasicParsing -TimeoutSec 1800
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
    if ("$($rel.body)" -match 'SHA-256 of the zip:\s*`?([0-9a-fA-F]{64})') {
        if ($hash -ne $Matches[1].ToUpperInvariant()) { throw "the download is not the release's zip (its SHA-256 differs)" }
        Write-Host 'SHA-256 matches the release notes.'
    } else { Write-Host 'The release notes give no SHA-256 for the zip, so it was not checked.' }
    $root = Join-Path $tmp 'x'
    Expand-Archive -LiteralPath $zip -DestinationPath $root
    $inner = @(Get-ChildItem -LiteralPath $root)
    if ($inner.Count -eq 1 -and $inner[0].PSIsContainer) { $root = $inner[0].FullName }
    if (-not (Test-Path -LiteralPath (Join-Path $root 'bin\launch.ps1'))) { throw 'the zip has no bin\launch.ps1' }
    New-Item -ItemType Directory -Force $dest | Out-Null
    robocopy $root $dest /E /XC /XN /XO /R:1 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "copying into $dest failed (robocopy exit $LASTEXITCODE)" }
    Write-Host "Set up: $dest"
} finally { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
exit 0
"#;

fn set_up(home: &Path) -> anyhow::Result<()> {
    use anyhow::{Context, bail};

    let releases = std::env::var("LARP_RELEASES_URL").ok().filter(|v| !v.is_empty());
    let script = std::env::temp_dir().join(format!("victorylarp-setup-{}.ps1", std::process::id()));
    std::fs::write(&script, SET_UP).with_context(|| format!("writing {}", script.display()))?;
    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .env("VLARP_SETUP_HOME", home)
        .env("VLARP_SETUP_RELEASES", releases.as_deref().unwrap_or(RELEASES))
        .env("VLARP_SETUP_FLAVOR", FLAVOR)
        .status();
    let _ = std::fs::remove_file(&script);
    let status = status.context("starting powershell.exe for the first-start setup")?;
    if !status.success() {
        bail!("the first-start setup did not finish (see above); nothing was started");
    }
    Ok(())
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

/// The files under `dir`, by their paths from it, in order.
fn files_under(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let (mut found, mut folders) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(name) = path.strip_prefix(dir) {
                found.push(name.to_path_buf());
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Whether two folders hold the same files with the same contents.
fn same_folder(a: &Path, b: &Path) -> bool {
    match (files_under(a), files_under(b)) {
        (Ok(x), Ok(y)) => x == y && x.iter().all(|f| same_contents(&a.join(f), &b.join(f))),
        _ => false,
    }
}

/// Puts a copy of `from` in `to`'s place: whole beside it first, so a copy cut short leaves `to`
/// as it was.
fn replace_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    let new = to.with_extension("new");
    if new.exists() {
        std::fs::remove_dir_all(&new)?;
    }
    for file in files_under(from)? {
        let at = new.join(&file);
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from.join(&file), at)?;
    }
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    std::fs::rename(new, to)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_builds_shaders_take_the_packages_place_whole() {
        let root = std::env::temp_dir().join(format!("larp-play-shaders-{}", std::process::id()));
        let (own, package) = (root.join("own"), root.join("shader-replace"));
        std::fs::create_dir_all(own.join("nvidia-od")).unwrap();
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(own.join("a.dxil"), "new").unwrap();
        std::fs::write(own.join("nvidia-od").join("b.dxil"), "b").unwrap();
        std::fs::write(package.join("a.dxil"), "old").unwrap();
        std::fs::write(package.join("retired.dxil"), "old").unwrap();
        assert!(!same_folder(&own, &package));
        replace_folder(&own, &package).unwrap();
        assert!(same_folder(&own, &package));
        assert!(!package.join("retired.dxil").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_handed_back_run_reads_back_the_same() {
        let run = Handoff {
            dir: Some(PathBuf::from(r"C:\Users\Some One\AppData\Local\larp")),
            args: vec!["run".into(), r"C:\Games\A Game\game.exe".into(), "--execute".into(), "--".into(), "-skipToIIS".into()],
            env: vec![
                ("LARP_FSR_PATH".into(), r"C:\x\bin\fsr".into()),
                ("ODD".into(), "a\nb\nc\r\td".into()),
                ("EMPTY".into(), String::new()),
            ],
        };
        assert_eq!(Handoff::parse(&run.text()).unwrap(), run);
    }

    #[test]
    fn a_cut_short_or_foreign_run_is_refused() {
        let run = Handoff { args: vec!["run".into()], ..Default::default() };
        let text = run.text();
        assert!(Handoff::parse(text.trim_end_matches("end\t\n")).is_err());
        let other = Handoff { args: vec!["translate".into()], ..Default::default() };
        assert!(Handoff::parse(&other.text()).is_err());
    }

    #[test]
    fn a_build_folder_gets_the_packages_files() {
        let root = std::env::temp_dir().join(format!("larp-package-env-{}", std::process::id()));
        let (own, bin) = (root.join("release"), root.join("bin"));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(bin.join("xess")).unwrap();
        let options = "frame_rate = default\r\nfg_proxy = on\r\nxess_fg = 2\r\n";
        // No package files: nothing is named.
        assert!(package_env(&own, &bin, options).is_empty());
        std::fs::create_dir_all(bin.join("dlss")).unwrap();
        let names = |env: Vec<(&'static str, OsString)>| env.into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        assert_eq!(names(package_env(&own, &bin, options)), ["LARP_PROGRAM_DIR", "LARP_FSR_FG_PROXY"]);
        for f in ["libxess_fg.dll", "libxell.dll"] {
            std::fs::write(bin.join("xess").join(f), b"").unwrap();
        }
        assert_eq!(
            names(package_env(&own, &bin, options)),
            ["LARP_PROGRAM_DIR", "LARP_XESS_PATH", "LARP_XESS_FG", "LARP_FSR_FG_PROXY"]
        );
        assert_eq!(names(package_env(&own, &bin, "xess_fg = off\n")), ["LARP_PROGRAM_DIR", "LARP_XESS_PATH"]);
        // A program with files of its own (an unpacked release) keeps them.
        std::fs::create_dir_all(own.join("fsr")).unwrap();
        assert!(package_env(&own, &bin, options).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn help_is_never_a_start() {
        let os = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(asks_for_help(&os(&["--help"])));
        assert!(asks_for_help(&os(&["game.exe", "--execute", "-h"])));
        assert!(!asks_for_help(&os(&["game.exe", "--execute", "--", "--help"])));
        assert!(!asks_for_help(&os(&["game.exe", "--execute"])));
    }
}
