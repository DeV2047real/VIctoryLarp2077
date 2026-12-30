//! [nvfix] The title's natives, called by the runner's own mod ports (`apps/larp` `mods::vise_abi`,
//! `mods::florida`) on the title's script thread, without VISE.
//!
//! After VISE 1.1.0 (MIT, letilav0), `core/src/core_dll.cpp`:
//! - **Where.** The script interpreter (`scrThread` run, title+0x3DE2550 in 1.0.2.1) is detoured;
//!   our ticks run on entry, before the script itself, where the thread's frame is live.
//! - **When.** At most once per game frame (`MISC::GET_FRAME_COUNT`), only on a thread whose title
//!   TLS block names a title thread (+0x1454 is not -1), and only while the running game script has
//!   a resource container (VISE's `script_context` function, found by its bytes).
//! - **How.** A native is its handler (`profiles/natives.1.0.2.1.json`, [`natives::NATIVES`]),
//!   called with `{args, result, count, 0}`; results go to a zeroed 16-word scratch (some handlers
//!   write up to 10 words).
//!
//! VISE also guards each call against faults; Rust has no such guard here, so natives are only
//! called from inside a tick of ours and only those in the table.

pub mod natives;
pub mod vise_own;

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// The interpreter's first instructions in 1.0.2.1: push r15; push r14; push r13.
const INTERP_ENTRY: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
/// The interpreter's offset in 1.0.2.1 (VISE `profiles/1.0.2.1.json` `hooks.script_tick`).
const INTERP_RVA: usize = 0x03DE_2550;
/// The rest of its prologue, checked before hooking: push r12 .. sub rsp, 0x4D8.
const INTERP_REST: [u8; 13] = [0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xD8, 0x04, 0x00, 0x00];
/// VISE's `script_context` function: the running script's resource container, or null.
const CONTEXT_PATTERN: &str = "56 48 83 EC 30 48 8D 74 24 2C 48 89 F1 E8 ?? ?? ?? ?? 8B 0E E8 ?? ?? ?? ?? 48 85 C0 74 ?? 48 8B 80 78 03 00 00";
/// Where a title thread's id is in its TLS block (`ReadTitleTlsContext`).
const TLS_THREAD_ID: usize = 0x1454;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static CONTEXT: AtomicUsize = AtomicUsize::new(0);
static LAST_FRAME: AtomicI64 = AtomicI64::new(i64::MIN);
static TICKS: AtomicUsize = AtomicUsize::new(0);
static WARNED_FAULT: AtomicBool = AtomicBool::new(false);

thread_local! {
    static IN_TICK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The script thread (`scrThread*`) whose interpreter run the tick is in.
    static THREAD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A tick callback: the seconds since its previous tick.
pub type Tick = Arc<dyn Fn(f64) + Send + Sync>;

struct Ticks {
    list: Vec<(u64, Tick)>,
    next: u64,
    last: Option<Instant>,
}

fn ticks() -> &'static Mutex<Ticks> {
    static T: OnceLock<Mutex<Ticks>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(Ticks { list: Vec::new(), next: 1, last: None }))
}

/// Calls `tick` once per game frame on the script thread from now on. Returns its handle.
pub fn on_tick(tick: Tick) -> u64 {
    let mut t = ticks().lock().unwrap_or_else(|e| e.into_inner());
    let id = t.next;
    t.next += 1;
    t.list.push((id, tick));
    id
}

/// Stops the tick `id`. `false` if there was none.
pub fn remove_tick(id: u64) -> bool {
    let mut t = ticks().lock().unwrap_or_else(|e| e.into_inner());
    let before = t.list.len();
    t.list.retain(|(i, _)| *i != id);
    t.list.len() != before
}

/// Whether the interpreter is hooked (natives can be called from ticks).
pub fn installed() -> bool {
    ORIGINAL.load(Ordering::Acquire) != 0
}

/// Whether this thread is inside a tick of ours (natives can be called now).
pub fn in_tick() -> bool {
    IN_TICK.with(|t| t.get())
}

/// The script thread (`scrThread*`) the current tick runs in; 0 outside a tick.
pub fn script_thread() -> usize {
    if in_tick() { THREAD.with(|t| t.get()) } else { 0 }
}

/// How many ticks have run.
pub fn tick_count() -> usize {
    TICKS.load(Ordering::Relaxed)
}

/// The title image's base, once installed.
pub fn image_base() -> usize {
    BASE.load(Ordering::Relaxed)
}

/// A native's hash by its name (`ENTITY::GET_ENTITY_COORDS`), case as in the table.
pub fn hash_of(name: &str) -> Option<u64> {
    static BY_NAME: std::sync::OnceLock<std::collections::HashMap<String, u64>> = std::sync::OnceLock::new();
    let names = BY_NAME.get_or_init(|| natives::NATIVES.iter().map(|n| (n.0.to_ascii_uppercase(), n.1)).collect());
    names.get(&name.to_ascii_uppercase()).copied()
}

/// The table's entry for `hash` (it is sorted by hash).
fn entry(hash: u64) -> Option<&'static (&'static str, u64, usize)> {
    natives::NATIVES.binary_search_by_key(&hash, |n| n.1).ok().map(|i| &natives::NATIVES[i])
}

/// The name of native `hash`, as VISE's map has it.
pub fn name_of(hash: u64) -> Option<&'static str> {
    entry(hash).map(|e| e.0)
}

/// Whether the title has native `hash` (the table knows its handler).
pub fn known(hash: u64) -> bool {
    entry(hash).is_some()
}

fn handler(hash: u64) -> Option<usize> {
    let base = BASE.load(Ordering::Relaxed);
    if base == 0 {
        return None;
    }
    entry(hash).map(|n| base + n.2)
}

#[repr(C)]
struct CallCtx {
    args: *mut u64,
    result: *mut u64,
    count: i32,
    reserved: i32,
}

#[repr(C, align(32))]
struct Words<const N: usize>([u64; N]);

/// Most argument words a call takes (VISE `VISE_NATIVE_MAX_ARGS`).
pub const MAX_ARGS: usize = 32;

/// Calls native `hash` with `args` (8-byte words; a vector or entity handle of 16 bytes takes
/// two). Its first four result words. `None` outside a tick of ours, for a native not in the
/// table, or with too many arguments.
pub fn call(hash: u64, args: &[u64]) -> Option<[u64; 4]> {
    if !in_tick() || args.len() > MAX_ARGS {
        return None;
    }
    let at = handler(hash)?;
    let mut words = Words::<MAX_ARGS>([0; MAX_ARGS]);
    words.0[..args.len()].copy_from_slice(args);
    let mut result = Words::<16>([0; 16]);
    let mut ctx = CallCtx { args: words.0.as_mut_ptr(), result: result.0.as_mut_ptr(), count: args.len() as i32, reserved: 0 };
    // SAFETY: a 1.0.2.1 native handler from VISE's checked map, called as the title's
    // interpreter calls it, on a title script thread inside its run (see the module's notes).
    unsafe {
        let f: extern "C" fn(*mut CallCtx) = std::mem::transmute(at);
        f(&mut ctx);
    }
    let r = result.0;
    Some([r[0], r[1], r[2], r[3]])
}

/// [`call`] by the native's name.
pub fn call_named(name: &str, args: &[u64]) -> Option<[u64; 4]> {
    call(hash_of(name)?, args)
}

/// A float argument word.
pub fn f(v: f32) -> u64 {
    v.to_bits() as u64
}

/// A result word as a float.
pub fn as_f32(w: u64) -> f32 {
    f32::from_bits(w as u32)
}

/// `T` at `at` through the kernel: `None` where it is not readable.
fn read<T: Copy + Default>(at: usize) -> Option<T> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if at == 0 {
        return None;
    }
    let mut v = T::default();
    let mut done = 0usize;
    // SAFETY: the kernel checks the source; the destination is ours.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, (&raw mut v).cast(), size_of::<T>(), &mut done) };
    (ok != 0 && done == size_of::<T>()).then_some(v)
}

/// Whether this thread is a title thread (its title TLS block names one).
fn title_thread() -> bool {
    thread_local! {
        static BLOCK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    let Some(index) = larp_loader::title_tls_index() else {
        return false;
    };
    let array: usize;
    // SAFETY: reads this thread's TEB field `ThreadLocalStoragePointer`.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags)) };
    if array == 0 {
        return false;
    }
    let Some(block) = read::<usize>(array + index as usize * 8) else {
        return false;
    };
    if block == 0 {
        return false;
    }
    let known = BLOCK.with(|b| b.get() == block);
    let id = if known {
        // SAFETY: this thread's own TLS block, read before and still this thread's.
        unsafe { ((block + TLS_THREAD_ID) as *const u32).read_unaligned() }
    } else {
        match read::<u32>(block + TLS_THREAD_ID) {
            Some(id) => {
                BLOCK.with(|b| b.set(block));
                id
            }
            None => return false,
        }
    };
    id != u32::MAX
}

fn context_ready() -> bool {
    let at = CONTEXT.load(Ordering::Relaxed);
    if at == 0 {
        return true;
    }
    // SAFETY: the title's own function (found by its bytes), no arguments, on its script thread.
    let f: extern "C" fn() -> usize = unsafe { std::mem::transmute(at) };
    f() != 0
}

extern "C" fn interp(thread: usize) {
    if !in_tick() && title_thread() && context_ready() {
        tick(thread);
    }
    // SAFETY: the interpreter as it was, with its own argument.
    let original: extern "C" fn(usize) = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    original(thread);
}

fn tick(thread: usize) {
    IN_TICK.with(|t| t.set(true));
    THREAD.with(|t| t.set(thread));
    struct Out;
    impl Drop for Out {
        fn drop(&mut self) {
            IN_TICK.with(|t| t.set(false));
            THREAD.with(|t| t.set(0));
        }
    }
    let _out = Out;
    let frame = call_named("MISC::GET_FRAME_COUNT", &[]).map(|r| r[0] as u32 as i32 as i64);
    // As VISE: the tick prefers the "rich" script thread, whose program has the ped, object and
    // vehicle task types (spawns need its tokens); others get it only while none was seen lately.
    let done = frame.is_some_and(|f| LAST_FRAME.load(Ordering::Relaxed) == f);
    if done && vise_own::rich_recent() {
        return;
    }
    if !vise_own::tick_here(thread) || done {
        return;
    }
    if let Some(frame) = frame
        && LAST_FRAME.swap(frame, Ordering::Relaxed) == frame
    {
        return;
    }
    let (list, dt) = {
        let mut t = ticks().lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let dt = t.last.map_or(0.0, |l| now.duration_since(l).as_secs_f64());
        t.last = Some(now);
        (t.list.iter().map(|(_, f)| f.clone()).collect::<Vec<_>>(), dt)
    };
    if TICKS.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!(callbacks = list.len(), "script: first tick on the title's script thread");
    }
    for f in list {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(dt))).is_err() && !WARNED_FAULT.swap(true, Ordering::Relaxed) {
            tracing::warn!("script: a tick callback panicked; the others go on");
        }
    }
}

/// Parses `"56 48 ?? .."` into bytes, `None` for a wildcard.
fn parse_pattern(p: &str) -> Vec<Option<u8>> {
    p.split_whitespace().map(|b| if b == "??" { None } else { u8::from_str_radix(b, 16).ok() }).collect()
}

/// The offset of the only place in `hay` that matches `pattern`, or `None` when there is none or more than one.
pub fn find_unique(hay: &[u8], pattern: &str) -> Option<usize> {
    let p = parse_pattern(pattern);
    let first = p.first().copied().flatten()?;
    let mut found = None;
    let mut i = 0;
    while i + p.len() <= hay.len() {
        if hay[i] == first && p.iter().enumerate().all(|(k, b)| b.is_none_or(|b| hay[i + k] == b)) {
            if found.is_some() {
                return None;
            }
            found = Some(i);
        }
        i += 1;
    }
    found
}

/// The executable sections of the mapped image at `base`: (offset, length).
///
/// # Safety
/// `base` is a mapped PE image with its headers.
unsafe fn code_sections(base: usize) -> Vec<(usize, usize)> {
    // SAFETY: the image's own headers, by the caller.
    unsafe {
        let nt = base + (((base + 0x3C) as *const u32).read_unaligned() as usize);
        if ((nt) as *const u32).read_unaligned() != 0x4550 {
            return Vec::new();
        }
        let count = ((nt + 6) as *const u16).read_unaligned() as usize;
        let optional = ((nt + 20) as *const u16).read_unaligned() as usize;
        let first = nt + 24 + optional;
        (0..count)
            .filter_map(|i| {
                let s = first + i * 40;
                let size = ((s + 8) as *const u32).read_unaligned() as usize;
                let rva = ((s + 12) as *const u32).read_unaligned() as usize;
                let flags = ((s + 36) as *const u32).read_unaligned();
                (flags & 0x2000_0000 != 0 && size > 0).then_some((rva, size))
            })
            .collect()
    }
}

/// The image's size and COFF time stamp, from its headers.
///
/// # Safety
/// `base` is a mapped PE image with its headers.
pub unsafe fn image_identity(base: usize) -> (usize, u32) {
    // SAFETY: the image's own headers, by the caller.
    unsafe {
        let nt = base + (((base + 0x3C) as *const u32).read_unaligned() as usize);
        let stamp = ((nt + 8) as *const u32).read_unaligned();
        let size = ((nt + 24 + 56) as *const u32).read_unaligned() as usize;
        (size, stamp)
    }
}

/// Hooks the script interpreter of the 1.0.2.1 image at `base`. Call before the title runs.
///
/// # Safety
/// `base` is the mapped title image of 1.0.2.1 and no title thread runs yet.
pub unsafe fn install(base: usize) -> bool {
    if installed() {
        return true;
    }
    let at = base + INTERP_RVA;
    // SAFETY: inside the image, by the caller.
    let rest = unsafe { std::slice::from_raw_parts((at + INTERP_ENTRY.len()) as *const u8, INTERP_REST.len()) };
    if rest != INTERP_REST {
        tracing::warn!("script: the interpreter is not as expected at title+{INTERP_RVA:#x}; no natives for mod ports");
        return false;
    }
    // SAFETY: the image's headers and its executable sections, mapped and readable.
    let found = unsafe { code_sections(base) }.into_iter().find_map(|(rva, len)| {
        let bytes = unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) };
        find_unique(bytes, CONTEXT_PATTERN).map(|i| rva + i)
    });
    match found {
        Some(rva) => CONTEXT.store(base + rva, Ordering::Relaxed),
        None => tracing::warn!("script: the script-context check was not found; ticks run on any title script"),
    }
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: the interpreter's entry, its bytes checked by the detour; no title thread yet.
    match unsafe { larp_loader::detour(at, &INTERP_ENTRY, &[], interp as *const () as usize, &ORIGINAL) } {
        Ok(()) => {
            tracing::info!(natives = natives::NATIVES.len(), "script: the title's script interpreter is hooked for mod ports");
            // SAFETY: the mapped title image, by the caller.
            unsafe { vise_own::locate(base) };
            true
        }
        Err(e) => {
            BASE.store(0, Ordering::Relaxed);
            tracing::warn!("script: the interpreter at title+{INTERP_RVA:#x} not hooked: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natives_table_is_sorted_unique_and_has_what_ports_need() {
        let mut seen = std::collections::HashSet::new();
        assert!(natives::NATIVES.windows(2).all(|w| w[0].1 < w[1].1), "sorted by hash");
        for (name, hash, rva) in natives::NATIVES {
            assert!(seen.insert(*hash), "{name}");
            assert!(*rva > 0x1000 && *rva < 0x0B00_0000, "{name}");
        }
        for name in ["MISC::GET_FRAME_COUNT", "LOCALIZATION::GET_CURRENT_LANGUAGE", "ENTITY::GET_ENTITY_COORDS", "VEHICLE::IS_VEHICLE_IN_BURNOUT"] {
            assert!(hash_of(name).is_some_and(known), "{name}");
        }
    }

    #[test]
    fn calls_outside_a_tick_are_refused() {
        assert!(call_named("MISC::GET_FRAME_COUNT", &[]).is_none());
    }

    #[test]
    fn pattern_finds_only_unique_matches() {
        let hay = [0x56, 0x48, 0x83, 0x00, 0x56, 0x48, 0x84];
        assert_eq!(find_unique(&hay, "56 48 83"), Some(0));
        assert_eq!(find_unique(&hay, "56 48 ??"), None);
        assert_eq!(find_unique(&hay, "48 84"), Some(5));
        assert_eq!(find_unique(&hay, "99"), None);
    }
}
