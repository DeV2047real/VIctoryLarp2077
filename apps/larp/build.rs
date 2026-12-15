//! Exports the two data symbols the D3D12 loader reads to pick the Agility
//! SDK's runtime (`src/agility.rs`), and compiles the replacement shaders.
//!
//! The replacement shaders (`shaders/replace/`, its `README.md`) are loaded
//! by the layer from `target/shader-replace/`, compiled. They are compiled
//! here so that no build of the program leaves them out or behind their
//! sources: each `<16 hex>.<stage>.hlsl` into `<16 hex>.<stage>.dxil` when
//! that is missing or older than the source or than any include (`*.hlsli`,
//! `*.h` under `shaders/`); and a `.views` or `.interface` file beside a
//! source is copied beside the output. A file that fails, or is misnamed,
//! fails the build. A compiled file whose source is not here (left by a
//! build of another branch or version) is removed: the layer runs whatever
//! the folder holds.
//!
//! The compiler is dxc: the one `DXC` names, else on a Windows host the
//! newest of the Windows Kits, else `dxc` on the path. Flags: `-O3` (dxc's
//! default, stated), plus a separate -Od tiled-shadow variant for affected
//! Blackwell drivers. Validation is on and also writes the container's hash
//! (native D3D12 refuses a container without one outside developer mode);
//! `-Qstrip_reflect` drops the reflection part, which no runtime reads.
//!
//! The script runs again when anything under `shaders/` changes, and when
//! the output folder does: a compiled file taken out of it (to see a fault
//! go with a replacement) is put back by the next build. A build that
//! wrote into that folder is therefore followed by one more run of the
//! script, which writes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

#[path = "build_support/shader_output.rs"]
mod shader_output;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_support/shader_output.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
        program_icon();
    }
    replacements();
    build_id();
}

/// Embeds `VODKA_BUILD_ID` (set by `scripts/build-release.ps1` to the commit
/// and a per-build nonce; `dev` otherwise) as `BUILD_ID` in `main.rs`. The
/// release script looks for that exact text in the executable it packages,
/// so it cannot ship an executable left over from an earlier build.
fn build_id() {
    println!("cargo:rerun-if-env-changed=VODKA_BUILD_ID");
    let id = std::env::var("VODKA_BUILD_ID").ok().filter(|v| !v.is_empty());
    println!("cargo:rustc-env=VODKA_BUILD_ID={}", id.as_deref().unwrap_or("dev"));
}

/// A replacement's stage names and dxc's target profiles.
const STAGES: [(&str, &str); 4] = [("compute", "cs_6_6"), ("pixel", "ps_6_6"), ("vertex", "vs_6_6"), ("mesh", "ms_6_6")];

/// The target profile of a file named `<16 hex>.<stage>` (without its
/// extension); `None` for any other name.
fn profile(name: &str) -> Option<&'static str> {
    let (hash, stage) = name.split_once('.')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    STAGES.iter().find(|(s, _)| *s == stage).map(|(_, p)| *p)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The newest include under `dir`, by modification time.
fn newest_include(dir: &Path, newest: &mut Option<SystemTime>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            newest_include(&path, newest);
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("hlsli" | "h")) {
            *newest = (*newest).max(modified(&path));
        }
    }
}

fn dxc() -> PathBuf {
    if let Some(named) = std::env::var_os("DXC").filter(|d| !d.is_empty()) {
        return named.into();
    }
    #[cfg(windows)]
    {
        let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
        let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
            .into_iter()
            .flatten()
            .flatten()
            .map(|version| version.path().join("x64").join("dxc.exe"))
            .filter(|exe| exe.is_file())
            .collect();
        found.sort();
        if let Some(newest) = found.pop() {
            return newest;
        }
    }
    "dxc".into()
}

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file, and on failure the old output stays.
fn compile(dxc: &Path, from: &Path, to: &Path, profile: &str, opt: &str) -> Result<(), String> {
    let part = to.with_extension("dxil.part");
    let run = Command::new(dxc)
        .args(["-nologo", "-T", profile, "-E", "main", "-HV", "2021", opt, "-Qstrip_reflect"])
        .arg(from)
        .arg("-Fo")
        .arg(&part)
        .output()
        .map_err(|e| format!("dxc ({}) did not start: {e}; name the compiler in DXC", dxc.display()))?;
    if !run.status.success() {
        return Err(format!("{}:\n{}", from.display(), String::from_utf8_lossy(&run.stderr)));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}

/// The loader checks beside the executable and two directories above it.
/// Only the usual `target/<triple>/<profile>` layout reaches the packager's
/// shader folder that way. Stage the same files beside other Cargo builds.
fn stage_replacements(out: &Path, built: &[PathBuf]) {
    let cargo_out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    // <profile>/build/larp-<hash>/out
    let Some(bin) = cargo_out.ancestors().nth(2)
        .filter(|p| p.ends_with("build")).and_then(Path::parent) else {
        println!("cargo:warning=Cannot locate the profile folder from {}", cargo_out.display());
        return;
    };
    if bin.ancestors().nth(2) == out.parent() {
        return;
    }
    let dir = bin.join("shader-replace");
    println!("cargo:rerun-if-changed={}", dir.display());
    let stage = |dir: &Path, files: &[PathBuf]| {
        if !shader_output::stage(dir, files).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
            println!("cargo:warning=Leaving custom shader folder intact: {}", dir.display());
            return false;
        }
        true
    };
    if stage(&dir, built) {
        let sidecar = out.join("nvidia-od").join("191ecaed66eea3b1.compute.dxil");
        if sidecar.is_file() {
            stage(&dir.join("nvidia-od"), &[sidecar]);
        }
    }
}

// The output directory is locked across builds. Within a build every job
// owns a distinct destination (and staging file). Limit parallel DXC memory
// use even on large machines, and keep cargo -j1 serial.
fn compile_pending(jobs: Vec<(&Path, PathBuf, &str, &str)>, failed: &mut Vec<String>) {
    if jobs.is_empty() {
        return;
    }
    let compiler = dxc();
    let workers = std::env::var("NUM_JOBS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 4)
        .min(jobs.len());
    let queue = std::sync::Mutex::new(jobs.into_iter());
    let worker = || {
        std::iter::from_fn(|| queue.lock().unwrap().next())
            .filter_map(|(from, to, profile, opt)| compile(&compiler, from, &to, profile, opt).err())
            .collect::<Vec<_>>()
    };
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..workers).map(|_| scope.spawn(worker)).collect();
        failed.extend(worker());
        for handle in others {
            failed.extend(handle.join().unwrap());
        }
    });
    failed.sort_unstable();
}

fn replacements() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let shaders = repo.join("shaders");
    let sources = shaders.join("replace");
    let out = repo.join("target").join("shader-replace");
    println!("cargo:rerun-if-changed={}", shaders.display());
    println!("cargo:rerun-if-changed={}", out.display());
    println!("cargo:rerun-if-env-changed=DXC");
    let Ok(entries) = std::fs::read_dir(&sources) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    files.sort();
    std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    // Debug, release and cross-target builds share this output, even with
    // separate Cargo target directories. Serialize the freshness check and
    // publication so another build cannot rename the same DXC staging file.
    let guard = std::fs::File::options().create(true).truncate(false).read(true).write(true)
        .open(repo.join("target").join("shader-replace.lock"))
        .expect("open shader replacement build lock");
    guard.lock().expect("lock shader replacement outputs");
    let mut include = None;
    newest_include(&shaders, &mut include);
    let mut jobs = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let mut built = Vec::new();
    for path in &files {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface" | "cbvs" | "srvs" | "tsrvs" | "tuavs") {
            continue;
        }
        let Some(profile) = profile(name) else {
            failed.push(format!("{}: not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}", path.display()));
            continue;
        };
        let from = modified(path);
        let extension = if kind == "hlsl" { "dxil" } else { kind };
        let to = out.join(format!("{name}.{extension}"));
        built.push(to.clone());
        if kind != "hlsl" {
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        let fresh = |to: &Path| modified(to).is_some_and(|made| Some(made) >= from && Some(made) >= include);
        if !fresh(&to) {
            jobs.push((path.as_path(), to, profile, "-O3"));
        }
        if name == "191ecaed66eea3b1.compute" {
            let dir = out.join("nvidia-od");
            std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            println!("cargo:rerun-if-changed={}", dir.display());
            let od = dir.join(format!("{name}.dxil"));
            if !fresh(&od) {
                jobs.push((path.as_path(), od, profile, "-Od"));
            }
        }
    }
    remove_leftovers(&sources, &out, &mut failed);
    compile_pending(jobs, &mut failed);
    assert!(failed.is_empty(), "replacement shaders:\n{}", failed.join("\n"));
    stage_replacements(&out, &built);
}

/// Removes from `out` what an earlier build put there from a source `sources` no longer has.
/// The layer loads every file of the folder, so after a build of another branch its replacements
/// run beside ours, written for another renderer (21 did, in a session whose lower half of the
/// picture stopped being lit). Files not named as a replacement are left alone.
fn remove_leftovers(sources: &Path, out: &Path, failed: &mut Vec<String>) {
    let mut removed = 0;
    for path in std::fs::read_dir(out).into_iter().flatten().flatten().map(|e| e.path()) {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        let source = match kind {
            "dxil" => "hlsl",
            "views" | "interface" => kind,
            _ => continue,
        };
        if profile(name).is_none() || sources.join(format!("{name}.{source}")).is_file() {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(e) => failed.push(format!("{}: left by another build, not removed: {e}", path.display())),
        }
    }
    if removed > 0 {
        println!("cargo:warning=replacement shaders: {removed} files of another build removed");
    }
}

/// [nvfix] The program's own icon (Explorer's, the taskbar's before the title's window): the
/// player's `.ico`, built in when it is found here, never from the repository (which has nothing
/// of the title's): `LARP_ICON` names one, else `xbs_logo_480.ico` in the game folder the
/// package's `game-dir.txt` (`%LOCALAPPDATA%\larp`) names. `LARP_NO_ICON=1` builds none in; so
/// does a release build (`LARP_RELEASE_VERSION`), whose program others download.
fn program_icon() {
    for var in ["LARP_ICON", "LARP_NO_ICON", "LOCALAPPDATA"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let off = |v: &str| std::env::var(v).is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0");
    if off("LARP_NO_ICON") || off("LARP_RELEASE_VERSION") {
        return;
    }
    let path = match std::env::var_os("LARP_ICON").filter(|v| !v.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => {
            let Some(local) = std::env::var_os("LOCALAPPDATA") else { return };
            let listed = Path::new(&local).join("larp").join("game-dir.txt");
            println!("cargo:rerun-if-changed={}", listed.display());
            let Ok(dir) = std::fs::read_to_string(&listed) else { return };
            Path::new(dir.trim().trim_matches('"')).join("xbs_logo_480.ico")
        }
    };
    println!("cargo:rerun-if-changed={}", path.display());
    let Ok(ico) = std::fs::read(&path) else { return };
    let Some(res) = icon_resources(&ico) else {
        println!("cargo:warning=program icon: {} is not an icon file; none built in", path.display());
        return;
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("program-icon.res");
    if std::fs::write(&out, res).is_ok() {
        println!("cargo:rustc-link-arg-bins={}", out.display());
    }
}

/// A compiled resource file (`.res`, which the linker takes) holding the icon `ico`: each of its
/// pictures (RT_ICON, ids from 1) and the group that names them (RT_GROUP_ICON 1).
fn icon_resources(ico: &[u8]) -> Option<Vec<u8>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(ico.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(ico.get(at..at + 4)?.try_into().ok()?));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let count = u16_at(4)?;
    if count == 0 {
        return None;
    }
    fn entry(res: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
        res.extend((data.len() as u32).to_le_bytes());
        res.extend(32u32.to_le_bytes());
        res.extend([0xFFFF, kind, 0xFFFF, id].iter().flat_map(|v: &u16| v.to_le_bytes()));
        res.extend(0u32.to_le_bytes()); // data version
        res.extend(flags.to_le_bytes());
        res.extend(0x0409u16.to_le_bytes()); // US English
        res.extend([0u8; 8]); // version, characteristics
        res.extend(data);
        while res.len() % 4 != 0 {
            res.push(0);
        }
    }
    let mut res = Vec::new();
    entry(&mut res, 0, 0, 0, &[]); // the empty first entry of every .res
    let mut group = Vec::new();
    group.extend([0u16, 1, count].iter().flat_map(|v| v.to_le_bytes()));
    for i in 0..usize::from(count) {
        let at = 6 + i * 16;
        let head = ico.get(at..at + 8)?;
        let (size, offset) = (u32_at(at + 8)? as usize, u32_at(at + 12)? as usize);
        let picture = ico.get(offset..offset.checked_add(size)?)?;
        let id = i as u16 + 1;
        entry(&mut res, 3, id, 0x1010, picture);
        group.extend(head);
        group.extend((size as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(&mut res, 14, 1, 0x1030, &group);
    Some(res)
}
