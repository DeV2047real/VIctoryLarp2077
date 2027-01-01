//! [nvfix] A logging probe on a few of the title's natives, as the title's own scripts call them:
//! it changes nothing, it writes down what they are given (the play log, lines `probe:`).
//!
//! * The phone's home grid: the title's script rebuilds the list of apps each time the phone opens,
//!   between a clear of the list and the notification-count text (VISE 1.2.1's notes,
//!   `docs/re-deep/phone-3d-apps-1.0.2.1.md`). The UI list natives' calls go into a ring; when
//!   that text comes, the ring and the list objects it names are written out. To learn where the
//!   list and its tiles are, for putting the apps in another order.
//! * Interaction prompts (`PLAYER::_REGISTER_STANDALONE_INTERACTION`, `_FROM_STRUCT`): each
//!   definition the title's scripts register, with its arguments. To find a definition whose
//!   button is square, for Refuel's pump.
//!
//! Bounded: four phone openings and 400 interaction lines, then the hooks only pass calls on.
//! `LARP_PROBE=0` leaves the natives alone.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn ReadProcessMemory(process: isize, at: *const c_void, out: *mut c_void, size: usize, read: *mut usize) -> i32;
    fn GetCurrentThreadId() -> u32;
}

/// The title's native call context (as `larp_hle::script` calls natives).
#[repr(C)]
struct Ctx {
    args: *mut u64,
    result: *mut u64,
    count: i32,
    reserved: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A UI list native: into the ring.
    List,
    /// `HUD::_CREATE_LOCALIZED_TEXT`: the grid's end when it is the notification count.
    Text,
    Register,
    RegisterStruct,
}

struct Site {
    name: &'static str,
    rva: usize,
    entry: &'static [u8],
    kind: Kind,
}

/// `push rsi; push rdi; sub rsp, 28h`: the UI list natives' first instructions in 1.0.2.1.
const UI: &[u8] = &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28];

const SITES: [Site; 10] = [
    Site { name: "ARRAY_CLEARED", rva: 0x044C_C860, entry: UI, kind: Kind::List },
    Site { name: "ARRAY_CLEARED_BY_HASH", rva: 0x044C_C810, entry: UI, kind: Kind::List },
    Site { name: "ARRAY_APPENDED", rva: 0x044C_C7C0, entry: UI, kind: Kind::List },
    Site { name: "ARRAY_APPENDED_BY_HASH", rva: 0x044C_C770, entry: UI, kind: Kind::List },
    Site { name: "ARRAY_ADDED_AT", rva: 0x044C_C680, entry: UI, kind: Kind::List },
    Site { name: "ARRAY_ADDED_BY_HASH", rva: 0x044C_C6D0, entry: UI, kind: Kind::List },
    Site { name: "ARRAY_ALL_CHANGED", rva: 0x044C_C720, entry: UI, kind: Kind::List },
    Site { name: "CREATE_LOCALIZED_TEXT", rva: 0x0375_89B0, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30], kind: Kind::Text },
    Site { name: "REGISTER_STANDALONE_INTERACTION", rva: 0x0450_50E0, entry: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x78], kind: Kind::Register },
    Site {
        name: "REGISTER_STANDALONE_INTERACTION_FROM_STRUCT",
        rva: 0x0450_5020,
        entry: &[0x56, 0x57, 0x48, 0x81, 0xEC, 0xD8, 0x00, 0x00, 0x00],
        kind: Kind::RegisterStruct,
    },
];

static ORIGINALS: [AtomicUsize; 10] = [const { AtomicUsize::new(0) }; 10];

/// The notification-count texts that end the grid's rebuild (2+, 1, none).
const GRID_END: [u32; 3] = [0xA785_3678, 0xB779_D600, 0xCC80_8DDD];
const GRIDS: u32 = 4;
const INTERACTION_LINES: u32 = 400;

static GRIDS_LOGGED: AtomicU32 = AtomicU32::new(0);
static INTERACTIONS_LOGGED: AtomicU32 = AtomicU32::new(0);
static DONE_GRIDS: AtomicBool = AtomicBool::new(false);
static DONE_INTERACTIONS: AtomicBool = AtomicBool::new(false);

struct Entry {
    at: f64,
    thread: u32,
    site: usize,
    args: Vec<u64>,
    dumps: Vec<(u64, Vec<u8>)>,
}

static RING: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
const RING_SIZE: usize = 160;
static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn now() -> f64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// `n` bytes at `at`, when all are readable (never faults).
fn read(at: u64, n: usize) -> Option<Vec<u8>> {
    if !(0x10000..0x7FFF_FFFF_0000).contains(&at) {
        return None;
    }
    let mut buf = vec![0u8; n];
    let mut got = 0;
    // SAFETY: reads of our own process into our buffer; a page that is not there fails the call.
    let ok = unsafe { ReadProcessMemory(-1, at as *const c_void, buf.as_mut_ptr().cast(), n, &mut got) };
    (ok != 0 && got == n).then_some(buf)
}

fn plausible(w: u64) -> bool {
    (0x10000..0x7FFF_FFFF_0000).contains(&w) && w % 8 == 0
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 3);
    for (i, x) in b.iter().enumerate() {
        if i > 0 && i % 8 == 0 {
            s.push('|');
        }
        let _ = write!(s, "{x:02x}");
    }
    s
}

fn words(w: &[u64]) -> String {
    w.iter().map(|w| format!("{w:#x}")).collect::<Vec<_>>().join(" ")
}

/// The call's argument words (at most 16).
///
/// # Safety
/// `ctx` is the title's call context.
unsafe fn args(ctx: *mut Ctx) -> Vec<u64> {
    // SAFETY: by contract.
    unsafe {
        let c = &*ctx;
        if c.args.is_null() || !(0..=32).contains(&c.count) {
            return Vec::new();
        }
        std::slice::from_raw_parts(c.args, (c.count as usize).min(16)).to_vec()
    }
}

fn hooked(site: usize, ctx: *mut Ctx) {
    let kind = SITES[site].kind;
    match kind {
        Kind::List if !DONE_GRIDS.load(Ordering::Relaxed) => {
            // SAFETY: the title's context for this call.
            let args = unsafe { args(ctx) };
            let dumps = args.iter().take(4).filter(|&&w| plausible(w)).filter_map(|&w| read(w, 0x40).map(|b| (w, b))).collect();
            // SAFETY: a plain query.
            let thread = unsafe { GetCurrentThreadId() };
            let mut ring = RING.lock().unwrap_or_else(PoisonError::into_inner);
            if ring.len() == RING_SIZE {
                ring.pop_front();
            }
            ring.push_back(Entry { at: now(), thread, site, args, dumps });
        }
        Kind::Text if !DONE_GRIDS.load(Ordering::Relaxed) => {
            // SAFETY: as above.
            let args = unsafe { args(ctx) };
            if args.iter().any(|&w| GRID_END.contains(&(w as u32))) {
                grid(&args);
            }
        }
        _ => {}
    }
    let original = ORIGINALS[site].load(Ordering::Acquire);
    // SAFETY: the function as it was, with its own signature, on the same context.
    unsafe {
        let f: extern "C" fn(*mut Ctx) = std::mem::transmute(original);
        f(ctx);
    }
    if matches!(kind, Kind::Register | Kind::RegisterStruct) && !DONE_INTERACTIONS.load(Ordering::Relaxed) {
        interaction(site, ctx);
    }
}

/// The grid's rebuild ended: the ring since the last clear, and the list objects it names.
fn grid(end_args: &[u64]) {
    let n = GRIDS_LOGGED.fetch_add(1, Ordering::Relaxed) + 1;
    if n > GRIDS {
        DONE_GRIDS.store(true, Ordering::Relaxed);
        return;
    }
    let entries: Vec<Entry> = RING.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect();
    // SAFETY: a plain query.
    let thread = unsafe { GetCurrentThreadId() };
    tracing::info!("probe: phone grid {n}: end text at {:.3}s on thread {thread}, args {}, {} list calls before", now(), words(end_args), entries.len());
    // From the last clear on this thread (the grid's), or all.
    let from = entries
        .iter()
        .rposition(|e| e.thread == thread && SITES[e.site].name.starts_with("ARRAY_CLEARED"))
        .map_or(0, |i| i.saturating_sub(4));
    let mut objects: Vec<u64> = Vec::new();
    for e in &entries[from..] {
        tracing::info!("probe: grid {n} {:.3}s t{} {} args [{}]", e.at, e.thread, SITES[e.site].name, words(&e.args));
        for (at, bytes) in &e.dumps {
            tracing::info!("probe: grid {n}   {at:#x}: {}", hex(bytes));
        }
        if e.thread == thread
            && let Some(&w) = e.args.iter().find(|&&w| plausible(w))
            && !objects.contains(&w)
            && objects.len() < 4
        {
            objects.push(w);
        }
    }
    // The objects now, filled, and one level of what they point at.
    for obj in objects {
        let Some(b) = read(obj, 0x100) else { continue };
        tracing::info!("probe: grid {n} object {obj:#x} now: {}", hex(&b));
        let mut followed = 0;
        for w in b.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())) {
            if followed == 16 {
                break;
            }
            if plausible(w) && w != obj
                && let Some(inner) = read(w, 0x80)
            {
                followed += 1;
                tracing::info!("probe: grid {n}   -> {w:#x}: {}", hex(&inner));
            }
        }
    }
    if n == GRIDS {
        DONE_GRIDS.store(true, Ordering::Relaxed);
        tracing::info!("probe: phone grid: {GRIDS} openings logged, no more");
    }
}

/// A registered interaction: its definition, arguments and the id the title gave.
fn interaction(site: usize, ctx: *mut Ctx) {
    static SEEN: Mutex<Option<HashMap<u64, u32>>> = Mutex::new(None);
    // SAFETY: the title's context, after the call.
    let (args, result) = unsafe {
        let r = (*ctx).result;
        (args(ctx), if r.is_null() { [0; 2] } else { [*r, *r.add(1)] })
    };
    let key = if SITES[site].kind == Kind::RegisterStruct {
        args.first().and_then(|&p| read(p, 8)).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()))
    } else {
        args.first().map_or(0, |&w| w & 0xFFFF_FFFF)
    };
    let times = {
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        let t = seen.get_or_insert_with(HashMap::new).entry(key ^ ((site as u64) << 60)).or_insert(0);
        *t += 1;
        *t
    };
    if times > 3 {
        return;
    }
    if INTERACTION_LINES <= INTERACTIONS_LOGGED.fetch_add(1, Ordering::Relaxed) {
        DONE_INTERACTIONS.store(true, Ordering::Relaxed);
        return;
    }
    let from_plugin = larp_hle::script::in_tick();
    tracing::info!(
        "probe: interaction {} def {key:#x} (#{times}{}) args [{}] -> [{}]",
        SITES[site].name,
        if from_plugin { ", from a mod" } else { "" },
        words(&args),
        words(&result)
    );
    if SITES[site].kind == Kind::RegisterStruct
        && let Some(b) = args.first().and_then(|&p| read(p, 0xC0))
    {
        tracing::info!("probe: interaction struct {:#x}: {}", args[0], hex(&b));
    }
}

macro_rules! hooks {
    ($($i:literal),*) => {
        [$({
            extern "C" fn h(ctx: *mut Ctx) {
                hooked($i, ctx)
            }
            h as *const () as usize
        }),*]
    };
}

/// Puts the probe on the natives, in the 1.0.2.1 image at `base`, before the title runs.
pub fn install(base: usize) {
    if std::env::var("LARP_PROBE").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let hooks: [usize; 10] = hooks!(0, 1, 2, 3, 4, 5, 6, 7, 8, 9);
    let mut placed = 0;
    for (i, site) in SITES.iter().enumerate() {
        // SAFETY: the mapped 1.0.2.1 image; `detour` compares the entry's bytes first (or goes in
        // front of another mod's jump), and no title code runs yet. The hooks pass every call on.
        match unsafe { larp_loader::detour(base + site.rva, site.entry, &[], hooks[i], &ORIGINALS[i]) } {
            Ok(()) => placed += 1,
            Err(e) => tracing::warn!("probe: {} at title+{:#x} not hooked: {e}", site.name, site.rva),
        }
    }
    tracing::info!("probe: {placed} of {} natives logged (phone grid, interactions); LARP_PROBE=0 turns it off", SITES.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_never_fault() {
        assert!(read(0, 8).is_none());
        assert!(read(0x10, 8).is_none());
        let v = [1u8, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(read(v.as_ptr() as u64, 8).as_deref(), Some(&v[..]));
    }

    #[test]
    fn entries_fit_a_detour() {
        for s in &SITES {
            assert!((5..=16).contains(&s.entry.len()), "{}", s.name);
        }
    }
}
