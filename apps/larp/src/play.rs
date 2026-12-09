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

/// The arguments after `play` when this start asks for it: `play ...`, or nothing at all when the
/// program is named `victory.exe` (a double click).
///
/// Also `run <title> --execute` from a program that is not in a package (a build's
/// `target\release`, as Americas Launcher starts it): without the package's files beside it the
/// title cannot start, so it goes through the package as `play` does, `--console series-s` kept.
pub fn requested() -> Option<Vec<OsString>> {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(first) if first == "play" => Some(args.collect()),
        Some(first) if first == "run" => {
            let rest: Vec<OsString> = args.collect();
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
            Some(play)
        }
        None if own_stem().is_some_and(|s| s.eq_ignore_ascii_case("victory")) => Some(Vec::new()),
        _ => None,
    }
}

/// Whether this program runs from a package (its replacement shaders beside it, or named by
/// `LARP_SHADER_REPLACE`): then `run` is left as it is.
fn in_package() -> bool {
    if std::env::var_os("LARP_SHADER_REPLACE").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("shader-replace").is_dir()))
        .unwrap_or(false)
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

/// Where the newest release is read from, in order, `;` between them (GitHub's API, then the
/// gtahub mirror's Forgejo API, which answer alike): `LARP_RELEASES_URL` names others.
const RELEASES: &str = "https://api.github.com/repos/DeV2047real/VIctoryLarp2077/releases/latest;https://git.gtahub.st/api/v1/repos/DeV2047/VIctoryLarp2077/releases/latest";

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
        $r = Invoke-RestMethod -Uri $url -UseBasicParsing -TimeoutSec 60 -Headers @{ 'User-Agent' = 'VIctoryLarp2077-setup' }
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
