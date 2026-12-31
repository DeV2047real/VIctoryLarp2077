//! [nvfix] The runner's ViceHook.dll for the plugins that link it (VIewpoint 1.1.0): a DLL the
//! runner writes ([`build`]), whose exports are jumps through a table the runner fills with the
//! functions here. After ViceHook's SDK (`inc/main.h`, ViceHook 0.38) and VISE 1.2.1's ViceHook
//! layer (`compat/vicehook`, MIT, letilav0).
//!
//! What it has: scripts as fibers in the runner's script tick (`scriptRegister`, `scriptWait`),
//! natives by hash (`nativeInit`, `nativePush64`, `nativeCall`, through the runner's own map), keys
//! and pad buttons to `keyboardHandlerRegister`'s handlers, the first pad (`getPadState`), the
//! overlay (`drawRect`, `drawText`, `getTextWidth`), notifications, the title's base and a log line.
//! What it has not (raycast, camera view mode, blocking the game's input, textures) a plugin finds
//! missing with `GetProcAddress`, as under an older ViceHook.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use larp_gpu::overlay::moddraw::Draw;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn ConvertThreadToFiber(param: *mut c_void) -> *mut c_void;
    fn CreateFiberEx(commit: usize, reserve: usize, flags: u32, start: unsafe extern "system" fn(*mut c_void), param: *mut c_void) -> *mut c_void;
    fn SwitchToFiber(fiber: *mut c_void);
    fn DeleteFiber(fiber: *mut c_void);
    fn IsThreadAFiber() -> i32;
    fn GetCurrentProcessId() -> u32;
}
#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn GetForegroundWindow() -> *mut c_void;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
    fn MapVirtualKeyW(code: u32, map: u32) -> u32;
}

/// The fiber this thread runs now (`NtCurrentTeb()->NtTib.FiberData`).
fn current_fiber() -> *mut c_void {
    let v: *mut c_void;
    // SAFETY: reads the TEB's FiberData, as `GetCurrentFiber` does.
    unsafe { std::arch::asm!("mov {}, gs:[0x20]", out(reg) v, options(nostack, readonly, preserves_flags)) };
    v
}

// ---- The DLL ----------------------------------------------------------------------------------

/// The exports, sorted (the loader looks names up by binary search), and what each runs.
fn exports() -> [(&'static str, usize); 17] {
    [
        ("drawRect", super::draw_rect as *const () as usize),
        ("drawText", super::draw_text as *const () as usize),
        ("getGameBase", game_base as *const () as usize),
        ("getHookVersion", hook_version as *const () as usize),
        ("getPadState", pad_state as *const () as usize),
        ("getTextWidth", super::text_width as *const () as usize),
        ("keyboardHandlerRegister", key_register as *const () as usize),
        ("keyboardHandlerUnregister", key_unregister as *const () as usize),
        ("logLine", log_line as *const () as usize),
        ("nativeCall", native_call as *const () as usize),
        ("nativeInit", native_init as *const () as usize),
        ("nativePush64", native_push as *const () as usize),
        ("scriptRegister", script_register as *const () as usize),
        ("scriptRegisterAdditionalThread", script_register as *const () as usize),
        ("scriptUnregister", script_unregister as *const () as usize),
        ("scriptWait", script_wait as *const () as usize),
        ("showNotification", show_notification as *const () as usize),
    ]
}

const TEXT_RVA: u32 = 0x1000;
const DATA_RVA: u32 = 0x2000;

fn align(v: usize, to: usize) -> usize {
    v.div_ceil(to) * to
}

/// A DLL named ViceHook.dll exporting `names`: export `i` is `jmp [slot i]`, the slots being the
/// first 8 * n bytes of its writable section (at [`DATA_RVA`]), which the runner fills after
/// loading it. No imports, no entry point, no code but the jumps.
pub(super) fn build(names: &[&str]) -> Vec<u8> {
    let n = names.len();
    debug_assert!(names.windows(2).all(|w| w[0] < w[1]), "export names sorted");
    // .text: the jumps, 8 bytes each.
    let mut text = Vec::with_capacity(8 * n);
    for i in 0..n {
        let from = TEXT_RVA as i64 + 8 * i as i64 + 6;
        let slot = DATA_RVA as i64 + 8 * i as i64;
        text.extend([0xFF, 0x25]);
        text.extend(((slot - from) as i32).to_le_bytes());
        text.extend([0xCC, 0xCC]);
    }
    // .data: slots, export directory, its tables and names, a relocation block of no entries.
    let mut data = vec![0u8; 8 * n];
    while data.len() % 16 != 0 {
        data.push(0);
    }
    let dir = data.len();
    data.resize(dir + 40, 0);
    let funcs = data.len();
    data.resize(funcs + 4 * n, 0);
    let name_ptrs = data.len();
    data.resize(name_ptrs + 4 * n, 0);
    let ordinals = data.len();
    data.resize(ordinals + 2 * n, 0);
    let dll_name = data.len();
    data.extend(b"ViceHook.dll\0");
    let rva = |off: usize| DATA_RVA + off as u32;
    let put32 = |d: &mut Vec<u8>, at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
    for (i, name) in names.iter().enumerate() {
        let at = data.len();
        data.extend(name.as_bytes());
        data.push(0);
        put32(&mut data, funcs + 4 * i, TEXT_RVA + 8 * i as u32);
        put32(&mut data, name_ptrs + 4 * i, rva(at));
        data[ordinals + 2 * i..ordinals + 2 * i + 2].copy_from_slice(&(i as u16).to_le_bytes());
    }
    let dir_size = data.len() - dir;
    put32(&mut data, dir + 12, rva(dll_name));
    put32(&mut data, dir + 16, 1); // ordinal base
    put32(&mut data, dir + 20, n as u32);
    put32(&mut data, dir + 24, n as u32);
    put32(&mut data, dir + 28, rva(funcs));
    put32(&mut data, dir + 32, rva(name_ptrs));
    put32(&mut data, dir + 36, rva(ordinals));
    while data.len() % 4 != 0 {
        data.push(0);
    }
    let reloc = data.len();
    data.extend(TEXT_RVA.to_le_bytes());
    data.extend(12u32.to_le_bytes());
    data.extend([0u8; 4]); // two IMAGE_REL_BASED_ABSOLUTE entries: nothing to fix

    const FILE_ALIGN: usize = 0x200;
    const HEADERS: usize = 0x200;
    let text_raw = align(text.len(), FILE_ALIGN);
    let data_raw = align(data.len(), FILE_ALIGN);
    assert!(text.len() <= 0x1000, "the jumps fit before the data");
    let image_size = DATA_RVA as usize + align(data.len(), 0x1000);

    let mut f = vec![0u8; HEADERS];
    f[0..2].copy_from_slice(b"MZ");
    f[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    let mut h = Vec::new();
    h.extend(b"PE\0\0");
    // COFF header: x64, two sections, an executable DLL that takes large addresses.
    h.extend(0x8664u16.to_le_bytes());
    h.extend(2u16.to_le_bytes());
    h.extend([0u8; 12]);
    h.extend(240u16.to_le_bytes());
    h.extend(0x2022u16.to_le_bytes());
    // Optional header (PE32+).
    h.extend(0x20Bu16.to_le_bytes());
    h.extend([14u8, 0]);
    h.extend((text_raw as u32).to_le_bytes()); // SizeOfCode
    h.extend((data_raw as u32).to_le_bytes()); // SizeOfInitializedData
    h.extend(0u32.to_le_bytes()); // SizeOfUninitializedData
    h.extend(0u32.to_le_bytes()); // AddressOfEntryPoint: none
    h.extend(TEXT_RVA.to_le_bytes()); // BaseOfCode
    h.extend(0x1_8000_0000u64.to_le_bytes()); // ImageBase
    h.extend(0x1000u32.to_le_bytes());
    h.extend((FILE_ALIGN as u32).to_le_bytes());
    for v in [6u16, 0, 0, 0, 6, 0] {
        h.extend(v.to_le_bytes()); // OS, image, subsystem versions
    }
    h.extend(0u32.to_le_bytes()); // Win32VersionValue
    h.extend((image_size as u32).to_le_bytes());
    h.extend((HEADERS as u32).to_le_bytes());
    h.extend(0u32.to_le_bytes()); // CheckSum
    h.extend(2u16.to_le_bytes()); // Windows GUI
    h.extend(0x0160u16.to_le_bytes()); // high-entropy ASLR, dynamic base, NX
    for v in [0x10_0000u64, 0x1000, 0x10_0000, 0x1000] {
        h.extend(v.to_le_bytes());
    }
    h.extend(0u32.to_le_bytes()); // LoaderFlags
    h.extend(16u32.to_le_bytes());
    for i in 0..16 {
        let (r, size) = match i {
            0 => (rva(dir), dir_size as u32),
            5 => (rva(reloc), 12),
            _ => (0, 0),
        };
        h.extend(r.to_le_bytes());
        h.extend(size.to_le_bytes());
    }
    let section = |h: &mut Vec<u8>, name: &[u8; 8], vsize: usize, va: u32, raw: usize, at: usize, flags: u32| {
        h.extend(name);
        h.extend((vsize as u32).to_le_bytes());
        h.extend(va.to_le_bytes());
        h.extend((raw as u32).to_le_bytes());
        h.extend((at as u32).to_le_bytes());
        h.extend([0u8; 12]);
        h.extend(flags.to_le_bytes());
    };
    section(&mut h, b".text\0\0\0", text.len(), TEXT_RVA, text_raw, HEADERS, 0x6000_0020);
    section(&mut h, b".data\0\0\0", data.len(), DATA_RVA, data_raw, HEADERS + text_raw, 0xC000_0040);
    f[0x40..0x40 + h.len()].copy_from_slice(&h);
    text.resize(text_raw, 0xCC);
    data.resize(data_raw, 0);
    f.extend(text);
    f.extend(data);
    f
}

/// Whether the PE file at `path` imports ViceHook.dll.
pub(super) fn imports_vicehook(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|d| imports(&d).iter().any(|n| n.eq_ignore_ascii_case("vicehook.dll")))
}

/// The DLL names a PE image's import directory lists (empty for anything unreadable).
fn imports(d: &[u8]) -> Vec<String> {
    let u16_at = |o: usize| d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut out = Vec::new();
    let Some(pe) = u32_at(0x3C).map(|v| v as usize) else { return out };
    if d.get(pe..pe + 4) != Some(b"PE\0\0") || u16_at(pe + 24) != Some(0x20B) {
        return out;
    }
    let (Some(sections), Some(opt_size)) = (u16_at(pe + 6), u16_at(pe + 20)) else { return out };
    let Some(import_rva) = u32_at(pe + 24 + 112 + 8) else { return out };
    let table = pe + 24 + opt_size as usize;
    let to_file = |rva: u32| -> Option<usize> {
        (0..sections as usize).find_map(|i| {
            let s = table + 40 * i;
            let (vsize, va, raw, at) = (u32_at(s + 8)?, u32_at(s + 12)?, u32_at(s + 16)?, u32_at(s + 20)?);
            (rva >= va && rva < va + vsize.max(raw)).then(|| (rva - va + at) as usize)
        })
    };
    let Some(mut desc) = to_file(import_rva) else { return out };
    for _ in 0..256 {
        let Some(name_rva) = u32_at(desc + 12) else { break };
        if name_rva == 0 {
            break;
        }
        if let Some(at) = to_file(name_rva)
            && let Some(len) = d.get(at..).and_then(|r| r.iter().position(|&b| b == 0))
        {
            out.push(String::from_utf8_lossy(&d[at..at + len]).into_owned());
        }
        desc += 20;
    }
    out
}

/// Writes and loads the runner's ViceHook.dll when a mod in `files` links one and none of them is
/// a ViceHook of its own. Before the mods load: their loader then finds it loaded.
pub fn stub_for(files: &[PathBuf]) {
    let named = |p: &PathBuf, n: &str| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n));
    if files.iter().any(|p| named(p, "ViceHook.dll")) {
        return;
    }
    let Some(user) = files.iter().find(|p| imports_vicehook(p)) else { return };
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("larp").join("vicehook"))
        .unwrap_or_else(|| std::env::temp_dir().join("larp-vicehook"));
    let path = dir.join("ViceHook.dll");
    let list = exports();
    let names: Vec<&str> = list.iter().map(|(n, _)| *n).collect();
    let image = build(&names);
    if std::fs::read(&path).ok().as_deref() != Some(&image[..]) {
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &image)) {
            tracing::warn!(path = %path.display(), "vicehook: the runner's ViceHook.dll is not written ({e}): {} will not load", user.display());
            return;
        }
    }
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: a NUL-terminated path; the DLL has no code that runs on load.
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide.as_ptr()) } as usize;
    if base == 0 {
        tracing::warn!(path = %path.display(), "vicehook: the runner's ViceHook.dll did not load");
        return;
    }
    for (i, (_, f)) in list.iter().enumerate() {
        // SAFETY: slot `i` of the writable section `build` laid out, in the image just loaded.
        unsafe { ((base + DATA_RVA as usize + 8 * i) as *mut usize).write_volatile(*f) };
    }
    tracing::info!(path = %path.display(), plugin = %user.display(), exports = list.len(), "vicehook: the runner's ViceHook.dll is loaded for the plugins that link it");
    super::flush_tick();
    larp_hle::script::on_tick(Arc::new(|_| tick()));
}

// ---- Scripts ----------------------------------------------------------------------------------

struct Script {
    module: usize,
    entry: usize,
    fiber: usize,
    wake: Option<Instant>,
    done: bool,
    gone: bool,
}

static SCRIPTS: Mutex<Vec<Script>> = Mutex::new(Vec::new());
static HANDLERS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

thread_local! {
    /// While a script's fiber runs: its fiber, the fiber to go back to, what it asked.
    static RUNNING: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static WAIT: Cell<Option<u32>> = const { Cell::new(None) };
    static ENDED: Cell<bool> = const { Cell::new(false) };
}

extern "C" fn script_register(module: usize, main: usize) {
    if main == 0 {
        return;
    }
    let mut s = SCRIPTS.lock().unwrap_or_else(PoisonError::into_inner);
    s.push(Script { module, entry: main, fiber: 0, wake: None, done: false, gone: false });
    tracing::info!(module = format_args!("{module:#x}"), "vicehook: a plugin registered its script");
}

extern "C" fn script_unregister(module: usize) {
    let mut s = SCRIPTS.lock().unwrap_or_else(PoisonError::into_inner);
    for script in s.iter_mut().filter(|s| s.module == module) {
        script.gone = true;
    }
}

extern "C" fn script_wait(ms: u32) {
    let (fiber, back) = RUNNING.with(Cell::get);
    if fiber == 0 || current_fiber() as usize != fiber {
        return;
    }
    WAIT.with(|w| w.set(Some(ms)));
    // SAFETY: back to the tick's fiber, on this thread; it switches back here later.
    unsafe { SwitchToFiber(back as *mut c_void) };
}

unsafe extern "system" fn fiber_main(entry: *mut c_void) {
    // SAFETY: the plugin's `void (*main)()`, as registered.
    let main: extern "C" fn() = unsafe { std::mem::transmute(entry) };
    main();
    // A script's main should never return; one that does has ended. A fiber must never return.
    loop {
        ENDED.with(|e| e.set(true));
        let (_, back) = RUNNING.with(Cell::get);
        // SAFETY: back to the tick's fiber.
        unsafe { SwitchToFiber(back as *mut c_void) };
    }
}

/// Once per frame on the script thread: keys to the handlers, then each script whose wait is over.
fn tick() {
    keys();
    let now = Instant::now();
    let mut i = 0;
    loop {
        let run = {
            let mut s = SCRIPTS.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(script) = s.get_mut(i) else { break };
            if script.gone || script.done {
                if script.fiber != 0 {
                    // SAFETY: a fiber of ours that is not running.
                    unsafe { DeleteFiber(script.fiber as *mut c_void) };
                }
                if script.gone {
                    s.remove(i);
                    continue;
                }
                script.fiber = 0;
                i += 1;
                continue;
            }
            if script.wake.is_some_and(|w| w > now) {
                i += 1;
                continue;
            }
            if script.fiber == 0 {
                // SAFETY: a fiber with its own 1 MB stack, starting at the plugin's main.
                let fiber = unsafe { CreateFiberEx(64 * 1024, 1024 * 1024, 1, fiber_main, script.entry as *mut c_void) };
                if fiber.is_null() {
                    tracing::warn!("vicehook: no fiber for a plugin's script");
                    script.done = true;
                    i += 1;
                    continue;
                }
                script.fiber = fiber as usize;
            }
            script.fiber
        };
        // SAFETY: the script thread becomes a fiber once (or is one); then this one runs the
        // script up to its next scriptWait.
        let back = unsafe {
            if IsThreadAFiber() == 0 {
                ConvertThreadToFiber(std::ptr::null_mut());
            }
            current_fiber() as usize
        };
        RUNNING.with(|r| r.set((run, back)));
        WAIT.with(|w| w.set(None));
        ENDED.with(|e| e.set(false));
        // SAFETY: as above.
        unsafe { SwitchToFiber(run as *mut c_void) };
        RUNNING.with(|r| r.set((0, 0)));
        let (waited, ended) = (WAIT.with(Cell::get), ENDED.with(Cell::get));
        let mut s = SCRIPTS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(script) = s.get_mut(i).filter(|s| s.fiber == run) {
            if ended {
                script.done = true;
                tracing::info!("vicehook: a plugin's script ended");
            }
            script.wake = waited.filter(|&ms| ms > 0).map(|ms| now + Duration::from_millis(u64::from(ms)));
        }
        i += 1;
    }
}

// ---- Natives ----------------------------------------------------------------------------------

struct Stage {
    hash: u64,
    args: Vec<u64>,
    ret: [u64; 16],
}

thread_local! {
    static STAGE: RefCell<Stage> = const { RefCell::new(Stage { hash: 0, args: Vec::new(), ret: [0; 16] }) };
}

extern "C" fn native_init(hash: u64) {
    STAGE.with_borrow_mut(|s| {
        s.hash = hash;
        s.args.clear();
    });
}

extern "C" fn native_push(cell: u64) {
    STAGE.with_borrow_mut(|s| {
        if s.args.len() < 32 {
            s.args.push(cell);
        }
    });
}

extern "C" fn native_call() -> *mut u64 {
    STAGE.with_borrow_mut(|s| {
        s.ret = [0; 16];
        if s.hash != 0 && larp_hle::script::in_tick() {
            if let Ok(r) = super::super::vise_abi::invoke(s.hash, &s.args) {
                s.ret[..4].copy_from_slice(&r);
            }
        } else if s.hash != 0 {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(hash = format_args!("{:#018x}", s.hash), "vicehook: a native was called outside a script (refused)");
            }
        }
        s.ret.as_mut_ptr()
    })
}

// ---- Keys and the pad -------------------------------------------------------------------------

type KeyHandler = extern "C" fn(u32, u16, u8, i32, i32, i32, i32);

extern "C" fn key_register(handler: usize) {
    let mut h = HANDLERS.lock().unwrap_or_else(PoisonError::into_inner);
    if handler != 0 && !h.contains(&handler) {
        h.push(handler);
    }
}

extern "C" fn key_unregister(handler: usize) {
    HANDLERS.lock().unwrap_or_else(PoisonError::into_inner).retain(|&h| h != handler);
}

/// XInput's button bits and the virtual keys of pad buttons (`VK_GAMEPAD_*`) ViceHook gives for them.
const PAD_KEYS: [(u16, u8); 14] = [
    (0x1000, 0xC3), // A
    (0x2000, 0xC4), // B
    (0x4000, 0xC5), // X
    (0x8000, 0xC6), // Y
    (0x0200, 0xC7), // right shoulder
    (0x0100, 0xC8), // left shoulder
    (0x0001, 0xCB), // d-pad up
    (0x0002, 0xCC), // down
    (0x0004, 0xCD), // left
    (0x0008, 0xCE), // right
    (0x0010, 0xCF), // menu
    (0x0020, 0xD0), // view
    (0x0040, 0xD1), // left stick
    (0x0080, 0xD2), // right stick
];

fn game_in_front() -> bool {
    // SAFETY: plain queries of the foreground window.
    unsafe {
        let w = GetForegroundWindow();
        let mut pid = 0;
        !w.is_null() && GetWindowThreadProcessId(w, &mut pid) != 0 && pid == GetCurrentProcessId()
    }
}

/// Each key that went down or up since the last frame, to the handlers: the keyboard while the
/// game is in front, the first pad's buttons and triggers always.
fn keys() {
    static DOWN: Mutex<[bool; 256]> = Mutex::new([false; 256]);
    let handlers = HANDLERS.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if handlers.is_empty() {
        return;
    }
    let mut now = [false; 256];
    if game_in_front() {
        for vk in 0x08..=0xFEusize {
            if !(0xC3..=0xDA).contains(&vk) {
                // SAFETY: a plain key query.
                now[vk] = unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0;
            }
        }
    }
    if let Some(buttons) = larp_hle::modules::gameinput::xinput_buttons() {
        for (bit, vk) in PAD_KEYS {
            now[vk as usize] = buttons & bit != 0;
        }
        let (lt, rt) = larp_hle::modules::gameinput::xinput_triggers();
        now[0xC9] = lt > 30;
        now[0xCA] = rt > 30;
    }
    let changed: Vec<(usize, bool)> = {
        let mut down = DOWN.lock().unwrap_or_else(PoisonError::into_inner);
        let c = (0..256).filter(|&vk| down[vk] != now[vk]).map(|vk| (vk, now[vk])).collect();
        *down = now;
        c
    };
    let alt = i32::from(now[0x12]);
    for (vk, is_down) in changed {
        // SAFETY: a plain mapping query.
        let scan = if vk < 0xC3 || vk > 0xDA { (unsafe { MapVirtualKeyW(vk as u32, 0) }) as u8 } else { 0 };
        for &h in &handlers {
            // SAFETY: a handler the plugin registered, with ViceHook's signature.
            let h: KeyHandler = unsafe { std::mem::transmute(h) };
            h(vk as u32, 1, scan, 0, alt, i32::from(!is_down), i32::from(!is_down));
        }
    }
}

/// `VhPad`: XINPUT_GAMEPAD's layout.
#[repr(C)]
struct Pad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    sticks: [i16; 4],
}

extern "C" fn pad_state(out: *mut Pad) -> i32 {
    if out.is_null() {
        return 0;
    }
    use larp_hle::modules::gameinput as gi;
    let pad = gi::xinput_buttons().map(|buttons| {
        let (left_trigger, right_trigger) = gi::xinput_triggers();
        Pad { buttons, left_trigger, right_trigger, sticks: gi::xinput_sticks() }
    });
    let ok = pad.is_some();
    // SAFETY: the plugin's VhPad.
    unsafe { out.write(pad.unwrap_or(Pad { buttons: 0, left_trigger: 0, right_trigger: 0, sticks: [0; 4] })) };
    i32::from(ok)
}

// ---- The rest ---------------------------------------------------------------------------------

extern "C" fn game_base() -> usize {
    larp_hle::script::image_base()
}

/// 0.10.0: the version this has the 0.10 exports of (and fewer).
extern "C" fn hook_version() -> u32 {
    0x000A00
}

fn text(utf8: *const c_char, most: usize) -> Option<String> {
    if utf8.is_null() {
        return None;
    }
    // SAFETY: the plugin's NUL-terminated text.
    let t = unsafe { CStr::from_ptr(utf8) }.to_string_lossy();
    let t: String = t.chars().filter(|c| !c.is_control()).collect();
    let mut end = t.len().min(most);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    (end > 0).then(|| t[..end].to_owned())
}

extern "C" fn log_line(utf8: *const c_char) {
    if let Some(t) = text(utf8, 1000) {
        tracing::info!("vicehook plugin: {t}");
    }
}

static NOTES: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
const NOTE_FOR: Duration = Duration::from_secs(5);

extern "C" fn show_notification(utf8: *const c_char) {
    let Some(t) = text(utf8, 200) else { return };
    tracing::info!("vicehook notification: {t}");
    let mut n = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
    n.push((t, Instant::now()));
    let extra = n.len().saturating_sub(5);
    n.drain(..extra);
    drop(n);
    super::flush_tick();
}

/// The notifications still up, drawn into `frame`: top left, newest last.
pub(super) fn notes(frame: &mut Vec<Draw>) {
    let mut n = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
    n.retain(|(_, at)| at.elapsed() < NOTE_FOR);
    const SIZE: f32 = 0.024;
    for (i, (t, _)) in n.iter().enumerate() {
        let y = 0.05 + 0.042 * i as f32;
        let w = larp_gpu::overlay::moddraw::text_width(t, SIZE);
        frame.push(Draw::Rect { x: 0.015, y: y - 0.006, w: w + 0.016, h: SIZE + 0.012, rgba: 0x0000_00B4 });
        frame.push(Draw::Text { text: t.clone(), x: 0.023, y, size: SIZE, rgba: 0xFFFF_FFFF, align: 0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_are_sorted_and_the_dll_lists_them() {
        let list = exports();
        let names: Vec<&str> = list.iter().map(|(n, _)| *n).collect();
        assert!(names.windows(2).all(|w| w[0] < w[1]));
        let image = build(&names);
        assert_eq!(&image[..2], b"MZ");
        assert_eq!(&image[0x40..0x44], b"PE\0\0");
        assert!(imports(&image).is_empty());
        // The first jump goes to the first slot: FF 25 rel32, from the end of the jump.
        let text = 0x200;
        assert_eq!(&image[text..text + 2], &[0xFF, 0x25]);
        let rel = i32::from_le_bytes(image[text + 2..text + 6].try_into().unwrap());
        assert_eq!(TEXT_RVA as i64 + 6 + rel as i64, DATA_RVA as i64);
    }

    #[test]
    fn windows_loads_it_and_its_exports_jump_to_the_slots() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        extern "C" fn seven() -> u32 {
            7
        }
        let dir = std::env::temp_dir().join(format!("larp-vicehook-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ViceHook.dll");
        std::fs::write(&path, build(&["alpha", "getHookVersion"])).unwrap();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: the DLL just built: no imports, no entry point.
        let base = unsafe { LoadLibraryW(wide.as_ptr()) };
        assert!(!base.is_null(), "the loader takes it: {}", std::io::Error::last_os_error());
        // SAFETY: slot 1 of the image just loaded, then its export, a jump through that slot.
        unsafe {
            ((base as usize + DATA_RVA as usize + 8) as *mut usize).write_volatile(seven as *const () as usize);
            let f = GetProcAddress(base, c"getHookVersion".as_ptr().cast()).expect("exported");
            let f: extern "C" fn() -> u32 = std::mem::transmute(f);
            assert_eq!(f(), 7);
            assert!(GetProcAddress(base, c"scriptWait".as_ptr().cast()).is_none());
        }
    }

    #[test]
    fn imports_of_a_linked_plugin() {
        // An image of ours, with an import directory added by hand pointing at "ViceHook.dll".
        let mut image = build(&["a"]);
        let name_at = image.len();
        image.extend(b"ViceHook.dll\0\0\0\0");
        let desc_at = image.len();
        image.extend([0u8; 40]);
        // Make the .data section cover the bytes added: file offset == rva - DATA_RVA + data raw.
        let data_raw = 0x400;
        let rva = |off: usize| (off - data_raw) as u32 + DATA_RVA;
        image[desc_at + 12..desc_at + 16].copy_from_slice(&rva(name_at).to_le_bytes());
        let pe = 0x40;
        image[pe + 24 + 120..pe + 24 + 124].copy_from_slice(&rva(desc_at).to_le_bytes());
        let sec = pe + 24 + 240 + 40;
        image[sec + 8..sec + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        let raw = (image.len() - data_raw) as u32;
        image[sec + 16..sec + 20].copy_from_slice(&raw.to_le_bytes());
        assert_eq!(imports(&image), ["ViceHook.dll"]);
    }
}
