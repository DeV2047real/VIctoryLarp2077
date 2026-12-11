//! Native mods: every `.dll` and `.asi` in the `mods` folder beside
//! `vodka.exe` (and in `LARP_MODS_DIR`, when set) is loaded before the title
//! starts. Ported from LarpCity's `apps/larp/src/mods.rs` (the `mods\`
//! loader; its MFG Unlocker, `winmm.dll` and host-name parts are not part of
//! this port). `LARP_NO_MODS=1` turns it off.
//!
//! `LARP_ULTRAWIDE=1` (the launcher's Ultrawide toggle) starts the built-in
//! VI-Ultrawide by outcome (github.com/outcome/VI-Ultrawide, crate
//! `larp-ultrawide`), its options in `ultrawide\uw-options.ini`. A 16:10
//! Resolution (`LARP_RESOLUTION=2560x1600`, ...), which the title's own
//! mode list lacks, starts its resolution, aspect and UI patches alone, at
//! that size.
//!
//! The `.asi` files beside a plugin host ([`ASI_HOSTS`], ViceHook) are left
//! to that host, which loads them itself once it has loaded; if it fails to
//! load, they are loaded here as without it.
//!
//! [nvfix] Also: `<larp-root>\mods` and `%LOCALAPPDATA%\larp\mods`; a mod's XInput sees the
//! host's pad (a DualSense too); `LARP_MFG_UNLOCKER=1` or `LARP_MFG_UNLOCKER_DLL=<path>` loads
//! MFG Unlocker (`winmm.dll`) before the D3D12 device or Streamline starts.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static MFG_LOADED: AtomicBool = AtomicBool::new(false);

pub fn mfg_loaded() -> bool {
    MFG_LOADED.load(Ordering::Relaxed)
}

/// Plugin hosts that load the `.asi` files beside them themselves.
const ASI_HOSTS: &[&str] = &["vicehook.dll"];

/// What happened to one mod file in [`load_folders`].
#[derive(Debug, PartialEq, Eq)]
enum ModEvent {
    /// Loaded.
    Loaded(PathBuf),
    /// `LoadLibraryW` failed with this Windows error.
    Failed(PathBuf, u32),
    /// An `.asi` beside a plugin host that loaded: the host loads it. Loaded
    /// here as well, it would run twice, or fail with error 126 when it sorts
    /// before the host DLL it imports.
    LeftToHost { asi: PathBuf, host: PathBuf },
}

#[cfg(windows)]
fn load_library(path: &Path) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
        fn GetLastError() -> u32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: a NUL-terminated UTF-16 path; the module stays loaded for the process.
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        // SAFETY: plain query of this thread's last error.
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn load_library(_path: &Path) -> Result<(), u32> {
    Err(0)
}

/// [nvfix] Loads a mod with its XInput bridged ([`xinput`]): under the loader lock, so that no
/// thread the mod starts runs before its `GetProcAddress` import is ours.
#[cfg(windows)]
fn load_mod(path: &Path) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn LdrLockLoaderLock(flags: u32, state: *mut u32, cookie: *mut usize) -> i32;
        fn LdrUnlockLoaderLock(flags: u32, cookie: usize) -> i32;
    }
    // The mod's own imports load first, without the lock held: a system DLL loaded under a lock
    // taken by hand (the audio endpoints' mmdevapi, Media Foundation's mfplat, as the Spotify radio
    // mod imports) can wait on another thread that waits on the loader lock, and the start stops
    // there. With them in, only the mod itself loads under the lock.
    tracing::info!(path = %path.display(), "mod: loading");
    preload_imports(path);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut cookie = 0usize;
    // SAFETY: the loader lock is a recursive lock: LoadLibraryW takes it again on this thread.
    let locked = unsafe { LdrLockLoaderLock(0, std::ptr::null_mut(), &mut cookie) } >= 0;
    // SAFETY: NUL-terminated UTF-16 path.
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    let result = if handle.is_null() { Err(unsafe { GetLastError() }) } else { Ok(handle) };
    if let Ok(module) = result {
        // SAFETY: a module just loaded and kept loaded.
        let hooked = unsafe { xinput::bridge(module as usize) };
        if hooked {
            tracing::info!(path = %path.display(), "mod: its XInput sees the host's pad (a DualSense too; PS held is Guide)");
        }
    }
    if locked {
        // SAFETY: the cookie of the lock taken above.
        unsafe { LdrUnlockLoaderLock(0, cookie) };
    }
    result.map(|_| ())
}

/// Loads the DLLs the PE file at `path` imports (its import directory, read from the file), each
/// by name from the system's search, and keeps them loaded. Nothing of the mod runs. Unreadable
/// files and names that do not load are left to `LoadLibraryW` of the mod, which reports them.
#[cfg(windows)]
fn preload_imports(path: &Path) {
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    let Ok(file) = std::fs::read(path) else { return };
    for name in import_names(&file) {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: a NUL-terminated UTF-16 name; a system DLL, as the mod would load it.
        unsafe { LoadLibraryW(wide.as_ptr()) };
    }
}

/// The DLL names of a PE32+ file's import directory, in order; empty for anything else.
fn import_names(file: &[u8]) -> Vec<String> {
    let u16_at = |at: usize| file.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |at: usize| file.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let mut names = Vec::new();
    let Some(pe) = u32_at(0x3C) else { return names };
    if file.get(pe..pe + 4) != Some(b"PE\0\0") {
        return names;
    }
    let (Some(sections), Some(optional_size)) = (u16_at(pe + 6), u16_at(pe + 20)) else { return names };
    let optional = pe + 24;
    if u16_at(optional) != Some(0x20B) {
        return names;
    }
    // A virtual address to its offset in the file, by the section headers.
    let offset = |rva: usize| {
        (0..sections).find_map(|i| {
            let header = optional + optional_size + i * 40;
            let (size, va, raw) = (u32_at(header + 8)?, u32_at(header + 12)?, u32_at(header + 20)?);
            (rva >= va && rva < va + size).then(|| rva - va + raw)
        })
    };
    let Some(mut desc) = u32_at(optional + 112 + 8).filter(|&rva| rva != 0).and_then(offset) else { return names };
    while let Some(name_rva) = u32_at(desc + 12).filter(|&rva| rva != 0) {
        let Some(at) = offset(name_rva) else { break };
        let end = file[at..].iter().position(|&b| b == 0).map_or(file.len(), |n| at + n);
        names.push(String::from_utf8_lossy(&file[at..end]).into_owned());
        desc += 20;
        if names.len() > 256 {
            break;
        }
    }
    names
}

#[cfg(not(windows))]
fn load_mod(path: &Path) -> Result<(), u32> {
    load_library(path)
}

/// [nvfix] The XInput a mod reads, bridged to the host's pads: a mod that asks `GetProcAddress`
/// for XInput's `XInputGetState` (or `XInputGetStateEx`, ordinal 100, which has the Guide button)
/// gets ours. Ours answers with XInput's own pad where XInput has one; where it has none (a
/// DualSense), with the host's first pad (`larp_hle::modules::gameinput::xinput_buttons`): its
/// buttons, the PS button held for half a second as Guide.
#[cfg(windows)]
mod xinput {
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    type GetState = unsafe extern "system" fn(u32, *mut u8) -> u32;
    type GetProc = unsafe extern "system" fn(usize, *const u8) -> usize;

    static REAL_GET_PROC: AtomicUsize = AtomicUsize::new(0);
    static REAL_STATE: AtomicUsize = AtomicUsize::new(0);
    static REAL_STATE_EX: AtomicUsize = AtomicUsize::new(0);
    static PACKET: AtomicU32 = AtomicU32::new(1);
    static LAST: AtomicU32 = AtomicU32::new(u32::MAX);

    const XINPUT: [&str; 3] = ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"];

    /// Points the `GetProcAddress` import of the module at `base` at [`get_proc`]. Whether it had one.
    ///
    /// # Safety
    /// `base` is a loaded module's base.
    pub unsafe fn bridge(base: usize) -> bool {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        let read32 = |at: usize| unsafe { (at as *const u32).read_unaligned() } as usize;
        let lfanew = read32(base + 0x3C);
        // PE32+: the import directory is the optional header's second data directory.
        let optional = base + lfanew + 4 + 20;
        if unsafe { (optional as *const u16).read_unaligned() } != 0x20B {
            return false;
        }
        let imports = read32(optional + 112 + 8);
        if imports == 0 {
            return false;
        }
        let mut hooked = false;
        let mut desc = base + imports;
        loop {
            let (names, name, slots) = (read32(desc), read32(desc + 12), read32(desc + 16));
            if name == 0 || slots == 0 {
                break;
            }
            let dll = unsafe { std::ffi::CStr::from_ptr((base + name) as *const std::ffi::c_char) };
            let names = if names != 0 { names } else { slots };
            if dll.to_bytes().eq_ignore_ascii_case(b"kernel32.dll") {
                for i in 0.. {
                    let entry = unsafe { ((base + names + i * 8) as *const u64).read_unaligned() };
                    if entry == 0 {
                        break;
                    }
                    if entry & 1 << 63 != 0 {
                        continue;
                    }
                    let symbol = unsafe { std::ffi::CStr::from_ptr((base + entry as usize + 2) as *const std::ffi::c_char) };
                    if symbol.to_bytes() != b"GetProcAddress" {
                        continue;
                    }
                    let slot = (base + slots + i * 8) as *mut usize;
                    let mut old = 0;
                    // SAFETY: the module's own import slot, made writable for the one write.
                    unsafe {
                        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                            continue;
                        }
                        let _ = REAL_GET_PROC.compare_exchange(0, slot.read(), Ordering::Relaxed, Ordering::Relaxed);
                        slot.write(get_proc as *const () as usize);
                        VirtualProtect(slot.cast(), 8, old, &mut old);
                    }
                    hooked = true;
                }
            }
            desc += 20;
        }
        hooked
    }

    fn is_xinput(module: usize) -> bool {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        XINPUT.iter().any(|name| {
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: a terminated name; no reference is taken.
            let h = unsafe { GetModuleHandleW(wide.as_ptr()) } as usize;
            h != 0 && h == module
        })
    }

    unsafe extern "system" fn get_proc(module: usize, name: *const u8) -> usize {
        // SAFETY: the import's own function, saved before it was replaced.
        let real: GetProc = unsafe { std::mem::transmute(REAL_GET_PROC.load(Ordering::Relaxed)) };
        let found = unsafe { real(module, name) };
        if found == 0 || !is_xinput(module) {
            return found;
        }
        if name as usize <= 0xFFFF {
            if name as usize == 100 {
                REAL_STATE_EX.store(found, Ordering::Relaxed);
                return state_ex as *const () as usize;
            }
        } else if unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes() == b"XInputGetState" {
            REAL_STATE.store(found, Ordering::Relaxed);
            return state as *const () as usize;
        }
        found
    }

    unsafe extern "system" fn state(user: u32, out: *mut u8) -> u32 {
        unsafe { answer(&REAL_STATE, user, out, false) }
    }

    unsafe extern "system" fn state_ex(user: u32, out: *mut u8) -> u32 {
        unsafe { answer(&REAL_STATE_EX, user, out, true) }
    }

    /// XInput's own answer where it has a pad; for pad 0 where it has none, the host's first pad.
    unsafe fn answer(real: &AtomicUsize, user: u32, out: *mut u8, guide: bool) -> u32 {
        // SAFETY: XInput's function, kept from its GetProcAddress.
        let real: GetState = unsafe { std::mem::transmute(real.load(Ordering::Relaxed)) };
        let code = unsafe { real(user, out) };
        if user != 0 || out.is_null() {
            return code;
        }
        // A press of B while the runner's menus or the title's pause menu open: an overlay the
        // mod has open closes (`close_mod_overlays`).
        let close = larp_hle::modules::gameinput::xinput_close_press();
        if code == 0 {
            // XInput's own pad (an Xbox pad, or DS4Windows' stand-in for a DualSense). Where the
            // runner reads the pad too, Guide is the runner's: the PS button held, not each press
            // of it (a tap opens F10, and would also toggle the mod's overlay).
            let ours = larp_hle::modules::gameinput::xinput_buttons().is_some();
            // SAFETY: XInput's own answer in the caller's XINPUT_STATE, 16 bytes; its packet
            // number marked as another while it is changed.
            unsafe {
                let w = out.add(4).cast::<u16>();
                let was = w.read_unaligned();
                let mut b = was;
                if ours {
                    b &= !0x0400;
                    if larp_hle::modules::gameinput::guide_held_long() {
                        b |= 0x0400;
                    }
                }
                if close {
                    b |= 0x2000;
                }
                if b != was {
                    w.write_unaligned(b);
                    let p = out.cast::<u32>();
                    p.write_unaligned(p.read_unaligned() ^ 0x8000_0000);
                }
            }
            return code;
        }
        let host = larp_hle::modules::gameinput::xinput_buttons();
        if host.is_none() && !close {
            return code;
        }
        let mut buttons = host.unwrap_or(0) | if close { 0x2000 } else { 0 };
        if !guide {
            buttons &= !0x0400;
        }
        if LAST.swap(u32::from(buttons), Ordering::Relaxed) != u32::from(buttons) {
            PACKET.fetch_add(1, Ordering::Relaxed);
        }
        // XINPUT_STATE: the packet number, then XINPUT_GAMEPAD (buttons, triggers, sticks at rest).
        let mut state = [0u8; 16];
        state[..4].copy_from_slice(&PACKET.load(Ordering::Relaxed).to_le_bytes());
        state[4..6].copy_from_slice(&buttons.to_le_bytes());
        // SAFETY: the caller's XINPUT_STATE, 16 bytes.
        unsafe { std::ptr::copy_nonoverlapping(state.as_ptr(), out, 16) };
        0
    }
}

fn find_mfg_dll() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("LARP_MFG_UNLOCKER_DLL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        return Some(explicit);
    }
    let enabled = std::env::var("LARP_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1");
    if !enabled {
        return None;
    }
    let mut candidates = Vec::new();
    if let Some(bin_dir) = larp_core::launch::program_dir() {
        candidates.push(bin_dir.join("mfg").join("winmm.dll"));
        if let Some(root) = bin_dir.parent() {
            candidates.push(root.join("mfg").join("winmm.dll"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push(local.join("larp").join("mfg").join("winmm.dll"));
        candidates.push(local.join("darner").join("mfg").join("winmm.dll"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Loads MFG Unlocker before D3D12 / Streamline initialization when requested.
pub fn load_mfg() {
    let Some(dll) = find_mfg_dll() else {
        if std::env::var("LARP_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1") {
            tracing::warn!(
                "LARP_MFG_UNLOCKER=1 set, but winmm.dll was not found in mfg\\, %LOCALAPPDATA%\\larp\\mfg\\, or %LOCALAPPDATA%\\darner\\mfg\\"
            );
        }
        return;
    };
    match load_library(&dll) {
        Ok(()) => {
            MFG_LOADED.store(true, Ordering::Relaxed);
            tracing::info!(path = %dll.display(), "MFG Unlocker loaded (Backspace opens its menu)");
            eprintln!("MFG Unlocker loaded ({}). Backspace opens its menu.", dll.display());
        }
        Err(code) => {
            tracing::warn!(path = %dll.display(), error = code, "MFG Unlocker failed to load");
            eprintln!("MFG Unlocker did not load (Windows error {code}): running without it.");
        }
    }
}

/// Loads `.dll` and `.asi` mods from `<larp-root>\mods`, `<exe-dir>\mods`, and `%LOCALAPPDATA%\larp\mods`.

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Loads the mods of `folders` (each one's `.dll` and `.asi` files, the
/// folders in search order) with `load`, by file name within a folder, a file
/// name already seen in an earlier folder skipped, and tells `event` what
/// happened to each. In a folder with a plugin host, the `.asi` files wait
/// for the host's result: left to the host once it has loaded, else loaded
/// after it, as without a host.
fn load_folders(folders: Vec<Vec<PathBuf>>, mut load: impl FnMut(&Path) -> Result<(), u32>, mut event: impl FnMut(ModEvent)) {
    let lower = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
    let mut seen: HashSet<String> = HashSet::new();
    let mut load_one = |path: PathBuf, event: &mut dyn FnMut(ModEvent)| -> bool {
        match load(&path) {
            Ok(()) => {
                event(ModEvent::Loaded(path));
                true
            }
            Err(code) => {
                event(ModEvent::Failed(path, code));
                false
            }
        }
    };
    for mut files in folders {
        files.sort();
        let host = files
            .iter()
            .find(|p| lower(p).is_some_and(|n| ASI_HOSTS.contains(&n.as_str()) && !seen.contains(&n)))
            .cloned();
        let mut waiting: Vec<PathBuf> = Vec::new();
        let mut host_loaded = false;
        for path in files {
            let Some(name) = lower(&path) else { continue };
            if !seen.insert(name) {
                continue;
            }
            if host.is_some() && has_ext(&path, "asi") {
                waiting.push(path);
            } else if host.as_ref() == Some(&path) {
                host_loaded = load_one(path, &mut event);
            } else {
                load_one(path, &mut event);
            }
        }
        for asi in waiting {
            match &host {
                Some(host) if host_loaded => event(ModEvent::LeftToHost { asi, host: host.clone() }),
                _ => {
                    load_one(asi, &mut event);
                }
            }
        }
    }
}

/// The folders mods are read from, in order: `LARP_MODS_DIR` when set, then
/// `mods` beside the executable.
fn mod_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("LARP_MODS_DIR").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(dir));
    }
    // [nvfix] The package root's `mods` (beside `bin\`), the program's own, then
    // `%LOCALAPPDATA%\larp\mods`.
    let mut more: Vec<PathBuf> = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("mods"))).into_iter().collect();
    if let Some(bin_dir) = larp_core::launch::program_dir() {
        if let Some(root) = bin_dir.parent() {
            more.push(root.join("mods"));
        }
        more.push(bin_dir.join("mods"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        more.push(local.join("larp").join("mods"));
    }
    for dir in more {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Starts the built-in VI-Ultrawide ([`larp_ultrawide`]) when
/// `LARP_ULTRAWIDE=1`, its options in `ultrawide\uw-options.ini` beside the
/// executable; or, for a Resolution the title does not list
/// ([`unlisted_resolution`], 16:10), only its resolution, aspect and UI
/// patches at that size, whatever the toggle says: the ini is not used
/// then, and the back-buffer block, heaps and page pool stay this layer's
/// (`hooks` capacities and `backbuffer_budget`, sized from that output).
/// `game_dir` is the title's folder (its version check).
pub fn start_ultrawide(game_dir: Option<&Path>) {
    let toggled = std::env::var("LARP_ULTRAWIDE").is_ok_and(|v| v.trim() == "1");
    let custom = unlisted_resolution();
    if !toggled && custom.is_none() {
        return;
    }
    let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("ultrawide"))) else {
        return;
    };
    let started = larp_ultrawide::start_at(dir, game_dir.map(Path::to_path_buf), custom);
    if started.patching && started.res.is_some() {
        // Asked at the title's first settings apply: whether the patches went
        // in, which the output size and the back-buffer budget follow.
        larp_hle::settings::any_size_patches(larp_ultrawide::settle);
    }
    let res = started.res.map_or("the title's own".to_string(), |(w, h)| format!("{w}x{h}"));
    tracing::info!(res = %res, patching = started.patching, toggled, hosted = custom.is_some(), "ultrawide on");
    match custom {
        Some(_) if toggled => eprintln!(
            "Resolution {res} is not one the title lists: its any-resolution patches (VI-Ultrawide by outcome) are on at that size; uw-options.ini is not used with a 16:10 Resolution."
        ),
        Some(_) => eprintln!(
            "Resolution {res} is not one the title lists: its any-resolution patches (VI-Ultrawide by outcome) are on at that size."
        ),
        None => eprintln!(
            "Ultrawide on (VI-Ultrawide by outcome): {res} resolution; options in {}.",
            started.ini.display()
        ),
    }
}

/// The Resolution option's size (`LARP_RESOLUTION`) when the title's own
/// mode list does not have it (the 16:10 sizes): those need
/// [`larp_ultrawide`]'s any-resolution patches, which this then starts
/// with that size whatever the Ultrawide toggle says.
fn unlisted_resolution() -> Option<(u32, u32)> {
    let text = std::env::var("LARP_RESOLUTION").ok()?;
    let (w, h) = larp_game::settings::output_choice(&text)?;
    (!larp_game::settings::title_lists(w, h)).then_some((w, h))
}

/// Loads the `.dll` and `.asi` mods ([`mod_dirs`], [`load_folders`]), unless
/// `LARP_NO_MODS=1`.
pub fn load_mods() {
    if std::env::var("LARP_NO_MODS").is_ok_and(|v| v.trim() == "1") {
        tracing::info!("mods: off (LARP_NO_MODS=1)");
        return;
    }
    let folders: Vec<Vec<PathBuf>> = mod_dirs()
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && (has_ext(p, "dll") || has_ext(p, "asi")))
                .collect()
        })
        .collect();
    load_folders(folders, load_mod, |event| match event {
        ModEvent::Loaded(dll) => {
            let name = file_stem(&dll);
            tracing::info!(mod_name = %name, path = %dll.display(), "mod loaded");
            eprintln!("Mod {name} loaded ({}).", dll.display());
        }
        ModEvent::Failed(dll, code) => {
            let name = file_stem(&dll);
            tracing::warn!(mod_name = %name, path = %dll.display(), error = code, "mod failed to load");
            eprintln!("Mod {name} did not load (Windows error {code}): running without it.");
        }
        ModEvent::LeftToHost { asi, host } => {
            let name = file_stem(&asi);
            let host_file = host.file_name().unwrap_or_default().to_string_lossy();
            tracing::info!(mod_name = %name, path = %asi.display(), host = %host.display(), "mod left to its plugin host");
            eprintln!("Mod {name}: left to {host_file}, which loads the .asi files beside it.");
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn import_names_reads_this_test_programs_imports() {
        let exe = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let names = super::import_names(&exe);
        assert!(names.iter().any(|n| n.eq_ignore_ascii_case("kernel32.dll")), "{names:?}");
        assert!(super::import_names(b"MZ not a program").is_empty());
    }

    use super::{ModEvent, load_folders};
    use std::path::PathBuf;

    fn run(folders: Vec<Vec<&str>>, fail: &[&str]) -> Vec<ModEvent> {
        let folders = folders.into_iter().map(|f| f.into_iter().map(PathBuf::from).collect()).collect();
        let mut events = Vec::new();
        load_folders(
            folders,
            |p| if fail.iter().any(|f| p.ends_with(f)) { Err(126) } else { Ok(()) },
            |e| events.push(e),
        );
        events
    }

    #[test]
    fn loads_dlls_and_asis_and_skips_duplicate_names() {
        let events = run(vec![vec!["a/menu.dll", "a/trainer.asi"], vec!["b/MENU.dll", "b/other.dll"]], &[]);
        assert_eq!(
            events,
            vec![
                ModEvent::Loaded("a/menu.dll".into()),
                ModEvent::Loaded("a/trainer.asi".into()),
                ModEvent::Loaded("b/other.dll".into()),
            ]
        );
    }

    #[test]
    fn asis_beside_vicehook_are_left_to_it_unless_it_fails() {
        let events = run(vec![vec!["m/x.asi", "m/ViceHook.dll"]], &[]);
        assert_eq!(
            events,
            vec![
                ModEvent::Loaded("m/ViceHook.dll".into()),
                ModEvent::LeftToHost { asi: "m/x.asi".into(), host: "m/ViceHook.dll".into() },
            ]
        );
        let events = run(vec![vec!["m/x.asi", "m/ViceHook.dll"]], &["ViceHook.dll"]);
        assert_eq!(
            events,
            vec![ModEvent::Failed("m/ViceHook.dll".into(), 126), ModEvent::Loaded("m/x.asi".into())]
        );
    }
}
