//! Native mods: every `.dll` and `.asi` in the `mods` folder beside
//! `vodka.exe` (and in `LARP_MODS_DIR`, when set) is loaded before the title
//! starts. Ported from LarpCity's `apps/larp/src/mods.rs` (the `mods\`
//! loader; its MFG Unlocker, `winmm.dll` and host-name parts are not part of
//! this port). `LARP_NO_MODS=1` turns it off, and `LARP_MODS_DIR_ONLY=1`
//! restricts loading to `LARP_MODS_DIR` alone (skipping `mods\` beside the
//! executable).
//!
//! With Auto, `LARP_ULTRAWIDE=1` enables VI-Ultrawide by outcome
//! (github.com/outcome/VI-Ultrawide) with options from `ultrawide\uw-options.ini`.
//! Explicit sizes always bypass the ini and use patches only for unlisted sizes.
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

pub mod florida;
pub mod stream;
pub mod luau;
pub mod probe;
pub mod textures;
pub mod homestead;
pub mod phones;
mod meritline;
mod prompts;
pub mod vise_abi;
pub mod vise_gameui;
mod vicehook;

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

/// [nvfix] Loads a mod with its XInput bridged ([`xinput`]) before any of its code runs: Windows
/// tells us of each DLL it has put in memory before it starts it, and the bridge goes in there.
///
/// Not by holding the loader lock around `LoadLibraryW`, as this did: Windows takes "a load is going
/// on" first and that lock second, so with a thread of an earlier mod loading a DLL of its own at
/// that moment each waited for the other, and the start stopped there with no window (about one in
/// ten with two mods).
#[cfg(windows)]
fn load_mod(path: &Path) -> Result<(), u32> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    // [nvfix] Homestead: whether its menu is up, from its log, and the DualSense icons for its prompts.
    if path.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("homestead"))
        && let Some(dir) = path.parent()
    {
        larp_hle::modules::gameinput::homestead::watch_log(dir.join("Homestead").join("homestead.log"));
        prompts::icons_in(dir.join("larp-prompts"));
    }

    /// `UNICODE_STRING`.
    #[repr(C)]
    struct Name {
        bytes: u16,
        room: u16,
        text: *const u16,
    }
    /// `LDR_DLL_LOADED_NOTIFICATION_DATA`.
    #[repr(C)]
    struct Loaded {
        flags: u32,
        full_name: *const Name,
        base_name: *const Name,
        base: usize,
        size: u32,
    }
    type Notify = unsafe extern "system" fn(reason: u32, data: *const Loaded, context: *const c_void);
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn LdrRegisterDllNotification(flags: u32, notify: Notify, context: *const c_void, cookie: *mut *mut c_void) -> i32;
        fn LdrUnregisterDllNotification(cookie: *mut c_void) -> i32;
    }
    const LOADED: u32 = 1;
    struct Waited {
        name: String,
        /// Homestead: its XInput shows the PS button held as View (`xinput::state_homestead`).
        homestead: bool,
        /// Meritline: its reads of the pad show the PS button only as a tap (`meritline`).
        meritline: bool,
        hooked: AtomicBool,
    }
    unsafe extern "system" fn notify(reason: u32, data: *const Loaded, context: *const c_void) {
        if reason != LOADED {
            return;
        }
        // SAFETY: the loader's data for this call, and the context `load_mod` keeps until it unregisters.
        unsafe {
            let (data, waited) = (&*data, &*context.cast::<Waited>());
            let name = &*data.base_name;
            let text = std::slice::from_raw_parts(name.text, name.bytes as usize / 2);
            if String::from_utf16_lossy(text).eq_ignore_ascii_case(&waited.name) && xinput::bridge(data.base, waited.homestead, waited.meritline) {
                waited.hooked.store(true, Ordering::Relaxed);
            }
        }
    }

    tracing::info!(path = %path.display(), "mod: loading");
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let homestead = path.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("homestead"));
    let meritline = path.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("achievements"));
    let waited = Waited { name, homestead, meritline, hooked: AtomicBool::new(false) };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut cookie = std::ptr::null_mut();
    // SAFETY: `waited` outlives the registration, which ends below.
    let told = unsafe { LdrRegisterDllNotification(0, notify, (&raw const waited).cast(), &mut cookie) } >= 0;
    // SAFETY: NUL-terminated UTF-16 path.
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    let result = if handle.is_null() { Err(unsafe { GetLastError() }) } else { Ok(handle) };
    if told {
        // SAFETY: the cookie of the registration above; no call of `notify` is left after it.
        unsafe { LdrUnregisterDllNotification(cookie) };
    }
    if let Ok(module) = result {
        // Already in from the notification; here for a Windows that did not send one.
        // SAFETY: a module just loaded and kept loaded.
        if unsafe { xinput::bridge(module as usize, homestead, meritline) } || waited.hooked.load(Ordering::Relaxed) {
            tracing::info!(path = %path.display(), "mod: its XInput sees the host's pad (a DualSense too; PS held is Guide)");
        }
        // [nvfix] A VISE plugin (the drift smoke mod) starts once the title is mapped (`vise_abi`).
        vise_abi::note(module as usize, &path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        if homestead {
            // SAFETY: Homestead just loaded; it draws only once its menu opens.
            unsafe { homestead::note(module as usize) };
        }
    }
    result.map(|_| ())
}

#[cfg(not(windows))]
fn load_mod(path: &Path) -> Result<(), u32> {
    load_library(path)
}

/// [nvfix] The XInput a mod reads, bridged to the host's pads: a mod that asks `GetProcAddress`
/// for XInput's `XInputGetState` (or `XInputGetStateEx`, ordinal 100, which has the Guide button)
/// gets ours, and so does a mod that imports them (Homestead). Ours answers with XInput's own pad where XInput has one; where it has none (a
/// DualSense), with the host's first pad (`larp_hle::modules::gameinput::xinput_buttons`): its
/// buttons, without Guide (a mod that wants the PS button reads the pad itself, as Meritline does).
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
    static LAST_STICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

    const XINPUT: [&str; 3] = ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"];

    /// Points the `GetProcAddress` import of the module at `base` at [`get_proc`]. Whether it had one.
    /// `homestead`: the module is Homestead, whose own XInput import gets [`state_homestead`].
    /// `meritline`: the module is Meritline, whose reads of the pad go through `super::meritline`.
    ///
    /// # Safety
    /// `base` is a loaded module's base.
    pub unsafe fn bridge(base: usize, homestead: bool, meritline: bool) -> bool {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        let read32 = |at: usize| unsafe { (at as *const u32).read_unaligned() } as usize;
        // SAFETY: the loaded module's export table, read by the loader's own lookup.
        let vise_plugin = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(base as _, c"vise_plugin_init".as_ptr().cast()) }.is_some();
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
            // A mod that links XInput itself (Homestead): its XInputGetState imports are ours too.
            if XINPUT.iter().any(|x| dll.to_bytes().eq_ignore_ascii_case(x.as_bytes())) {
                for i in 0.. {
                    let entry = unsafe { ((base + names + i * 8) as *const u64).read_unaligned() };
                    if entry == 0 {
                        break;
                    }
                    let (ours, real) = if entry & 1 << 63 != 0 {
                        if entry & 0xFFFF != 100 {
                            continue;
                        }
                        (state_ex as *const () as usize, &REAL_STATE_EX)
                    } else {
                        let symbol = unsafe { std::ffi::CStr::from_ptr((base + entry as usize + 2) as *const std::ffi::c_char) };
                        if symbol.to_bytes() != b"XInputGetState" {
                            continue;
                        }
                        let ours = if homestead { state_homestead as *const () as usize } else { state_static as *const () as usize };
                        (ours, &REAL_STATE)
                    };
                    let slot = (base + slots + i * 8) as *mut usize;
                    let mut old = 0;
                    // SAFETY: the module's own import slot, bound by the loader; made writable for the one write.
                    unsafe {
                        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                            continue;
                        }
                        // a second look at the same module (the load notification, then after the load) must not
                        // keep ours as the real one: it would call itself
                        if slot.read() != ours {
                            real.store(slot.read(), Ordering::Relaxed);
                        }
                        slot.write(ours);
                        VirtualProtect(slot.cast(), 8, old, &mut old);
                    }
                    hooked = true;
                }
            }
            // Homestead draws its page with GDI+: its text gets the DualSense icons (`prompts`).
            if dll.to_bytes().eq_ignore_ascii_case(b"gdiplus.dll") {
                for i in 0.. {
                    let entry = unsafe { ((base + names + i * 8) as *const u64).read_unaligned() };
                    if entry == 0 {
                        break;
                    }
                    if entry & 1 << 63 != 0 {
                        continue;
                    }
                    let symbol = unsafe { std::ffi::CStr::from_ptr((base + entry as usize + 2) as *const std::ffi::c_char) };
                    // The prompts' icons, then GDI+.
                    let Some((ours, real)) = super::prompts::hook_for(symbol.to_bytes()) else { continue };
                    let slot = (base + slots + i * 8) as *mut usize;
                    let mut old = 0;
                    // SAFETY: the module's own import slot, bound by the loader; made writable for the one write.
                    unsafe {
                        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                            continue;
                        }
                        // a second look at the same module (the load notification, then after the load) must not
                        // keep ours as the real one: it would call itself
                        if slot.read() != ours {
                            real.store(slot.read(), Ordering::Relaxed);
                        }
                        slot.write(ours);
                        VirtualProtect(slot.cast(), 8, old, &mut old);
                    }
                    hooked = true;
                }
            }
            // Homestead opens its page only while the game's window is in front: a runner window
            // of this process in front counts as the game's (`foreground`).
            if dll.to_bytes().eq_ignore_ascii_case(b"user32.dll") {
                for i in 0.. {
                    let entry = unsafe { ((base + names + i * 8) as *const u64).read_unaligned() };
                    if entry == 0 {
                        break;
                    }
                    if entry & 1 << 63 != 0 {
                        continue;
                    }
                    let symbol = unsafe { std::ffi::CStr::from_ptr((base + entry as usize + 2) as *const std::ffi::c_char) };
                    // Homestead's key (`key_state_homestead`): the PS button held is it.
                    let ours = match symbol.to_bytes() {
                        b"GetForegroundWindow" => foreground as *const () as usize,
                        b"GetAsyncKeyState" if homestead => key_state_homestead as *const () as usize,
                        _ => continue,
                    };
                    let slot = (base + slots + i * 8) as *mut usize;
                    let mut old = 0;
                    // SAFETY: the module's own import slot, bound by the loader; made writable for the one write.
                    unsafe {
                        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                            continue;
                        }
                        REAL_FOREGROUND.store(windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow as *const () as usize, Ordering::Relaxed);
                        slot.write(ours);
                        VirtualProtect(slot.cast(), 8, old, &mut old);
                    }
                    hooked = true;
                }
            }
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
                    // GetProcAddress for XInput and VISE's core; GetModuleHandle for the core
                    // (`super::vise_gameui`).
                    let ours = match symbol.to_bytes() {
                        b"GetProcAddress" => get_proc as *const () as usize,
                        // ViceHook's drawing (`super::vicehook`) is for VISE plugins only: a mod
                        // built on ViceHook itself (Homestead) finds none, and runs on its own.
                        b"GetModuleHandleW" if vise_plugin => module_w_plugin as *const () as usize,
                        b"GetModuleHandleA" if vise_plugin => module_a_plugin as *const () as usize,
                        b"GetModuleHandleW" => module_w as *const () as usize,
                        b"GetModuleHandleA" => module_a as *const () as usize,
                        // Meritline's reads of the pad: the PS button as a tap only.
                        // Its own kernel32 is kept for them: the runner's imports are hooked by
                        // Meritline's input lock.
                        // SAFETY: the module's own import slot, read.
                        other if meritline => match super::meritline::hook_for(other, unsafe { *((base + slots + i * 8) as *const usize) }) {
                            Some(ours) => ours,
                            None => continue,
                        },
                        _ => continue,
                    };
                    let slot = (base + slots + i * 8) as *mut usize;
                    let mut old = 0;
                    // SAFETY: the module's own import slot, made writable for the one write.
                    unsafe {
                        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                            continue;
                        }
                        REAL_GET_PROC.store(windows_sys::Win32::System::LibraryLoader::GetProcAddress as *const () as usize, Ordering::Relaxed);
                        slot.write(ours);
                        VirtualProtect(slot.cast(), 8, old, &mut old);
                    }
                    hooked = true;
                }
            }
            desc += 20;
        }
        hooked
    }

    static REAL_FOREGROUND: AtomicUsize = AtomicUsize::new(0);

    /// Homestead's key as it ships (H; its settings keep the one chosen, the user's is H too):
    /// held, it opens Homestead's wheel, as View held does on a pad.
    const HOMESTEAD_KEY: i32 = 0x48;

    /// `GetAsyncKeyState` for Homestead: its key is down while the PS button is held as its View
    /// (`larp_hle::modules::gameinput::ps_held`), so the hold opens its wheel whichever of its
    /// inputs it reads.
    unsafe extern "system" fn key_state_homestead(key: i32) -> i16 {
        // SAFETY: user32's own function.
        let state = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(key) };
        if key != HOMESTEAD_KEY || !larp_hle::modules::gameinput::ps_held() {
            return state;
        }
        static TOLD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if TOLD.fetch_add(1, Ordering::Relaxed) == 0 {
            tracing::info!("homestead: it asked for its key while the PS button is held; it is down");
        }
        state | i16::MIN
    }

    /// Classes of this process's windows that are not the game's: the runner's backdrops, a
    /// console, and Homestead's own (the windows Homestead itself leaves out when it looks for
    /// the game's).
    pub(super) fn not_the_game(class: &str) -> bool {
        class.starts_with("Homestead")
            || matches!(class, "larp-backdrop" | "bodgy-backdrop" | "ConsoleWindowClass")
    }

    /// `GetForegroundWindow` for a mod: the window in front, but where that is a window of this
    /// process other than the mod's own (the runner's presentation window, or the title's
    /// window after a mod window closed), the game's window as the mod finds it: the title's
    /// shown `sgaWindowClass` window, else the largest shown window of this process.
    unsafe extern "system" fn foreground() -> usize {
        use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
        use windows_sys::Win32::System::Threading::GetCurrentProcessId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetClientRect, GetWindowThreadProcessId, IsWindowVisible,
        };
        // SAFETY: user32's function, saved before its import was replaced.
        let real: unsafe extern "system" fn() -> usize = unsafe { std::mem::transmute(REAL_FOREGROUND.load(Ordering::Relaxed)) };
        let front = unsafe { real() };
        let class = |hwnd: HWND| {
            let mut buf = [0u16; 64];
            // SAFETY: a window handle and our buffer of its length.
            let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), 64) }.max(0) as usize;
            String::from_utf16_lossy(&buf[..n])
        };
        let mut pid = 0;
        // SAFETY: a window handle (or none) and our out value.
        unsafe { GetWindowThreadProcessId(front as HWND, &mut pid) };
        if front == 0 || pid != unsafe { GetCurrentProcessId() } || class(front as HWND).starts_with("Homestead") {
            return front;
        }
        #[derive(Default)]
        struct Found {
            game: usize,
            largest: (i64, usize),
        }
        unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> i32 {
            // SAFETY: `found` is ours for the enumeration.
            let found = unsafe { &mut *(found as *mut Found) };
            let mut pid = 0;
            // SAFETY: a window handle from the enumeration.
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid != unsafe { GetCurrentProcessId() } || unsafe { IsWindowVisible(hwnd) } == 0 {
                return 1;
            }
            let mut buf = [0u16; 64];
            let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), 64) }.max(0) as usize;
            let class = String::from_utf16_lossy(&buf[..n]);
            if class == "sgaWindowClass" {
                found.game = hwnd as usize;
            } else if !not_the_game(&class) {
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                unsafe { GetClientRect(hwnd, &mut r) };
                let area = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
                if area > found.largest.0 {
                    found.largest = (area, hwnd as usize);
                }
            }
            1
        }
        let mut found = Found::default();
        // SAFETY: `found` outlives the enumeration.
        unsafe { EnumWindows(Some(visit), &raw mut found as LPARAM) };
        if found.game != 0 {
            found.game
        } else if found.largest.1 != 0 {
            found.largest.1
        } else {
            front
        }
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

    /// `GetModuleHandleW`: VISE's core is the runner's stand-in (`super::vise_gameui`).
    unsafe extern "system" fn module_w(name: *const u16) -> usize {
        if !name.is_null() {
            // SAFETY: the caller's NUL-terminated name.
            let wide = unsafe { std::slice::from_raw_parts(name, (0..).take_while(|&i| *name.add(i) != 0).count()) };
            if let Some(core) = super::vise_gameui::core_module(String::from_utf16_lossy(wide).as_bytes()) {
                return core;
            }
        }
        // SAFETY: the real function, with the caller's argument.
        unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(name) as usize }
    }

    /// [`module_w`] for a VISE plugin: `ViceHook.dll` too (`super::vicehook`).
    unsafe extern "system" fn module_w_plugin(name: *const u16) -> usize {
        if !name.is_null() {
            // SAFETY: the caller's NUL-terminated name.
            let wide = unsafe { std::slice::from_raw_parts(name, (0..).take_while(|&i| *name.add(i) != 0).count()) };
            if let Some(ours) = super::vicehook::module(String::from_utf16_lossy(wide).as_bytes()) {
                return ours;
            }
        }
        // SAFETY: as `module_w`'s.
        unsafe { module_w(name) }
    }

    /// [`module_a`] for a VISE plugin: `ViceHook.dll` too (`super::vicehook`).
    unsafe extern "system" fn module_a_plugin(name: *const u8) -> usize {
        // SAFETY: the caller's NUL-terminated name.
        if !name.is_null() && let Some(ours) = super::vicehook::module(unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes()) {
            return ours;
        }
        // SAFETY: as `module_a`'s.
        unsafe { module_a(name) }
    }

    /// `GetModuleHandleA`, as [`module_w`].
    unsafe extern "system" fn module_a(name: *const u8) -> usize {
        // SAFETY: the caller's NUL-terminated name.
        if !name.is_null() {
            // SAFETY: the caller's NUL-terminated name.
            let name = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes();
            if let Some(core) = super::vise_gameui::core_module(name) {
                return core;
            }
        }
        // SAFETY: the real function, with the caller's argument.
        unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(name) as usize }
    }

    unsafe extern "system" fn get_proc(module: usize, name: *const u8) -> usize {
        // VISE's core's exports, when the module is its stand-in.
        // SAFETY: a name pointer (not an ordinal) is the caller's NUL-terminated name.
        if name as usize > 0xFFFF {
            // SAFETY: as above.
            let symbol = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes();
            // ViceHook's drawing (`super::vicehook`), when the module is what `ViceHook.dll` gave.
            if let Some(ours) = super::vise_gameui::export(module, symbol).or_else(|| super::vicehook::export(module, symbol)) {
                return ours;
            }
        }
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
        unsafe { answer(&REAL_STATE, user, out, false, false) }
    }

    /// A mod that imports XInput itself: as [`state`].
    unsafe extern "system" fn state_static(user: u32, out: *mut u8) -> u32 {
        unsafe { answer(&REAL_STATE, user, out, false, false) }
    }

    /// Homestead's XInput import: its wheel opens on View held, so the PS button held is its View
    /// (`larp_hle::modules::gameinput::ps_held`) and the touchpad's press (View) is only the
    /// title's map. B the PS button's hold sends to close another mod's list is not its.
    unsafe extern "system" fn state_homestead(user: u32, out: *mut u8) -> u32 {
        unsafe { answer(&REAL_STATE, user, out, false, true) }
    }

    unsafe extern "system" fn state_ex(user: u32, out: *mut u8) -> u32 {
        unsafe { answer(&REAL_STATE_EX, user, out, true, false) }
    }

    /// XINPUT_GAMEPAD's View (Back).
    const VIEW: u16 = 0x0020;

    /// `buttons` as Homestead gets them: View only while the PS button is held.
    fn ps_as_view(buttons: u16, ps: bool) -> u16 {
        (buttons & !VIEW) | if ps { VIEW } else { 0 }
    }

    #[test]
    fn homestead_s_view_is_the_ps_button() {
        // The touchpad (View) with A: A stays, View goes; PS held: View.
        assert_eq!(ps_as_view(0x1000 | VIEW, false), 0x1000);
        assert_eq!(ps_as_view(0x1000, true), 0x1000 | VIEW);
        assert_eq!(ps_as_view(0, false), 0);
    }

    /// XInput's own answer where it has a pad; for pad 0 where it has none, the host's first pad.
    unsafe fn answer(real: &AtomicUsize, user: u32, out: *mut u8, guide: bool, homestead: bool) -> u32 {
        // SAFETY: XInput's function, kept from its GetProcAddress.
        let real: GetState = unsafe { std::mem::transmute(real.load(Ordering::Relaxed)) };
        let code = unsafe { real(user, out) };
        if user != 0 || out.is_null() {
            return code;
        }
        // A press of B while the runner's menus or the title's pause menu open: an overlay the
        // mod has open closes (`close_mod_overlays`).
        let close = larp_hle::modules::gameinput::xinput_close_press_for(homestead);
        let ps = homestead && larp_hle::modules::gameinput::ps_held();
        if homestead {
            static ASKED: AtomicUsize = AtomicUsize::new(0);
            if ASKED.fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::info!(code, "homestead: its XInput is asked for the pad");
            }
        }
        if code == 0 {
            // XInput's own pad (an Xbox pad, or DS4Windows' stand-in for a DualSense): its Guide
            // presses are the mod's as XInput gives them (a tap opens Meritline's list; holding
            // it opens the runner's menu, which closes the list).
            // SAFETY: XInput's own answer in the caller's XINPUT_STATE, 16 bytes; its packet
            // number marked as another while it is changed.
            unsafe {
                let w = out.add(4).cast::<u16>();
                let was = w.read_unaligned();
                let mut b = was;
                if close {
                    b |= 0x2000;
                }
                if homestead {
                    b = ps_as_view(b, ps);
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
        if homestead {
            buttons = ps_as_view(buttons, ps);
        }
        let (lt, rt) = larp_hle::modules::gameinput::xinput_triggers();
        let sticks = larp_hle::modules::gameinput::xinput_sticks();
        let now = u32::from(buttons) | u32::from(lt) << 16 | u32::from(rt) << 24;
        let moved = sticks.iter().enumerate().fold(0u64, |all, (i, &v)| all | u64::from(v as u16) << (16 * i));
        if (LAST.swap(now, Ordering::Relaxed) != now) | (LAST_STICKS.swap(moved, Ordering::Relaxed) != moved) {
            PACKET.fetch_add(1, Ordering::Relaxed);
        }
        // XINPUT_STATE: the packet number, then XINPUT_GAMEPAD (buttons, triggers, then the sticks:
        // a mod's wheel is pointed at with one, as Homestead's is).
        let mut state = [0u8; 16];
        state[..4].copy_from_slice(&PACKET.load(Ordering::Relaxed).to_le_bytes());
        state[4..6].copy_from_slice(&buttons.to_le_bytes());
        state[6] = lt;
        state[7] = rt;
        for (i, v) in sticks.iter().enumerate() {
            state[8 + 2 * i..10 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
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

fn mod_dirs() -> Vec<PathBuf> {
    let env_dir = std::env::var_os("LARP_MODS_DIR").map(PathBuf::from).filter(|dir| !dir.as_os_str().is_empty());
    let only = std::env::var("LARP_MODS_DIR_ONLY").is_ok_and(|v| v.trim() == "1");
    let exclusive = only && env_dir.is_some();
    let exe_mods = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("mods")));
    let mut dirs = mod_dirs_from(env_dir, only, exe_mods);
    if exclusive {
        return dirs;
    }
    // [nvfix] Then the package root's `mods` (beside `bin\`), the program's own, and
    // `%LOCALAPPDATA%\larp\mods`.
    let mut more = Vec::new();
    if let Some(bin_dir) = larp_core::launch::program_dir() {
        more.extend(bin_dir.parent().map(|root| root.join("mods")));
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

/// Search the configured folder first. Exclusive mode needs a nonempty
/// override, otherwise keep loading mods beside the executable.
fn mod_dirs_from(env_dir: Option<PathBuf>, only: bool, exe_mods: Option<PathBuf>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = env_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        dirs.push(dir);
        if only {
            return dirs;
        }
    }
    if let Some(dir) = exe_mods {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Pending resolution patches. The title can still report a listed size
/// when the mod renders to a different output and UI target.
#[derive(Clone, Copy)]
pub struct UltrawideTarget {
    pub output: (u32, u32),
    pub ui: (u32, u32),
    pub hosted: bool,
}

static ULTRAWIDE_TARGET: std::sync::OnceLock<UltrawideTarget> = std::sync::OnceLock::new();

pub fn ultrawide_target() -> Option<UltrawideTarget> {
    ULTRAWIDE_TARGET.get().copied()
}

#[derive(Debug, PartialEq, Eq)]
enum ResolutionPath {
    Title,
    Hosted((u32, u32)),
    Ini,
}

fn resolution_path(requested: Option<(u32, u32)>, toggled: bool) -> ResolutionPath {
    match requested {
        Some((w, h)) if larp_game::settings::title_lists(w, h) => {
            if toggled {
                tracing::info!("explicit {w}x{h}: Ultrawide toggle ignored");
            }
            ResolutionPath::Title
        }
        Some(size) => ResolutionPath::Hosted(size),
        None if toggled => ResolutionPath::Ini,
        None => ResolutionPath::Title,
    }
}

/// Start only the patches needed by the selected output. Hosted sizes leave
/// heap, page pool and back-buffer sizing to the runtime.
pub fn start_ultrawide(game_dir: Option<&Path>) {
    let toggled = std::env::var("LARP_ULTRAWIDE").is_ok_and(|v| v.trim() == "1");
    let custom = match resolution_path(requested_resolution(), toggled) {
        ResolutionPath::Title => return,
        ResolutionPath::Hosted(size) => Some(size),
        ResolutionPath::Ini => None,
    };
    let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("ultrawide"))) else {
        return;
    };
    let started = larp_ultrawide::start_at(dir, game_dir.map(Path::to_path_buf), custom);
    if started.patching
        && let Some(output) = started.res
    {
        let _ = ULTRAWIDE_TARGET.set(UltrawideTarget {
            output,
            ui: started.ui.unwrap_or(output),
            hosted: started.hosted,
        });
        larp_hle::settings::any_size_patches(larp_ultrawide::settle);
    }
    let res = started.res.map_or("the title's own".to_string(), |(w, h)| format!("{w}x{h}"));
    tracing::info!(res = %res, patching = started.patching, toggled, hosted = started.hosted, "ultrawide on");
    match custom {
        Some(_) => eprintln!(
            "Resolution {res} requests the built-in VI-Ultrawide patches by outcome. This preset ignores uw-options.ini."
        ),
        None => eprintln!(
            "Ultrawide on (VI-Ultrawide by outcome): {res} resolution; options in {}.",
            started.ini.display()
        ),
    }
}

fn requested_resolution() -> Option<(u32, u32)> {
    larp_game::settings::output_choice(&std::env::var("LARP_RESOLUTION").ok()?)
}

/// [nvfix] The icon of a mod's phone app in the dock (`larp_hle::modapp`): the first mods
/// folder's `larp-dock-icon.txt` (`larp_hle::phonelayout::parse_icon`). None: the dock is the
/// runner's two apps.
fn dock_icon(dirs: &[PathBuf]) {
    let Some(path) = dirs.iter().map(|d| d.join("larp-dock-icon.txt")).find(|p| p.is_file()) else { return };
    match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| larp_hle::phonelayout::parse_icon(&t)) {
        Ok(shapes) => {
            let n = shapes.len();
            if larp_hle::phonelayout::dock_icon(shapes) {
                tracing::info!(path = %path.display(), shapes = n, "mod: a mod's app's icon for the phone's dock");
            }
        }
        Err(e) => tracing::warn!(path = %path.display(), "mod: the dock icon is not read: {e}"),
    }
}

/// Loads the `.dll` and `.asi` mods ([`mod_dirs`], [`load_folders`]), unless
/// `LARP_NO_MODS=1`.
pub fn load_mods() {
    if std::env::var("LARP_NO_MODS").is_ok_and(|v| v.trim() == "1") {
        tracing::info!("mods: off (LARP_NO_MODS=1)");
        return;
    }
    let dirs = mod_dirs();
    dock_icon(&dirs);
    let folders: Vec<Vec<PathBuf>> = dirs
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
    // [nvfix] A mod that links ViceHook.dll (VIewpoint) finds the runner's loaded (`vicehook`).
    vicehook::stub_for(&folders.concat());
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
    use super::{ModEvent, load_folders, mod_dirs_from};
    use std::path::PathBuf;

    #[test]
    fn explicit_resolution_takes_precedence_over_ultrawide_options() {
        use super::{ResolutionPath::*, resolution_path};
        for toggled in [false, true] {
            assert_eq!(resolution_path(Some((2560, 1440)), toggled), Title);
            for size in [(3440, 1440), (2560, 1080)] {
                assert_eq!(resolution_path(Some(size), toggled), Hosted(size));
            }
        }
        assert_eq!(resolution_path(None, true), Ini);
        assert_eq!(resolution_path(None, false), Title);
    }

    #[test]
    fn configured_mods_precede_executable_mods_without_duplicates() {
        let dirs = |dir: &str| mod_dirs_from(Some(dir.into()), false, Some("mods".into()));
        assert_eq!(dirs("custom"), [PathBuf::from("custom"), PathBuf::from("mods")]);
        assert_eq!(dirs("mods"), [PathBuf::from("mods")]);
    }

    #[test]
    fn exclusive_mods_skip_executable_mods() {
        assert_eq!(mod_dirs_from(Some("custom".into()), true, Some("mods".into())), [PathBuf::from("custom")]);
    }

    #[test]
    fn exclusive_mods_need_a_nonempty_override() {
        for dir in [None, Some(PathBuf::new())] {
            assert_eq!(mod_dirs_from(dir, true, Some("mods".into())), [PathBuf::from("mods")]);
        }
        assert!(mod_dirs_from(None, true, None).is_empty());
    }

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
