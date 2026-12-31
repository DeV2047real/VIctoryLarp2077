//! [nvfix] VISE's tracked spawns and entity pool snapshots, which RealDeath calls by hash for its
//! ambulance, crew and helicopter: `VISE::_CREATE_PED_TRACKED`, `_CREATE_VEHICLE_TRACKED`,
//! `_CREATE_OBJECT_TRACKED`, `_CREATE_RESULT`, `_CREATE_RELEASE`, `_POOL_SNAPSHOT` and
//! `_POOL_SNAPSHOT_AT`. After VISE 1.2.1 (MIT, letilav0): `core/src/tracked_spawn.cpp`,
//! `core/src/entity_pools.cpp`, `core/include/vise/script_task_tokens.hpp` and their wiring in
//! `core/src/core_dll.cpp` (`offer_tracked_spawn`, `ped_collector`, `probe_async_entity_task`,
//! `scan_script_task_token`, `offer_entity_pools`).
//!
//! A spawn is the title's own async create native (`PED::_CREATE_PED_OUTFIT_VARIANT`,
//! `VEHICLE::_CREATE_VEHICLE_FROM_SETUP_ASYNC`, `OBJECT::CREATE_OBJECT_NO_OFFSET`) called with
//! the running script program's task token for that kind; the task it returns is pinned in the
//! script's collector (the title's pin function) until it finishes, then unpinned and its entity
//! handed out. The wrong token corrupts the script heap, so a token is only taken from the
//! running program's own task table, checked against its type record right before the call, and
//! every title address used here is checked by its bytes (VISE's verified 1.0.2.1 profile) before
//! any is called: if one does not match, all of these are refused (UNAVAILABLE).
//!
//! Not ported: VISE's spawn interceptor, and its cancel/timeout recovery log (no native of it is
//! registered in VISE either).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::{Code, Refused};

/// `VISE::_CREATE_PED_TRACKED` (model, v3, heading -> request id).
pub const CREATE_PED: u64 = 0x5649_5345_5452_5031;
/// `VISE::_CREATE_VEHICLE_TRACKED` (model, v3, heading -> request id).
pub const CREATE_VEHICLE: u64 = 0x5649_5345_5452_5631;
/// `VISE::_CREATE_OBJECT_TRACKED` (model, v3 [, dynamic] -> request id).
pub const CREATE_OBJECT: u64 = 0x5649_5345_5452_4F31;
/// `VISE::_CREATE_RESULT` (request id -> state, entity handle).
pub const CREATE_RESULT: u64 = 0x5649_5345_5452_5231;
/// `VISE::_CREATE_RELEASE` (request id -> dropped).
pub const CREATE_RELEASE: u64 = 0x5649_5345_5452_5831;
/// `VISE::_CREATE_OBJECT` (model, v3 [, dynamic] -> queued, request id): the untracked spawn
/// (VISE `object_spawn.hpp`, "VISECRO1"), which Refuel's nozzle uses. Here the tracked spawn,
/// let go at once: the task stays pinned until the object is made, and nothing is kept after.
pub const CREATE_OBJECT_UNTRACKED: u64 = 0x5649_5345_4352_4F31;
/// `VISE::_GIVE_ITEM_TO_PED` (ped, item, count [, fit] -> taken): one inventory item for a ped
/// (VISE `item_give.cpp`, "VISEGIV1"), which Glock 17 hands its gun over with. The title's give
/// task with the running program's vehicle task token, pinned until it ends, as the spawns are.
pub const GIVE_ITEM: u64 = 0x5649_5345_4749_5631;
/// `VISE::_POOL_SNAPSHOT` (kind -> count).
pub const POOL_SNAPSHOT: u64 = 0x5649_5345_504C_534E;
/// `VISE::_POOL_SNAPSHOT_AT` (kind, index -> entity handle).
pub const POOL_SNAPSHOT_AT: u64 = 0x5649_5345_504C_5341;

/// The names plugins resolve, and their hashes (VISE's).
pub const NATIVES: [(&str, u64); 9] = [
    ("VISE::_CREATE_OBJECT", CREATE_OBJECT_UNTRACKED),
    ("VISE::_GIVE_ITEM_TO_PED", GIVE_ITEM),
    ("VISE::_CREATE_PED_TRACKED", CREATE_PED),
    ("VISE::_CREATE_VEHICLE_TRACKED", CREATE_VEHICLE),
    ("VISE::_CREATE_OBJECT_TRACKED", CREATE_OBJECT),
    ("VISE::_CREATE_RESULT", CREATE_RESULT),
    ("VISE::_CREATE_RELEASE", CREATE_RELEASE),
    ("VISE::_POOL_SNAPSHOT", POOL_SNAPSHOT),
    ("VISE::_POOL_SNAPSHOT_AT", POOL_SNAPSHOT_AT),
];

// --- The title's side (1.0.2.1) ------------------------------------------------------------------

const CREATE_PED_OUTFIT_VARIANT: u64 = 0x84FA_C91E_D5FE_7B56;
const CREATE_VEHICLE_FROM_SETUP_ASYNC: u64 = 0xE964_9529_58DE_F7B3;
const CREATE_OBJECT_NO_OFFSET: u64 = 0xB5D9_3148_0F97_5EE7;
const REQUEST_MODEL: u64 = 0x9DB9_03CF_05D7_01C5;
/// `WEAPON::_GIVE_WEAPON_TO_PED_WITH_OPTIONS`, the title's own give-item task, and its handler.
const GIVE_WEAPON_WITH_OPTIONS: (u64, usize) = (0xF6B9_0B9A_3B4F_8493, 0x04A8_7F20);
const HAS_MODEL_LOADED: u64 = 0x622A_2E49_ED7C_4747;

/// The create natives' handlers: hash, the offset VISE verified, their first bytes.
const CREATE_HANDLERS: [(u64, usize, &str); 3] = [
    (CREATE_PED_OUTFIT_VARIANT, 0x04BC_8CF0, "56 57 55 53 48 81 EC 88 00 00 00 83 79 10 00 48"),
    (CREATE_VEHICLE_FROM_SETUP_ASYNC, 0x04A8_0260, "56 57 48 81 EC 88 00 00 00 83 79 10 00 48 89 CE"),
    (CREATE_OBJECT_NO_OFFSET, 0x04C1_29C0, "41 56 56 57 55 53 48 83 EC 60 83 79 10 00 48 89"),
];

/// VISE `hooks.ped_spawn` `pin_task` (its TLS loads wildcarded: the loader rewrites them).
const PIN_TASK: (usize, &str) = (
    0x0381_A110,
    "41 57 41 56 41 54 56 57 53 48 83 EC 38 48 89 D7 ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? 48 8B 98 78 14 00 00 48 85 DB 0F 94 C0 48 85 FF 0F 94 C1 08 C1 0F 85 4A 01 00 00 48 8D 4C 24 30 BA 02 00 00 00",
);
/// `unpin_task`.
const UNPIN_TASK: (usize, &str) =
    (0x0205_D410, "41 57 41 56 41 54 56 57 53 48 83 EC 28 83 39 00 48 89 CE 0F 84 C4 00 00 00 48 8D 4C 24 20 BA 02 00 00 00");
/// `release_site` (unpin_task + 0xA0) and the `release_handle` its call at +0x26 reaches.
const RELEASE_SITE: &str = "48 8B 88 70 14 00 00 49 63 06 48 81 C1 88 15 00 00 89 FA 49 8B 84 C7 B8 00 00 00 44 8A 80 81 00 00 00 41 80 E0 01 E8";
const RELEASE_HANDLE: (usize, &str) = (0x00C1_8C80, "41 56 56 57 55 53 48 83 EC 30 85 D2 0F 89 F0 01 00 00 48 89 CE");

/// `ped_collector`'s table of per-thread states (title + 0x0ABC3B80 + 0xB8), indexed by TLS +0x1458.
const THREAD_STATES: usize = 0x0ABC_3B80 + 0xB8;
/// Where the title's TLS block holds the running script's collector and thread, and that index.
const TLS_COLLECTOR: usize = 0x1470;
const TLS_SCRIPT_THREAD: usize = 0x1478;
const TLS_STATE_INDEX: usize = 0x1458;

/// Entity pools: ped, vehicle, object pointer globals (VISE `entity_pools.hpp`).
const POOL_GLOBALS: [usize; 3] = [0x0ABB_6918, 0x0ABB_E8C8, 0x0ABB_E2E8];
const POOL_MAX_CAPACITY: [u32; 3] = [16384, 16384, 65536];
const ENTITY_TYPE: [u8; 3] = [3, 2, 4];
/// Entity -> 16-byte script handle (`void(entity, out, mode 2)`), and back.
const ENTITY_TO_GUID: (usize, &str) =
    (0x002A_6520, "41 56 56 57 53 48 83 EC 38 C5 F8 57 C0 48 89 D6 48 89 CF C5 F8 29 44 24 20 41 83 F8 02 74 20");
const GUID_TO_ENTITY: (usize, &str) =
    (0x0043_72D0, "41 57 41 56 41 54 56 57 53 48 83 EC 38 48 83 39 00 0F 84 3F 01 00 00 8B 05 ?? ?? ?? ?? 48 89 CE");

#[derive(Debug)]
struct Title {
    base: usize,
    size: usize,
    /// Executable sections, absolute (start, end).
    exec: Vec<(usize, usize)>,
    pin: usize,
    unpin: usize,
    to_guid: usize,
    resolve_guid: usize,
}

static TITLE: OnceLock<Title> = OnceLock::new();

/// Checks every address these natives use; `None` (all refused) if one does not match.
pub(super) fn locate(c: &Code, size: usize) {
    let at = |(rva, bytes): (usize, &str)| c.matches(rva, &super::super::parse_pattern(bytes)).then_some(c.base + rva);
    let handlers_ok = CREATE_HANDLERS.iter().all(|&(hash, rva, bytes)| {
        super::super::natives::NATIVES.iter().any(|n| n.1 == hash && n.2 == rva) && at((rva, bytes)).is_some()
    });
    let release_ok = c.matches(UNPIN_TASK.0 + 0xA0, &super::super::parse_pattern(RELEASE_SITE))
        && c.rel(UNPIN_TASK.0 + 0xA0, 0x27) == Some(RELEASE_HANDLE.0)
        && at(RELEASE_HANDLE).is_some();
    let data_ok = POOL_GLOBALS.iter().all(|&rva| rva + 8 <= size) && THREAD_STATES + 1024 * 8 <= size;
    let title = (|| {
        if !(handlers_ok && release_ok && data_ok) {
            return None;
        }
        Some(Title {
            base: c.base,
            size,
            exec: c.sections.iter().map(|&(rva, len)| (c.base + rva, c.base + rva + len)).collect(),
            pin: at(PIN_TASK)?,
            unpin: at(UNPIN_TASK)?,
            to_guid: at(ENTITY_TO_GUID)?,
            resolve_guid: at(GUID_TO_ENTITY)?,
        })
    })();
    tracing::info!(found = title.is_some(), "script: VISE's tracked spawns and entity pools (false: refused, the title's bytes differ)");
    if let Some(t) = title {
        let _ = TITLE.set(t);
        super::super::on_tick(std::sync::Arc::new(|_| collect_on_tick()));
    }
}

impl Title {
    fn in_image(&self, at: usize, len: usize) -> bool {
        at >= self.base && at.checked_add(len).is_some_and(|e| e <= self.base + self.size)
    }

    fn is_code(&self, at: usize) -> bool {
        self.exec.iter().any(|&(s, e)| at >= s && at < e)
    }
}

// --- Reading the title's memory ------------------------------------------------------------------

/// Readable regions seen this frame (VISE's `ScriptMemoryCache`): `VirtualQuery` once per region,
/// then plain reads. Cleared on every tick so a region the title frees is asked about again.
struct Regions {
    list: [(usize, usize); 16],
    next: usize,
}

thread_local! {
    static REGIONS: RefCell<Regions> = const { RefCell::new(Regions { list: [(0, 0); 16], next: 0 }) };
    /// When this thread's regions were last forgotten (ms, [`now_ms`]).
    static REGIONS_AT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn clear_regions() {
    REGIONS.with(|r| *r.borrow_mut() = Regions { list: [(0, 0); 16], next: 0 });
    REGIONS_AT.with(|a| a.set(now_ms()));
}

/// Forgets this thread's regions if they are older than a frame or two (threads that only probe
/// for the rich program, not the tick's, which forgets them every tick).
fn fresh_regions() {
    if now_ms().saturating_sub(REGIONS_AT.with(|a| a.get())) > 30 {
        clear_regions();
    }
}

/// Whether `len` bytes at `at` are committed, readable memory.
fn readable(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS,
        PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery,
    };
    const MAX_USER: usize = 0x0000_7FFF_FFFE_FFFF;
    let Some(end) = at.checked_add(len) else { return false };
    if at < 0x10000 || end > MAX_USER || len == 0 {
        return false;
    }
    REGIONS.with(|r| {
        let mut r = r.borrow_mut();
        if r.list.iter().any(|&(b, e)| at >= b && end <= e) {
            return true;
        }
        let mut cursor = at;
        while cursor < end {
            let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: a query about an address; the out struct is ours.
            if unsafe { VirtualQuery(cursor as *const _, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
                return false;
            }
            let read = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
            if mbi.State != MEM_COMMIT || mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS) != 0 || mbi.Protect & read == 0 {
                return false;
            }
            let (b, e) = (mbi.BaseAddress as usize, mbi.BaseAddress as usize + mbi.RegionSize);
            if e <= cursor {
                return false;
            }
            let i = r.next;
            r.list[i] = (b, e);
            r.next = (i + 1) % r.list.len();
            cursor = e;
        }
        true
    })
}

fn read<T: Copy>(at: usize) -> Option<T> {
    // SAFETY: checked readable just now (and the title frees nothing of these mid-call).
    readable(at, size_of::<T>()).then(|| unsafe { (at as *const T).read_unaligned() })
}

/// The title's TLS block of this thread.
fn tls_block() -> Option<usize> {
    let index = larp_loader::title_tls_index()?;
    let array: usize;
    // SAFETY: reads this thread's TEB field `ThreadLocalStoragePointer`.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags)) };
    if array < 0x10000 {
        return None;
    }
    read::<usize>(array + index as usize * 8).filter(|&b| b >= 0x10000)
}

/// The running script's program (VISE `program_via_tls_slot`): the thread's `GetProgram`
/// (vtable +0x20), called only when the thread is the one TLS names and its frame stack is sane.
fn program(t: &Title, thread: usize) -> Option<usize> {
    let block = tls_block()?;
    if read::<usize>(block + TLS_SCRIPT_THREAD)? != thread || thread == 0 || !readable(thread, 0x50) {
        return None;
    }
    let vtbl = read::<usize>(thread)?;
    if !t.in_image(vtbl, 0x28) {
        return None;
    }
    let get = read::<usize>(vtbl + 0x20)?;
    if !t.is_code(get) {
        return None;
    }
    // GetProgram walks back from the current frame (+0x48) to the frame stack base (+0x40),
    // in frames of 0x38 bytes (VISE `has_readable_script_frame_stack`).
    let (base, cur) = (read::<usize>(thread + 0x40)?, read::<usize>(thread + 0x48)?);
    let span = cur.checked_sub(base)?;
    if base % 8 != 0 || span > 64 * 0x1000 || span % 0x38 != 0 || !readable(base, span + 0x38) {
        return None;
    }
    // SAFETY: the script thread's own GetProgram (code of the title, read from its vtable), on
    // its own thread with its frame stack checked, as VISE calls it.
    let program = unsafe { std::mem::transmute::<usize, extern "C" fn(usize) -> usize>(get)(thread) };
    (program >= 0x10000).then_some(program)
}

/// The program's task type table: (ranges, count) (VISE `read_program_task_table`).
fn task_table(program: usize) -> Option<(usize, u32)> {
    let count = read::<u32>(program + 0x144)?;
    let table = read::<usize>(program + 0x148)?;
    ((1..=64).contains(&count) && readable(table, count as usize * 24)).then_some((table, count))
}

/// The collector of the running script (VISE `ped_collector_via_tls_slot`), checked as VISE does.
fn collector(t: &Title, thread: usize) -> Option<usize> {
    let block = tls_block()?;
    let (owner, th) = (read::<usize>(block + TLS_COLLECTOR)?, read::<usize>(block + TLS_SCRIPT_THREAD)?);
    if th != thread || !readable(th, 16) || owner < 0x10000 {
        return None;
    }
    let index = read::<u32>(block + TLS_STATE_INDEX)? as usize;
    if index >= 1024 {
        return None;
    }
    let state = read::<usize>(t.base + THREAD_STATES + index * 8)?;
    (state >= 0x10000 && readable(state, 0xA0) && readable(owner, 0x17D4)).then_some(owner)
}

/// The task a pinned holder's strong handle names, in the collector's strong reference table.
fn strong_target(owner: usize, handle: u32) -> Option<usize> {
    if handle & 0x8000_000F != 0x8000_0002 {
        return None;
    }
    let index = ((handle >> 4) & 0xFF_FFFF) as usize;
    let records = read::<usize>(owner + 0x1610)?;
    let count = read::<u32>(owner + 0x1618)? as usize;
    let stride = read::<u32>(owner + 0x161C)? as usize;
    if index >= count || count > 65536 || !(8..=4096).contains(&stride) {
        return None;
    }
    let tagged = read::<u64>(records.checked_add(index * stride)?)?;
    (tagged >> 56 != 0).then_some((tagged & 0x00FF_FFFF_FFFF_FFFF) as usize).filter(|&p| p >= 0x10000)
}

/// A pinned task's end: `None` while it runs (or unreadable), else its entity handle if it made one.
fn probe(owner: usize, handle: u32) -> Option<Option<(u64, u64)>> {
    let task = strong_target(owner, handle)?;
    let q = read::<[u64; 8]>(task)?;
    let status = (q[2] >> 16) & 0xFF;
    if status < 5 {
        return None;
    }
    Some((status == 5 && q[4] == 0 && (q[5] != 0 || q[6] != 0)).then_some((q[5], q[6])))
}

// --- Script task tokens (VISE `script_task_tokens.hpp`) ------------------------------------------

/// The task type records of ped, object and vehicle creation tasks.
const TASK_TYPES: [u64; 3] = [0x50C4_00F3_3D4A_0D55, 0x5A67_CA80_1EB4_3EC7, 0xB160_382E_3F59_FF92];
const TYPE_PED: usize = 0;
const TYPE_OBJECT: usize = 1;
const TYPE_VEHICLE: usize = 2;
const ALL_TYPES: u8 = 0b111;

#[derive(Debug, Clone, Copy, Default)]
struct Range {
    records: usize,
    base: u32,
    end: u32,
}

#[derive(Debug, Clone)]
struct Scan {
    program: usize,
    table: usize,
    count: u32,
    range: u32,
    record: u32,
    /// (token, range index) per type; token 0: not found.
    found: [(u32, u32); 3],
    flags: u8,
    retry_at: Option<Instant>,
}

impl Scan {
    fn new(program: usize, table: usize, count: u32) -> Self {
        Self { program, table, count, range: 0, record: 0, found: [(0, 0); 3], flags: 0, retry_at: None }
    }

    fn complete(&self) -> bool {
        self.range >= self.count || self.flags == ALL_TYPES
    }

    fn restart(&mut self) {
        *self = Self::new(self.program, self.table, self.count);
    }

    fn read_range(&self, index: u32) -> Option<Range> {
        if index >= self.count {
            return None;
        }
        let at = self.table + index as usize * 24;
        let (module, base, end) = (read::<usize>(at)?, read::<u32>(at + 16)?, read::<u32>(at + 20)?);
        if module < 0x10000 || end <= base || end - base > 200_000 {
            return None;
        }
        Some(Range { records: read::<usize>(module + 0x30)?, base, end })
    }

    fn read_hash(range: &Range, record: u32) -> Option<u64> {
        if range.records < 0x10000 {
            return None;
        }
        read::<u64>(range.records.checked_add(record as usize * 136 + 0x10)?)
    }

    /// Looks at up to `budget` more records (VISE `advance`, four ranges a visit at most).
    fn advance(&mut self, mut budget: u32) {
        let mut ranges = 4;
        while !self.complete() && budget != 0 && ranges != 0 {
            ranges -= 1;
            if let Some(range) = self.read_range(self.range) {
                let total = range.end - range.base;
                while self.record < total && budget != 0 && !self.complete() {
                    let Some(hash) = Self::read_hash(&range, self.record) else { break };
                    let token = range.base + self.record;
                    for (ty, &want) in TASK_TYPES.iter().enumerate() {
                        if token != 0 && self.found[ty].0 == 0 && hash == want {
                            self.found[ty] = (token, self.range);
                            self.flags |= 1 << ty;
                        }
                    }
                    self.record += 1;
                    budget -= 1;
                }
                if budget == 0 && self.record < total {
                    return;
                }
            }
            self.range += 1;
            self.record = 0;
        }
        if self.complete() {
            self.retry_at = Some(Instant::now() + Duration::from_secs(1));
        }
    }

    /// The token found for `ty`, checked again against its live range and type record.
    fn validate(&mut self, ty: usize) -> Option<u32> {
        let (token, range) = self.found[ty];
        if token == 0 {
            return None;
        }
        let ok = self.read_range(range).is_some_and(|r| {
            token >= r.base && token < r.end && Self::read_hash(&r, token - r.base) == Some(TASK_TYPES[ty])
        });
        if ok {
            Some(token)
        } else {
            self.restart();
            None
        }
    }
}

// --- Tracked spawns (VISE `tracked_spawn.cpp`) ---------------------------------------------------

const CAPACITY: usize = 64;

/// The 16 bytes the title's pin function fills (its strong handle first).
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
struct Holder([u32; 4]);

#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    id: u32,
    /// 1 pending, 2 ready, 3 failed (VISE `TrackedSpawnState`).
    state: u32,
    occupied: bool,
    /// Released while its task ran: unpinned and freed when it ends, the entity kept.
    detached: bool,
    pinned: bool,
    holder: Holder,
    collector: usize,
    handle: (u64, u64),
}

struct Tracked {
    /// Boxed: the title's pin function is given the holders' addresses, which must not move.
    slots: Box<[Slot; CAPACITY]>,
    live: u64,
    next_id: u32,
    hot: [u64; 16],
    hot_next: usize,
    scans: Vec<Scan>,
}

fn tracked() -> &'static Mutex<Tracked> {
    static T: OnceLock<Mutex<Tracked>> = OnceLock::new();
    T.get_or_init(|| {
        Mutex::new(Tracked { slots: Box::new([Slot::default(); CAPACITY]), live: 0, next_id: 0, hot: [0; 16], hot_next: 0, scans: Vec::new() })
    })
}

/// Set after the title's pin or unpin did not do what VISE expects: spawns refused from then on.
static DISABLED: AtomicBool = AtomicBool::new(false);

impl Tracked {
    /// Unpins and settles the tasks of `owner` that finished (VISE `collect_tracked_spawns_with_owner`).
    fn collect(&mut self, t: &Title, owner: usize) {
        let mut mask = self.live;
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let slot = &mut self.slots[bit];
            if !slot.occupied || slot.collector != owner {
                continue;
            }
            let Some(end) = probe(owner, slot.holder.0[0]) else { continue };
            if slot.pinned {
                // SAFETY: the title's unpin (bytes checked), on its script thread, with the
                // holder its pin filled, while that holder's collector is the running one.
                unsafe {
                    let unpin: extern "C" fn(*mut Holder, usize) = std::mem::transmute(t.unpin);
                    unpin(&mut slot.holder, 0);
                }
            }
            self.live &= !(1u64 << bit);
            slot.pinned = false;
            slot.collector = 0;
            slot.holder = Holder::default();
            if slot.detached {
                *slot = Slot::default();
            } else if let Some(handle) = end {
                slot.state = 2;
                slot.handle = handle;
            } else {
                slot.state = 3;
                slot.handle = (0, 0);
            }
        }
    }

    fn slot_of(&mut self, id: u32) -> Option<usize> {
        (id != 0).then(|| self.slots.iter().position(|s| s.occupied && !s.detached && s.id == id)).flatten()
    }

    fn allocate_id(&mut self) -> u32 {
        let mut candidate = self.next_id;
        for _ in 0..=CAPACITY + 1 {
            candidate = candidate.wrapping_add(1).max(1);
            if !self.slots.iter().any(|s| s.occupied && !s.detached && s.id == candidate) {
                self.next_id = candidate;
                return candidate;
            }
        }
        0
    }

    /// The program's scan, kept across calls (VISE's `program_cache`, 256 programs).
    fn scan_of(&mut self, program: usize) -> Option<&mut Scan> {
        let (table, count) = task_table(program)?;
        let i = match self.scans.iter().position(|s| s.program == program) {
            Some(i) => {
                if self.scans[i].table != table || self.scans[i].count != count {
                    self.scans[i] = Scan::new(program, table, count);
                }
                i
            }
            None => {
                if self.scans.len() >= 256 {
                    self.scans.remove(0);
                }
                self.scans.push(Scan::new(program, table, count));
                self.scans.len() - 1
            }
        };
        let scan = &mut self.scans[i];
        // A program's ranges can be filled in place after a miss: look again a second later.
        if scan.complete() && scan.flags != ALL_TYPES && scan.retry_at.is_none_or(|at| Instant::now() >= at) {
            scan.restart();
        }
        Some(scan)
    }

    /// The running program's task token of type `ty` (VISE `scan_script_task_token`), checked
    /// against its live type record right now; 0 if it has none (yet).
    fn token(&mut self, program: usize, ty: usize) -> u32 {
        let Some(scan) = self.scan_of(program) else { return 0 };
        if scan.found[ty].0 == 0 && !scan.complete() {
            scan.advance(1024);
        }
        scan.validate(ty).unwrap_or(0)
    }

    /// The program's task flags, scanning a little more of it (VISE `lookup_program_task_flags_locked`).
    fn flags(&mut self, program: usize) -> u8 {
        let Some(scan) = self.scan_of(program) else { return 0 };
        if !scan.complete() {
            scan.advance(1024);
        }
        scan.flags
    }

    /// Asks for `model` unless loaded or asked lately (VISE `request_model_if_needed`).
    fn request_model(&mut self, model: u64) {
        if super::super::call(HAS_MODEL_LOADED, &[model]).is_some_and(|r| r[0] & 0xFF != 0) {
            self.hot.iter_mut().filter(|m| **m == model).for_each(|m| *m = 0);
            return;
        }
        if self.hot.contains(&model) {
            return;
        }
        let _ = super::super::call(REQUEST_MODEL, &[model]);
        let i = self.hot_next;
        self.hot[i] = model;
        self.hot_next = (i + 1) % self.hot.len();
    }
}

/// Collects finished tasks once per frame (VISE does it on each of its ticks).
fn collect_on_tick() {
    clear_regions();
    let Some(t) = TITLE.get() else { return };
    let mut s = tracked().lock().unwrap_or_else(PoisonError::into_inner);
    if s.live == 0 {
        return;
    }
    if let Some(owner) = collector(t, super::super::script_thread()) {
        s.collect(t, owner);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Ped,
    Vehicle,
    Object,
}

fn f32_of(w: u64) -> f32 {
    f32::from_bits(w as u32)
}

const NONE: Result<[u64; 4], Refused> = Ok([0; 4]);

fn create(kind: Kind, args: &[u64]) -> Result<[u64; 4], Refused> {
    let min = if kind == Kind::Object { 3 } else { 4 };
    if args.len() < min {
        return Err(Refused::InvalidArg);
    }
    let (model, lo, hi) = (args[0], args[1], args[2]);
    let (x, y, z) = (f32_of(lo), f32_of(lo >> 32), f32_of(hi));
    let heading = if kind == Kind::Object { 0.0 } else { f32_of(args[3]) };
    if model == 0 || !(x.is_finite() && y.is_finite() && z.is_finite() && heading.is_finite()) {
        return Err(Refused::InvalidArg);
    }
    if x.abs() >= 32768.0 || y.abs() >= 32768.0 || (kind == Kind::Object && z.abs() >= 2700.0) {
        return NONE;
    }
    let t = TITLE.get().ok_or(Refused::Unavailable)?;
    let thread = super::super::script_thread();
    let mut s = tracked().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(owner) = collector(t, thread) else { return NONE };
    s.collect(t, owner);
    if DISABLED.load(Ordering::Relaxed) {
        return Err(Refused::Unavailable);
    }
    let Some(index) = s.slots.iter().position(|s| !s.occupied) else { return NONE };
    let Some(program) = program(t, thread) else { return NONE };
    let ty = match kind {
        Kind::Ped => TYPE_PED,
        Kind::Vehicle => TYPE_VEHICLE,
        Kind::Object => TYPE_OBJECT,
    };
    let token = u64::from(s.token(program, ty));
    if token == 0 {
        return NONE;
    }
    s.request_model(model);
    let h = u64::from(heading.to_bits());
    let (native, inner): (u64, Vec<u64>) = match kind {
        // PED::_CREATE_PED_OUTFIT_VARIANT, 14 cells (VISE `tracked_ped_spawn_native`).
        Kind::Ped => (CREATE_PED_OUTFIT_VARIANT, vec![model, lo, hi, h, 1, 0, 1, 0, 0, u64::from(-15_793_149i32 as u32), 1, 0, 0, token]),
        // VEHICLE::_CREATE_VEHICLE_FROM_SETUP_ASYNC, 14 cells (region -1).
        Kind::Vehicle => (
            CREATE_VEHICLE_FROM_SETUP_ASYNC,
            vec![model, 0, 0, 0xFFFF_FFFF_0000_0000, lo, hi, h, 0x10100, 0, 0, 0xBF80_0000_0000_0000, 0, 0, token],
        ),
        // OBJECT::CREATE_OBJECT_NO_OFFSET, 11 cells: not networked, script host object, dynamic.
        Kind::Object => {
            let dynamic = args.get(3).is_none_or(|&d| d != 0);
            (CREATE_OBJECT_NO_OFFSET, vec![model, lo, hi, 0, 1, 0, dynamic as u64, 0, 0, 0, token])
        }
    };
    let Some(r) = super::super::call(native, &inner) else { return NONE };
    let task = r[0] as usize;
    if task < 0x10000 {
        return NONE;
    }
    let slot = &mut s.slots[index];
    *slot = Slot::default();
    // SAFETY: the title's pin (bytes checked), on its script thread right after the create native
    // returned `task` there, with a holder that stays put until unpinned (boxed slots).
    unsafe {
        let pin: extern "C" fn(*mut Holder, usize) = std::mem::transmute(t.pin);
        pin(&mut slot.holder, task);
    }
    if slot.holder.0[0] == 0 {
        // Dispatched but not pinned: the entity may still come; nothing to track it by.
        *slot = Slot::default();
        return NONE;
    }
    slot.collector = owner;
    slot.pinned = true;
    slot.occupied = true;
    slot.state = 1;
    s.live |= 1u64 << index;
    let id = s.allocate_id();
    s.slots[index].id = id;
    if id == 0 {
        s.slots[index].detached = true;
    }
    Ok([u64::from(id), 0, 0, 0])
}

/// `VISE::_GIVE_ITEM_TO_PED`: 1 when the title took the give, 0 when it did not (VISE
/// `item_give_native`). The task is pinned in a slot let go at once, so it is unpinned when it ends.
fn give(args: &[u64]) -> Result<[u64; 4], Refused> {
    if !(4..=5).contains(&args.len()) {
        return Err(Refused::InvalidArg);
    }
    let (lo, hi, item, count) = (args[0], args[1], args[2], args[3]);
    let fit = args.get(4).copied().unwrap_or(2);
    if (lo == 0 && hi == 0) || item == 0 || item > u64::from(u32::MAX) || !(1..=65535).contains(&count) || fit > 3 {
        return Err(Refused::InvalidArg);
    }
    // The task's fit cell, as the title's own menu fills it: keep, swap and drop, swap and remove, store.
    const FIT: [u64; 4] = [0, 1 | (1 << 32), 1 | (2 << 32), 2];
    if !super::super::natives::NATIVES.iter().any(|n| n.1 == GIVE_WEAPON_WITH_OPTIONS.0 && n.2 == GIVE_WEAPON_WITH_OPTIONS.1) {
        return Err(Refused::Unavailable);
    }
    let t = TITLE.get().ok_or(Refused::Unavailable)?;
    let thread = super::super::script_thread();
    let mut s = tracked().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(owner) = collector(t, thread) else { return NONE };
    s.collect(t, owner);
    if DISABLED.load(Ordering::Relaxed) {
        return Err(Refused::Unavailable);
    }
    let Some(index) = s.slots.iter().position(|s| !s.occupied) else { return NONE };
    let Some(program) = program(t, thread) else { return NONE };
    let token = u64::from(s.token(program, TYPE_VEHICLE));
    if token == 0 {
        return NONE;
    }
    // {ped, 0, 0, item, count | -1 << 32, 0xE4DF46D5 << 32, fit, 0, vehicle task token}: 10 cells.
    let inner = [lo, hi, 0, 0, item, count | (0xFFFF_FFFF << 32), 0xE4DF_46D5 << 32, FIT[fit as usize], 0, token];
    let Some(r) = super::super::call(GIVE_WEAPON_WITH_OPTIONS.0, &inner) else { return NONE };
    let task = r[0] as usize;
    if task < 0x10000 {
        return NONE;
    }
    let slot = &mut s.slots[index];
    *slot = Slot::default();
    // SAFETY: the title's pin (bytes checked), on its script thread right after the give native
    // returned `task` there, with a holder that stays put until unpinned (boxed slots).
    unsafe {
        let pin: extern "C" fn(*mut Holder, usize) = std::mem::transmute(t.pin);
        pin(&mut slot.holder, task);
    }
    if slot.holder.0[0] == 0 {
        // Already finished: nothing to unpin.
        *slot = Slot::default();
        return Ok([1, 0, 0, 0]);
    }
    slot.collector = owner;
    slot.pinned = true;
    slot.occupied = true;
    slot.state = 1;
    slot.detached = true;
    s.live |= 1u64 << index;
    Ok([1, 0, 0, 0])
}

/// `VISE::_CREATE_OBJECT`: 1 and the request id when the title queued it, 0 when it did not.
fn create_untracked(args: &[u64]) -> Result<[u64; 4], Refused> {
    let id = create(Kind::Object, args)?[0];
    if id == 0 {
        return Ok([0; 4]);
    }
    release(&[id])?;
    Ok([1, id, 0, 0])
}

fn result(args: &[u64]) -> Result<[u64; 4], Refused> {
    let id = *args.first().ok_or(Refused::InvalidArg)? as u32;
    let t = TITLE.get().ok_or(Refused::Unavailable)?;
    let mut s = tracked().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(owner) = collector(t, super::super::script_thread()) {
        s.collect(t, owner);
    }
    Ok(match s.slot_of(id).map(|i| s.slots[i]) {
        Some(slot) if slot.state == 2 => [2, slot.handle.0, slot.handle.1, 0],
        Some(slot) => [u64::from(slot.state), 0, 0, 0],
        None => [0; 4],
    })
}

fn release(args: &[u64]) -> Result<[u64; 4], Refused> {
    let id = *args.first().ok_or(Refused::InvalidArg)? as u32;
    let t = TITLE.get().ok_or(Refused::Unavailable)?;
    let mut s = tracked().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(owner) = collector(t, super::super::script_thread()) {
        s.collect(t, owner);
    }
    let Some(i) = s.slot_of(id) else { return Ok([0; 4]) };
    if s.live & (1u64 << i) != 0 {
        s.slots[i].detached = true;
        s.slots[i].id = 0;
    } else {
        s.slots[i] = Slot::default();
    }
    Ok([1, 0, 0, 0])
}

// --- Entity pools (VISE `entity_pools.cpp`) -------------------------------------------------------

thread_local! {
    /// The last snapshot of each kind, as `_POOL_SNAPSHOT_AT` hands it out.
    static SNAPSHOTS: RefCell<[Vec<(u64, u64)>; 3]> = const { RefCell::new([Vec::new(), Vec::new(), Vec::new()]) };
}

#[derive(Debug, Clone, Copy)]
struct Pool {
    storage: usize,
    stride: usize,
    capacity: u32,
    slots: usize,
    mask: u32,
}

fn pool(t: &Title, kind: usize) -> Option<Pool> {
    let at = read::<usize>(t.base + POOL_GLOBALS[kind]).filter(|&p| p >= 0x10000)?;
    let h = read::<[u8; 0x38]>(at)?;
    let word = |o: usize| u64::from_le_bytes(h[o..o + 8].try_into().unwrap_or_default());
    let half = |o: usize| u32::from_le_bytes(h[o..o + 4].try_into().unwrap_or_default());
    let p = Pool { storage: word(0) as usize, stride: half(8) as usize, capacity: half(0xC), slots: word(0x28) as usize, mask: half(0x30) };
    let ok = p.storage >= 0x10000
        && p.slots >= 0x10000
        && (0x80..=0x4000).contains(&p.stride)
        && (1..=POOL_MAX_CAPACITY[kind]).contains(&p.capacity)
        && p.mask != 0
        && p.storage.checked_add(p.capacity as usize * p.stride).is_some()
        && p.slots.checked_add(p.capacity as usize * 4).is_some();
    ok.then_some(p)
}

/// Whether the entity at `at` is a live one of `kind` (VISE `read_valid_entity_header`).
fn entity_ok(t: &Title, kind: usize, at: usize) -> bool {
    let Some(h) = read::<[u8; 0x80]>(at) else { return false };
    let vtable = usize::from_le_bytes(h[0..8].try_into().unwrap_or_default());
    let archetype = usize::from_le_bytes(h[0x20..0x28].try_into().unwrap_or_default());
    if h[0x30] != ENTITY_TYPE[kind] || archetype < 0x10000 || !t.in_image(vtable, 16) {
        return false;
    }
    read::<usize>(vtable + 8).is_some_and(|m| t.is_code(m))
}

fn guid_sane((lo, hi): (u64, u64)) -> bool {
    (lo != 0 || hi != 0) && [lo as u32, (lo >> 32) as u32, hi as u32, (hi >> 32) as u32].iter().all(|&w| w != u32::MAX)
}

#[repr(C, align(16))]
#[derive(Default)]
struct Guid([u64; 2]);

/// The entity's script handle, checked back to the same entity and slot (VISE `resolve_entity_handle`).
fn handle_of(t: &Title, entity: usize, slot_at: usize, slot_state: u32) -> Option<(u64, u64)> {
    let mut g = Guid::default();
    // SAFETY: the title's entity -> handle function (bytes checked), on its script thread, with a
    // live entity of its pool (checked) and an aligned 16-byte out.
    unsafe {
        let to_guid: extern "C" fn(usize, *mut Guid, i32) = std::mem::transmute(t.to_guid);
        to_guid(entity, &mut g, 2);
    }
    let handle = (g.0[0], g.0[1]);
    if !guid_sane(handle) {
        return None;
    }
    // SAFETY: the title's handle -> entity lookup (bytes checked), with the handle it just made.
    let back = unsafe {
        let resolve: extern "C" fn(*const Guid) -> usize = std::mem::transmute(t.resolve_guid);
        resolve(&g)
    };
    (back == entity && read::<u32>(slot_at) == Some(slot_state)).then_some(handle)
}

const MAX_SNAPSHOT: usize = 16384;

fn pool_snapshot(args: &[u64]) -> Result<[u64; 4], Refused> {
    let t = TITLE.get().ok_or(Refused::Unavailable)?;
    let Some(kind) = args.first().map(|&k| k as u32 as i32).filter(|k| (0..3).contains(k)).map(|k| k as usize) else {
        return Ok([0; 4]);
    };
    let mut found = Vec::new();
    if let Some(p) = pool(t, kind) {
        let cap = MAX_SNAPSHOT.min(p.capacity as usize);
        let mut i = 0u32;
        'pages: while i < p.capacity {
            // Slot words page by page: an unreadable page skips only its own slots.
            let at = p.slots + i as usize * 4;
            let in_page = ((0x1000 - (at & 0xFFF)) / 4).max(1) as u32;
            let n = in_page.min(p.capacity - i);
            if readable(at, n as usize * 4) {
                for j in 0..n {
                    let slot_at = at + j as usize * 4;
                    // SAFETY: inside the range checked readable just above.
                    let state = unsafe { (slot_at as *const u32).read_unaligned() };
                    if !state & p.mask != 0 {
                        continue;
                    }
                    let entity = p.storage + (i + j) as usize * p.stride;
                    if !entity_ok(t, kind, entity) {
                        continue;
                    }
                    if let Some(h) = handle_of(t, entity, slot_at, state) {
                        found.push(h);
                        if found.len() >= cap {
                            break 'pages;
                        }
                    }
                }
            }
            i += n;
        }
    }
    let count = found.len();
    SNAPSHOTS.with(|s| s.borrow_mut()[kind] = found);
    Ok([count as u64, 0, 0, 0])
}

fn pool_snapshot_at(args: &[u64]) -> Result<[u64; 4], Refused> {
    TITLE.get().ok_or(Refused::Unavailable)?;
    if args.len() < 2 {
        return Ok([0; 4]);
    }
    let (kind, index) = (args[0] as u32 as i32, args[1] as u32 as i32);
    if !(0..3).contains(&kind) || index < 0 {
        return Ok([0; 4]);
    }
    Ok(SNAPSHOTS.with(|s| s.borrow()[kind as usize].get(index as usize).map_or([0; 4], |&(lo, hi)| [lo, hi, 0, 0])))
}

// --- Dispatch and the tick's thread ---------------------------------------------------------------

/// Answers one of these natives; `None` for another hash.
pub(super) fn call(hash: u64, args: &[u64]) -> Option<Result<[u64; 4], Refused>> {
    if !NATIVES.iter().any(|n| n.1 == hash) {
        return None;
    }
    if TITLE.get().is_none() || !super::super::in_tick() {
        return Some(Err(Refused::Unavailable));
    }
    Some(match hash {
        CREATE_PED => create(Kind::Ped, args),
        CREATE_VEHICLE => create(Kind::Vehicle, args),
        CREATE_OBJECT => create(Kind::Object, args),
        CREATE_OBJECT_UNTRACKED => create_untracked(args),
        GIVE_ITEM => give(args),
        CREATE_RESULT => result(args),
        CREATE_RELEASE => release(args),
        POOL_SNAPSHOT => pool_snapshot(args),
        POOL_SNAPSHOT_AT => pool_snapshot_at(args),
        _ => Err(Refused::Unavailable),
    })
}

/// The rich script thread VISE ticks on (its program has ped, object and vehicle task types,
/// so spawns get tokens), and when it was last seen (ms since [`EPOCH`]).
static RICH_THREAD: AtomicUsize = AtomicUsize::new(0);
static RICH_SEEN_MS: AtomicU64 = AtomicU64::new(0);
/// How long a rich thread keeps the tick before others may have it again.
const RICH_HOLD_MS: u64 = 250;

fn now_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Whether a rich thread had the tick lately (then other threads wait for it).
pub fn rich_recent() -> bool {
    let seen = RICH_SEEN_MS.load(Ordering::Relaxed);
    seen != 0 && now_ms().saturating_sub(seen) < RICH_HOLD_MS
}

/// Whether the tick may run on script thread `thread` (inside the interpreter, in a tick of
/// ours): on the rich thread, or on any while none was seen lately (VISE's `RichThreadPin` and
/// its fallback window). Without the title's spawn functions, any thread.
pub fn tick_here(thread: usize) -> bool {
    let Some(t) = TITLE.get() else { return true };
    fresh_regions();
    let rich = program(t, thread).is_some_and(|p| tracked().lock().unwrap_or_else(PoisonError::into_inner).flags(p) == ALL_TYPES);
    if rich {
        RICH_THREAD.store(thread, Ordering::Relaxed);
        RICH_SEEN_MS.store(now_ms(), Ordering::Relaxed);
        return true;
    }
    if RICH_THREAD.load(Ordering::Relaxed) == thread {
        // That thread runs another program now.
        RICH_THREAD.store(0, Ordering::Relaxed);
        RICH_SEEN_MS.store(0, Ordering::Relaxed);
    }
    !rich_recent()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_spell_vise_s_names() {
        assert_eq!(&CREATE_PED.to_be_bytes(), b"VISETRP1");
        assert_eq!(&CREATE_VEHICLE.to_be_bytes(), b"VISETRV1");
        assert_eq!(&CREATE_OBJECT.to_be_bytes(), b"VISETRO1");
        assert_eq!(&CREATE_RESULT.to_be_bytes(), b"VISETRR1");
        assert_eq!(&CREATE_RELEASE.to_be_bytes(), b"VISETRX1");
        assert_eq!(&POOL_SNAPSHOT.to_be_bytes(), b"VISEPLSN");
        assert_eq!(&POOL_SNAPSHOT_AT.to_be_bytes(), b"VISEPLSA");
        assert_eq!(&GIVE_ITEM.to_be_bytes(), b"VISEGIV1");
    }

    #[test]
    fn the_title_s_create_natives_are_in_the_table_where_vise_verified_them() {
        for (hash, rva, _) in CREATE_HANDLERS {
            assert!(super::super::super::natives::NATIVES.iter().any(|n| n.1 == hash && n.2 == rva), "{hash:#x}");
        }
        assert!(super::super::super::natives::NATIVES.iter().any(|n| n.1 == GIVE_WEAPON_WITH_OPTIONS.0 && n.2 == GIVE_WEAPON_WITH_OPTIONS.1));
        for hash in [REQUEST_MODEL, HAS_MODEL_LOADED] {
            assert!(super::super::super::known(hash));
        }
    }

    #[test]
    fn outside_a_tick_they_are_refused_and_others_are_not_ours() {
        assert_eq!(call(0x1234, &[]), None);
        assert_eq!(call(CREATE_PED, &[1, 0, 0, 0]), Some(Err(Refused::Unavailable)));
        assert_eq!(call(POOL_SNAPSHOT, &[0]), Some(Err(Refused::Unavailable)));
    }

    #[test]
    fn the_token_scan_finds_each_type_and_rechecks_it() {
        // One range of 4 records (stride 136, type hash at +0x10), tokens 100..104.
        let mut records = vec![0u8; 4 * 136];
        for (i, h) in [7u64, TASK_TYPES[TYPE_VEHICLE], TASK_TYPES[TYPE_PED], TASK_TYPES[TYPE_OBJECT]].iter().enumerate() {
            records[i * 136 + 0x10..i * 136 + 0x18].copy_from_slice(&h.to_le_bytes());
        }
        let mut module = vec![0u8; 0x38];
        module[0x30..0x38].copy_from_slice(&(records.as_ptr() as usize).to_le_bytes());
        let mut table = vec![0u8; 24];
        table[0..8].copy_from_slice(&(module.as_ptr() as usize).to_le_bytes());
        table[16..20].copy_from_slice(&100u32.to_le_bytes());
        table[20..24].copy_from_slice(&104u32.to_le_bytes());
        clear_regions();
        let mut scan = Scan::new(1, table.as_ptr() as usize, 1);
        scan.advance(1024);
        assert!(scan.complete());
        assert_eq!(scan.flags, ALL_TYPES);
        assert_eq!(scan.validate(TYPE_PED), Some(102));
        assert_eq!(scan.validate(TYPE_OBJECT), Some(103));
        assert_eq!(scan.validate(TYPE_VEHICLE), Some(101));
        // The record changed under it: refused, and the scan starts over.
        records[2 * 136 + 0x10..2 * 136 + 0x18].copy_from_slice(&9u64.to_le_bytes());
        assert_eq!(scan.validate(TYPE_PED), None);
        assert_eq!(scan.flags, 0);
    }

    #[test]
    fn a_finished_task_gives_its_entity() {
        // Task: status 5 at q[2] bits 16..24, no error, a handle.
        let task = [0u64, 0, 5 << 16, 0, 0, 0x11, 0x22, 0];
        let mut records = vec![0u64; 4];
        records[3] = (1u64 << 56) | (task.as_ptr() as u64);
        let mut owner = vec![0u8; 0x1800];
        owner[0x1610..0x1618].copy_from_slice(&(records.as_ptr() as usize).to_le_bytes());
        owner[0x1618..0x161C].copy_from_slice(&4u32.to_le_bytes());
        owner[0x161C..0x1620].copy_from_slice(&8u32.to_le_bytes());
        clear_regions();
        let o = owner.as_ptr() as usize;
        assert_eq!(probe(o, 0x8000_0032), Some(Some((0x11, 0x22))));
        assert_eq!(probe(o, 0x8000_0033), None, "not a strong handle");
        let running = [0u64, 0, 4 << 16, 0, 0, 0, 0, 0];
        records[3] = (1u64 << 56) | (running.as_ptr() as u64);
        assert_eq!(probe(o, 0x8000_0032), None, "still running");
    }

    #[test]
    fn guids_are_checked_as_vise_checks_them() {
        assert!(guid_sane((1, 2)));
        assert!(!guid_sane((0, 0)));
        assert!(!guid_sane((0xFFFF_FFFF, 2)));
        assert!(!guid_sane((1, 0xFFFF_FFFF_0000_0001)));
    }
}
