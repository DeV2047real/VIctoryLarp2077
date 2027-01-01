//! [nvfix] VISE's money natives: `VISE::_ADD_CASH` (cash in hand and the bank's stacks),
//! `VISE::_GET_BANK_BALANCE` / `VISE::_LX_BANK`, `VISE::_BANK_CREDIT`, `VISE::_BANK_ROOM` and
//! `VISE::_BANK_DEBIT`, answered as VISE 1.2.1 does (MIT, letilav0) after its `core/src/cash.cpp`.
//! The bank transactions follow the pipeline VISE credits to ACDevkit/Kerosene `src/wallet.cpp`
//! (MIT attribution, as VISE gives it).
//!
//! The title's inventory functions are at VISE's 1.0.2.1 offsets, each checked byte for byte
//! before use; a group whose bytes differ is left out and its natives are refused. They run only
//! inside a tick of ours on the title's script thread, every read of memory the title did not hand
//! us goes through the kernel, and the money display is written only after it is read back holding
//! the old totals. As VISE's `invoke_guarded`, each call into the title's code runs under a crash
//! guard (`guard.c`, Windows' `__try` / `__except`): a crash in it is logged and these natives
//! answer -1 until the game restarts, instead of the game ending.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use super::{Code, Refused};

/// `VISE::_ADD_CASH` (pathset, delta -> balance).
pub const ADD_CASH: u64 = 0x5649_5345_4341_5331;
/// `VISE::_GET_BANK_BALANCE` (also sync the display -> balance).
pub const BANK_BALANCE: u64 = 0x5649_5345_4241_4E4B;
/// `VISE::_LX_BANK`, the same as [`BANK_BALANCE`] under Leonida Exchange's name.
pub const LX_BANK: u64 = 0x4C58_4241_4E4B_3031;
/// `VISE::_BANK_CREDIT` (amount -> paid in).
pub const BANK_CREDIT: u64 = 0x5649_5345_424B_4352;
/// `VISE::_BANK_ROOM` (-> what the bank's stacks still take).
pub const BANK_ROOM: u64 = 0x5649_5345_424B_524D;
/// `VISE::_BANK_DEBIT` (amount -> taken, all or nothing).
pub const BANK_DEBIT: u64 = 0x5649_5345_424B_4442;

pub const NATIVES: [(&str, u64); 6] = [
    ("VISE::_ADD_CASH", ADD_CASH),
    ("VISE::_GET_BANK_BALANCE", BANK_BALANCE),
    ("VISE::_LX_BANK", LX_BANK),
    ("VISE::_BANK_CREDIT", BANK_CREDIT),
    ("VISE::_BANK_ROOM", BANK_ROOM),
    ("VISE::_BANK_DEBIT", BANK_DEBIT),
];

/// The most money a stack or a total holds (VISE `cash_max_balance`).
pub const MAX_BALANCE: i64 = 999_999_999;

const CURRENCY_CASH: u32 = 0x7C40_7083;
const PATHSET_WALLET: u32 = 0x96F2_DE61;
const PATHSET_BANK: u32 = 0x545A_A73A;
const PATHSET_BANK_SECONDARY: u32 = 0x3CC9_BCDC;
const MONEY_CLASS_TYPE: u32 = 0x8DEB_FB98;
const CLASS_TYPE_OFFSET: usize = 0x18;
const REMOVE_REASON: u32 = 0x3B8F_078A;
const PAY_CREDIT_REASON: u32 = 0xBC94_03C8;
const INVENTORY_ID: usize = 0x0C;
const INVENTORY_STORAGE: usize = 0x10;
const INVENTORY_QUERY: usize = 0x198;
const TX_CHANGES: usize = 0x16C;
const MAX_STACKS: usize = 8;
const SLOT_SIZE: usize = 0x38;
const SCRIPT_MEMORY_SIZE: usize = 0x100_0000;
/// How long a debit's booking is waited for before the next one goes ahead (VISE `debit_hold_ms`).
const DEBIT_HOLD_MS: u64 = 2000;

// 1.0.2.1 offsets and the bytes found there (VISE `cash.cpp`).
const LOCAL_INVENTORY: (usize, &str) = (0x02ED_E700, "48 8B 05 31 87 C7 07 48");
const ITEM_DEFINITION: (usize, &str) = (0x0333_8D40, "56 48 8B 05 58 E8 87 07 48 85 C0 74");
const FOR_EACH: (usize, &str) = (0x02EB_7360, "41 56 56 57 53 48 81 EC");
const FIND_FIRST: (usize, &str) = (0x02EB_7310, "56 48 83 EC 20 8B 41 08");
const QUANTITY_SUM: (usize, &str) = (0x00B1_EF00, "56 57 53 48 81 EC A0");
const SCRIPT_MEMORY_CHECK: (usize, &str) = (0x03E8_9870, "48 2B 0D");
const CALLBACK_COPY: (usize, &str) = (0x008D_04C0, "48 85 C9 74 08 C5 F8 10");
const CALLBACK_DESTROY: (usize, &str) = (0x0000_4380, "C3 CC CC CC");
const ITEM_LOOKUP: (usize, &str) = (0x02EB_6CA0, "56 57 66 85 D2 74 6D 0F");
const INVENTORY_READY: (usize, &str) = (0x0012_9270, "48 89 D0 48 85 D2 74 0A 89 CA 48 89");
const INVENTORY_BY_ID: (usize, &str) = (0x00B4_4D50, "56 57 53 48 83 EC 20 48");
const INVENTORY_MANAGER: usize = 0x0A92_2BD8;
const PAY_CREDIT: (usize, &str) = (0x011F_C930, "4D 85 C9 0F 8F A7 7E CC");
const NO_TRANSACTION_ID: usize = 0x0AB3_CD80;
const BANK_TOTAL: (usize, &str) = (0x00B7_C910, "48 83 EC 28 48 8B 05 1D");
/// Both CURRENCY_CASH pathsets, both calls to the quantity sum, and the 64-bit add.
const BANK_SUM: (usize, &str) = (
    0x00B7_C940 + 0xB,
    "BA 83 70 40 7C 41 B8 3A A7 5A 54 48 89 CE E8 A2 25 FA FF 48 89 F1 BA 83 70 40 7C 41 B8 DC BC C9 3C 48 89 C7 E8 8C 25 FA FF 48 01 F8",
);
const STASH_TOTAL: (usize, &str) = (0x00B7_C990, "48 83 EC 28 48 8B 05 9D");
const CASH_TOTAL: (usize, &str) = (0x00B7_C9E0, "48 83 EC 28 48 8B 05 4D");
const ALL_TOTAL: (usize, &str) = (0x00B7_CA30, "48 83 EC 28 48 8B 05 FD");
const HUD_WALLET_UPDATED: (usize, &str) = (0x00B7_CA60, "48 83 EC 48 48 8D 44 24");
const BANK_NEW_TRANSACTION: (usize, &str) = (0x02EC_2410, "48 83 EC 28 89 D0 48 8D 54 24 27 44");
const BANK_FIND_SLOTS: (usize, &str) = (0x008F_8C70, "41 57 41 56 41 54 56 57 55 53 48 81");
const BANK_MAKE_CHANGE: (usize, &str) = (0x02EB_A520, "41 57 41 56 56 57 55 53 48 81 EC 48");
const BANK_ADD_CHANGE: (usize, &str) = (0x015A_4F20, "41 56 56 57 53 48 81 EC 18 02 00 00");
const BANK_FREE_CHANGE: (usize, &str) = (0x00BF_E920, "41 57 41 56 56 57 53 48 83 EC 20 48");
const BANK_COMMIT: (usize, &str) = (0x00DA_ABA0, "56 57 53 48 83 EC 20 48 89 D6 49 8B");
const BANK_FREE: (usize, &str) = (0x04D9_C130, "E9 1B 00 00 00 CC CC CC CC CC CC CC");
const BANK_NO_ITEM_ID: usize = 0x0ABB_6900;
const BANK_FIND_HELD: (usize, &str) = (0x02EC_22C0, "41 57 41 56 41 54 56 57 53 48 81 EC");
const BANK_ADD_REMOVAL: (usize, &str) = (0x05B6_6D00, "E9 8B BC 21 FC CC CC CC CC CC CC CC");
// The UI's field notify under the scripts' UI command lock (VISE `game_ui.cpp` `phone.*`).
const UI_LOCK: (usize, &str) = (0x0000_4B40, "41 57 41 56 56 57 55 53 48 83 EC 28 8B 69 1C");
const UI_UNLOCK: (usize, &str) = (0x04D9_DAB0, "48 8B 01 FF 49 10 75 2A 49 B8 00 00 00 00 FF FF");
const UI_FIELD: (usize, &str) = (0x0151_7F10, "56 57 53 48 83 EC 30 48 89 CE E8");
const UI_LOCK_OBJECT: usize = 0x0AAD_44E0;

/// The title's inventory functions (absolute addresses), VISE's `CashGame`.
#[derive(Debug, Clone, Copy)]
struct Game {
    local_inventory: usize,
    item_definition: usize,
    for_each: usize,
    find_first: usize,
    quantity_sum: usize,
    script_memory: usize,
    inventory_ready: usize,
    callback_copy: usize,
    callback_destroy: usize,
    item_lookup: Option<usize>,
    by_id: Option<(usize, usize)>,
    pay_credit: Option<usize>,
    no_transaction_id: usize,
    bank_total: Option<usize>,
    hud: Option<Hud>,
    bank_tx: Option<BankTx>,
    debit: Option<(usize, usize)>,
    notify: Option<Notify>,
}

#[derive(Debug, Clone, Copy)]
struct Hud {
    stash: usize,
    cash: usize,
    all: usize,
    updated: usize,
}

#[derive(Debug, Clone, Copy)]
struct BankTx {
    new_transaction: usize,
    find_slots: usize,
    make_change: usize,
    add_change: usize,
    free_change: usize,
    commit: usize,
    free: usize,
    no_item_id: usize,
}

#[derive(Debug, Clone, Copy)]
struct Notify {
    lock: usize,
    unlock: usize,
    field: usize,
    lock_object: usize,
}

static GAME: OnceLock<Option<Game>> = OnceLock::new();
/// The money display's bank field found last (VISE `money_field`).
static MONEY_FIELD: AtomicUsize = AtomicUsize::new(0);

// --- The crash guard ---------------------------------------------------------------------------

/// Set after a crash in the title's money code: these natives answer -1 from then on.
static OFF: AtomicBool = AtomicBool::new(false);

/// What crashed (`guard.c` `larp_fault`, VISE `CapturedFault`).
#[repr(C)]
#[derive(Debug, Default)]
struct Fault {
    code: u32,
    has_access: u32,
    address: u64,
    ip: u64,
    access: u64,
    target: u64,
}

unsafe extern "C-unwind" {
    /// Runs `f(user)`; 1 when it crashed (described in `out`), 0 when it returned (`guard.c`).
    fn larp_hle_guarded(f: unsafe extern "C-unwind" fn(*mut c_void), user: *mut c_void, out: *mut Fault) -> i32;
}

/// `f`'s result, or `None` when it crashed: then the crash is logged and these natives turn off.
/// Nothing that must be let go (a lock) may be held inside `f`: a crash skips what comes after it.
fn guarded<F: FnOnce() -> R, R>(step: &'static str, f: F) -> Option<R> {
    struct Call<F, R> {
        f: Option<F>,
        r: Option<R>,
    }
    unsafe extern "C-unwind" fn run<F: FnOnce() -> R, R>(user: *mut c_void) {
        // SAFETY: `guarded`'s `Call`, alive across this call.
        let call = unsafe { &mut *user.cast::<Call<F, R>>() };
        if let Some(f) = call.f.take() {
            call.r = Some(f());
        }
    }
    let mut call = Call { f: Some(f), r: None };
    let mut fault = Fault::default();
    // SAFETY: `run` for this `Call`, which outlives the call; `fault` is ours.
    let crashed = unsafe { larp_hle_guarded(run::<F, R>, (&raw mut call).cast(), &mut fault) } != 0;
    if !crashed {
        return call.r;
    }
    OFF.store(true, Ordering::Release);
    let base = super::super::image_base();
    let rva = |a: u64| if base != 0 && a as usize >= base { format!("title+{:#X}", a as usize - base) } else { format!("{a:#X}") };
    tracing::error!(
        step,
        code = format_args!("{:#010X}", fault.code),
        at = %rva(fault.ip),
        reading = fault.has_access != 0 && fault.access == 0,
        target = format_args!("{:#X}", fault.target),
        "script: VISE's money natives: the title's code crashed (caught); they answer -1 until the game restarts"
    );
    None
}

/// Finds the title's inventory functions in `c` (the code the other natives were found in).
pub(super) fn locate(c: &Code, image_size: usize) {
    let game = resolve(c, image_size);
    if let Some(g) = &game {
        tracing::info!(
            collect = g.item_lookup.is_some(),
            bank_total = g.bank_total.is_some(),
            hud = g.hud.is_some(),
            bank_tx = g.bank_tx.is_some(),
            debit = g.debit.is_some(),
            notify = g.notify.is_some(),
            "script: VISE's money natives found in the title"
        );
    } else {
        tracing::warn!("script: VISE's money natives refused: the inventory code's bytes differ from 1.0.2.1");
    }
    let _ = GAME.set(game);
}

fn resolve(c: &Code, image_size: usize) -> Option<Game> {
    let ok = |(rva, bytes): (usize, &str)| c.matches(rva, &super::super::parse_pattern(bytes));
    let at = |check: (usize, &str)| ok(check).then_some(c.base + check.0);
    let data = |rva: usize, len: usize| (rva + len <= image_size).then_some(c.base + rva);
    let local_inventory = at(LOCAL_INVENTORY)?;
    let item_definition = at(ITEM_DEFINITION)?;
    let for_each = at(FOR_EACH)?;
    let find_first = at(FIND_FIRST)?;
    let quantity_sum = at(QUANTITY_SUM)?;
    if !ok(SCRIPT_MEMORY_CHECK) {
        return None;
    }
    let script_memory = c.base + c.rel(SCRIPT_MEMORY_CHECK.0, 3)?;
    // The rage::function closures need the title's copy and destroy thunks, and readiness is
    // checked before every walk: without them VISE falls back to less, here they are required.
    let callback_copy = at(CALLBACK_COPY)?;
    let callback_destroy = at(CALLBACK_DESTROY)?;
    let inventory_ready = at(INVENTORY_READY)?;
    let no_transaction_id = data(NO_TRANSACTION_ID, 4)?;
    let bank_total = (ok(BANK_TOTAL) && ok(BANK_SUM)).then_some(c.base + BANK_TOTAL.0);
    let hud = (bank_total.is_some() && ok(STASH_TOTAL) && ok(CASH_TOTAL) && ok(ALL_TOTAL) && ok(HUD_WALLET_UPDATED)).then(|| Hud {
        stash: c.base + STASH_TOTAL.0,
        cash: c.base + CASH_TOTAL.0,
        all: c.base + ALL_TOTAL.0,
        updated: c.base + HUD_WALLET_UPDATED.0,
    });
    let bank_tx = (|| {
        Some(BankTx {
            new_transaction: at(BANK_NEW_TRANSACTION)?,
            find_slots: at(BANK_FIND_SLOTS)?,
            make_change: at(BANK_MAKE_CHANGE)?,
            add_change: at(BANK_ADD_CHANGE)?,
            free_change: at(BANK_FREE_CHANGE)?,
            commit: at(BANK_COMMIT)?,
            free: at(BANK_FREE)?,
            no_item_id: data(BANK_NO_ITEM_ID, 16)?,
        })
    })();
    let debit = bank_tx.and_then(|_| Some((at(BANK_FIND_HELD)?, at(BANK_ADD_REMOVAL)?)));
    let notify = (|| {
        Some(Notify { lock: at(UI_LOCK)?, unlock: at(UI_UNLOCK)?, field: at(UI_FIELD)?, lock_object: data(UI_LOCK_OBJECT, 0x20)? })
    })();
    Some(Game {
        local_inventory,
        item_definition,
        for_each,
        find_first,
        quantity_sum,
        script_memory,
        inventory_ready,
        callback_copy,
        callback_destroy,
        item_lookup: at(ITEM_LOOKUP),
        by_id: at(INVENTORY_BY_ID).and_then(|f| Some((data(INVENTORY_MANAGER, 8)?, f))),
        pay_credit: at(PAY_CREDIT),
        no_transaction_id,
        bank_total,
        hud,
        bank_tx,
        debit,
        notify,
    })
}

/// Answers money native `hash`; `None` for a native not of these.
pub(super) fn call(hash: u64, args: &[u64]) -> Option<Result<[u64; 4], Refused>> {
    if !NATIVES.iter().any(|n| n.1 == hash) {
        return None;
    }
    let Some(Some(game)) = GAME.get() else { return Some(Err(Refused::Unavailable)) };
    if !super::super::in_tick() {
        return Some(Err(Refused::Unavailable));
    }
    let word = |v: i64| Ok([v as u64, 0, 0, 0]);
    if OFF.load(Ordering::Acquire) {
        return Some(word(-1));
    }
    let whole = |name, f: fn(&Game, &[u64]) -> Result<i64, Refused>| guarded(name, || f(game, args)).unwrap_or(Ok(-1));
    Some(match hash {
        ADD_CASH => whole("VISE::_ADD_CASH", add_cash).and_then(word),
        BANK_BALANCE | LX_BANK => whole("VISE::_GET_BANK_BALANCE", bank_balance).and_then(word),
        BANK_CREDIT => bank_credit(game, args).and_then(word),
        BANK_ROOM => bank_room(game, args).and_then(word),
        BANK_DEBIT => bank_debit(game, args).and_then(word),
        _ => Err(Refused::Unavailable),
    })
}

// --- Memory ------------------------------------------------------------------------------------

/// `T` at `at` through the kernel: `None` where it is not readable.
fn read<T: Copy + Default>(at: usize) -> Option<T> {
    super::super::read(at)
}

/// `bytes` to `at` through the kernel: `false` where it is not writable.
fn write(at: usize, bytes: &[u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if at < 0x10000 {
        return false;
    }
    let mut done = 0usize;
    // SAFETY: the kernel checks the destination; the source is ours.
    let ok = unsafe { WriteProcessMemory(GetCurrentProcess(), at as *const _, bytes.as_ptr().cast(), bytes.len(), &mut done) };
    ok != 0 && done == bytes.len()
}

fn add_capped(a: i64, b: i64) -> i64 {
    if a > MAX_BALANCE - b { MAX_BALANCE } else { a + b }
}

// --- The inventory walk ------------------------------------------------------------------------

/// The closure `for_each` takes (rage::function: payload, then invoke, copy and destroy).
#[repr(C, align(16))]
struct Closure {
    payload: [usize; 10],
    callback: usize,
    copy: usize,
    destroy: usize,
    tail: usize,
}
const _: () = assert!(size_of::<Closure>() == 0x70);

struct Collector {
    item_lookup: usize,
    items: [usize; MAX_STACKS],
    count: usize,
}

/// VISE's `collect_cash_callback`: each element's CURRENCY_CASH stack, up to eight different.
extern "C-unwind" fn collect_cash(payload: *mut usize, element: *const u8, variant: u32) -> u32 {
    if payload.is_null() || element.is_null() {
        return 1;
    }
    // SAFETY: our closure's payload (its first word is our collector) and the title's element.
    unsafe {
        let collector = payload.read() as *mut Collector;
        let Some(c) = collector.as_mut() else { return 1 };
        let list = element.add(8).cast::<usize>().read_unaligned();
        let count = element.add(0x10).cast::<u16>().read_unaligned();
        let lookup: extern "C-unwind" fn(usize, u16, u32, u32) -> usize = std::mem::transmute(c.item_lookup);
        let found = lookup(list, count, CURRENCY_CASH, variant);
        if found != 0 && c.count < MAX_STACKS && !c.items[..c.count].contains(&found) {
            c.items[c.count] = found;
            c.count += 1;
        }
    }
    1
}

#[derive(Default)]
struct Found {
    inventory: usize,
    items: Vec<usize>,
    no_inventory: bool,
    not_ready: bool,
    no_definition: bool,
}

/// The inventory's id and storage, and whether the title says it is ready.
fn ready(g: &Game, inv: usize) -> bool {
    let (Some(id), Some(storage)) = (read::<u32>(inv + INVENTORY_ID), read::<u64>(inv + INVENTORY_STORAGE)) else {
        return false;
    };
    // SAFETY: the title's readiness check, found by its bytes, on its script thread.
    unsafe { std::mem::transmute::<usize, extern "C-unwind" fn(u32, u64) -> u32>(g.inventory_ready)(id, storage) != 0 }
}

fn walk(g: &Game, inv: usize, definition: usize) -> Vec<usize> {
    // SAFETY: the title's walk over the inventory, with a closure laid out as it takes one; its
    // callback (ours or the title's) runs before it returns, while `collector`/`first` live.
    unsafe {
        let for_each: extern "C-unwind" fn(usize, usize, *mut Closure) = std::mem::transmute(g.for_each);
        if let Some(lookup) = g.item_lookup {
            let mut collector = Collector { item_lookup: lookup, items: [0; MAX_STACKS], count: 0 };
            let mut ctx = Closure { payload: [0; 10], callback: collect_cash as extern "C-unwind" fn(*mut usize, *const u8, u32) -> u32 as usize, copy: g.callback_copy, destroy: g.callback_destroy, tail: 0 };
            ctx.payload[0] = &raw mut collector as usize;
            for_each(inv, definition, &mut ctx);
            return collector.items[..collector.count].to_vec();
        }
        let mut first = 0usize;
        let mut ctx = Closure { payload: [0; 10], callback: g.find_first, copy: g.callback_copy, destroy: g.callback_destroy, tail: 0 };
        ctx.payload[0] = &raw mut first as usize;
        ctx.payload[1] = (CURRENCY_CASH as usize) << 32;
        for_each(inv, definition, &mut ctx);
        if first != 0 { vec![first] } else { Vec::new() }
    }
}

/// VISE's `find_thunk`: the CURRENCY_CASH stacks in `pathset` of the local player's inventory.
fn find(g: &Game, pathset: u32) -> Found {
    let mut f = Found::default();
    // SAFETY: the title's functions, found by their bytes, on its script thread.
    let inv = unsafe { std::mem::transmute::<usize, extern "C-unwind" fn() -> usize>(g.local_inventory)() };
    if inv == 0 {
        f.no_inventory = true;
        return f;
    }
    f.inventory = inv;
    if !ready(g, inv) {
        f.not_ready = true;
        return f;
    }
    // SAFETY: as above.
    let definition = unsafe { std::mem::transmute::<usize, extern "C-unwind" fn(u32) -> usize>(g.item_definition)(pathset) };
    if definition == 0 {
        f.no_definition = true;
        return f;
    }
    f.items = walk(g, inv, definition);
    // As the title's own quantity native: through the inventory manager when the ped's is empty.
    if f.items.is_empty()
        && let Some((manager, by_id)) = g.by_id
        && let Some(mgr) = read::<usize>(manager).filter(|&m| m != 0)
        && let Some(get_id) = read::<usize>(inv).and_then(|vt| read::<usize>(vt + 8)).filter(|&f| f != 0)
    {
        // SAFETY: the inventory's own id method and the manager's lookup, on the script thread.
        let other = unsafe {
            let id = std::mem::transmute::<usize, extern "C-unwind" fn(usize) -> u32>(get_id)(inv);
            std::mem::transmute::<usize, extern "C-unwind" fn(usize, u32) -> usize>(by_id)(mgr, id)
        };
        if other != 0 && other != inv {
            f.inventory = other;
            f.items = walk(g, other, definition);
        }
    }
    f
}

/// VISE's `add_thunk`: `delta` into (or out of) the stacks, clamped at $0 and the most; the new total.
fn add(items: &[usize], pathset: u32, delta: i64) -> i64 {
    // SAFETY: the stacks the title's walk just gave, quantity at +0x18.
    let get = |i: usize| unsafe { ((items[i] + 0x18) as *const i64).read() };
    let set = |i: usize, q: i64| unsafe { ((items[i] + 0x18) as *mut i64).write(q) };
    let mut q: Vec<i64> = (0..items.len()).map(|i| get(i).clamp(0, MAX_BALANCE)).collect();
    let total = q.iter().fold(0, |t, &v| add_capped(t, v));
    let target = if delta > 0 {
        add_capped(total, delta.min(MAX_BALANCE))
    } else if delta < 0 {
        if delta < -total { 0 } else { total + delta }
    } else {
        total
    };
    let applied = target - total;
    if applied > 0 {
        // The bank's stacks are tiered: into the highest, so a deposit never stalls.
        let dst = if pathset == PATHSET_BANK { items.len() - 1 } else { 0 };
        q[dst] = add_capped(q[dst], applied);
        set(dst, q[dst]);
    } else if applied < 0 {
        let mut remaining = -applied;
        for i in (0..items.len()).rev() {
            if remaining <= 0 {
                break;
            }
            let take = q[i].min(remaining);
            q[i] -= take;
            set(i, q[i]);
            remaining -= take;
        }
    }
    (0..items.len()).fold(0, |t, i| add_capped(t, get(i).clamp(0, MAX_BALANCE)))
}

// --- Totals and the money display --------------------------------------------------------------

/// Cash in hand and the bank (both its pathsets), by the title's quantity sum.
fn totals(g: &Game, with_wallet: bool) -> Option<(i64, i64)> {
    // SAFETY: the title's functions, found by their bytes, on its script thread.
    unsafe {
        let inv = std::mem::transmute::<usize, extern "C-unwind" fn() -> usize>(g.local_inventory)();
        if inv == 0 {
            return None;
        }
        let sum: extern "C-unwind" fn(usize, u32, u32) -> i64 = std::mem::transmute(g.quantity_sum);
        let wallet = if with_wallet { sum(inv, CURRENCY_CASH, PATHSET_WALLET) } else { 0 };
        let primary = sum(inv, CURRENCY_CASH, PATHSET_BANK);
        let secondary = sum(inv, CURRENCY_CASH, PATHSET_BANK_SECONDARY);
        if primary < 0 || secondary < 0 {
            return None;
        }
        Some((wallet, primary.checked_add(secondary)?))
    }
}

/// VISE's `native_hud_thunk`: the title's own "wallet updated" with its totals.
fn hud_updated(g: &Game) {
    let (Some(h), Some(bank)) = (g.hud, g.bank_total) else { return };
    // SAFETY: the title's totals and its HUD broadcast, found by their bytes, on its script thread.
    unsafe {
        let total = |f: usize| std::mem::transmute::<usize, extern "C-unwind" fn() -> i64>(f)();
        let (cash, bank, stash, all) = (total(h.cash), total(bank), total(h.stash), total(h.all));
        std::mem::transmute::<usize, extern "C-unwind" fn(i64, i64, i64, i64)>(h.updated)(all, cash, stash, bank);
    }
}

/// Whether the cell at `wallet` is a money object's (its class pointer right before it).
fn money_object(wallet: usize) -> bool {
    read::<usize>(wallet - 8)
        .filter(|&k| k >= 0x10000)
        .and_then(|k| read::<u32>(k + CLASS_TYPE_OFFSET))
        .is_some_and(|t| t == MONEY_CLASS_TYPE)
}

fn script_memory(g: &Game) -> Option<usize> {
    read::<usize>(g.script_memory).filter(|&s| s != 0)
}

/// VISE's `search_thunk`: the one money object holding `wallet` and `bank` (or, with `bank`
/// `None`, `wallet` and any bank) in the script memory; its bank field and bank value.
fn search(g: &Game, wallet: i32, bank: Option<i32>) -> Option<(usize, i32)> {
    const CHUNK: usize = 0x1_0000;
    let start = script_memory(g)?;
    let mut found: Option<(usize, i32)> = None;
    let mut buf = vec![0u8; CHUNK];
    let mut at = start;
    while at < start + SCRIPT_MEMORY_SIZE {
        // Pages the kernel will not read are skipped, a chunk at a time, then a page at a time.
        let span = CHUNK.min(start + SCRIPT_MEMORY_SIZE - at);
        let mut pieces = vec![(at, span)];
        if !read_into(at, &mut buf[..span]) {
            pieces = (0..span / 0x1000).map(|p| (at + p * 0x1000, 0x1000)).collect();
        }
        for (from, len) in pieces {
            let off = from - at;
            if from != at && !read_into(from, &mut buf[off..off + len]) {
                continue;
            }
            // 8-aligned wallet cells after an 8-byte class pointer; the bank cell right after.
            let mut i = off + 8;
            while i + 8 <= off + len {
                let w = i32::from_le_bytes(buf[i..i + 4].try_into().unwrap_or_default());
                let b = i32::from_le_bytes(buf[i + 4..i + 8].try_into().unwrap_or_default());
                let bank_ok = match bank {
                    Some(want) => b == want,
                    None => (0..=MAX_BALANCE as i32).contains(&b),
                };
                if w == wallet && bank_ok && money_object(at + i) {
                    if found.is_some() {
                        return None; // ambiguous: more than one money object holds these
                    }
                    found = Some((at + i + 4, b));
                    if bank.is_some() {
                        return found;
                    }
                }
                i += 8;
            }
        }
        at += span;
    }
    found
}

fn read_into(at: usize, buf: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut done = 0usize;
    // SAFETY: the kernel checks the source; the destination is ours.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, buf.as_mut_ptr().cast(), buf.len(), &mut done) };
    ok != 0 && done == buf.len()
}

/// Whether bank field `field` (in the script memory) still holds `wallet` / `bank`.
fn holds(g: &Game, field: usize, wallet: i32, bank: i32) -> bool {
    let Some(start) = script_memory(g) else { return false };
    field >= start + 12
        && field + 4 <= start + SCRIPT_MEMORY_SIZE
        && read::<i32>(field - 4) == Some(wallet)
        && read::<i32>(field) == Some(bank)
        && money_object(field - 4)
}

/// The title's UI field notify for `field`, under the scripts' UI command lock.
fn notify(g: &Game, field: usize) -> bool {
    let Some(n) = g.notify else { return false };
    // SAFETY: the title's lock, notify and unlock, found by their bytes, on its script thread.
    let (lock, unlock, changed) = unsafe {
        (
            std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(n.lock),
            std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(n.unlock),
            std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(n.field),
        )
    };
    // Each under its own guard (VISE `phone_notify_one`): the UI lock is let go even when the
    // notify crashed.
    if guarded("UI lock", || lock(n.lock_object)).is_none() {
        return false;
    }
    let notified = guarded("UI field notify", || changed(field)).is_some();
    let unlocked = guarded("UI unlock", || unlock(n.lock_object)).is_some();
    notified && unlocked
}

/// VISE's `find_money_field`: the display's bank field while it holds both totals.
fn money_field(g: &Game, wallet: i64, bank: i64) -> Option<usize> {
    if !(0..=MAX_BALANCE).contains(&wallet) || !(0..=MAX_BALANCE).contains(&bank) {
        return None;
    }
    let (w, b) = (wallet as i32, bank as i32);
    let last = MONEY_FIELD.load(Ordering::Acquire);
    if last != 0 && holds(g, last, w, b) {
        return Some(last);
    }
    let field = search(g, w, Some(b)).map(|f| f.0);
    MONEY_FIELD.store(field.unwrap_or(0), Ordering::Release);
    field
}

/// VISE's `refresh_money_display`: after a booking, the new totals into the money display when it
/// held the old ones.
fn refresh_display(g: &Game, before: (i64, i64)) {
    let Some((wallet, bank)) = totals(g, true) else { return };
    if (wallet, bank) == before {
        return;
    }
    let Some(field) = money_field(g, before.0, before.1) else {
        tracing::info!(wallet = before.0, bank = before.1, "script: VISE::_ADD_CASH: money display not refreshed (none held the old totals)");
        return;
    };
    let mut ok = holds(g, field, before.0 as i32, before.1 as i32) && {
        let mut cells = [0u8; 8];
        cells[..4].copy_from_slice(&(wallet.clamp(0, MAX_BALANCE) as i32).to_le_bytes());
        cells[4..].copy_from_slice(&(bank.clamp(0, MAX_BALANCE) as i32).to_le_bytes());
        write(field - 4, &cells)
    };
    if !ok {
        MONEY_FIELD.store(0, Ordering::Release);
    }
    if ok && wallet != before.0 {
        ok = notify(g, field - 4);
    }
    if ok && bank != before.1 {
        ok = notify(g, field);
    }
    if !ok {
        tracing::warn!(wallet, bank, "script: VISE::_ADD_CASH: money display refresh failed");
    }
}

/// VISE's `sync_bank_display`: the display's bank to `bank` where its wallet already agrees.
fn sync_bank_display(g: &Game, wallet: i64, bank: i64) {
    hud_updated(g);
    if !(0..=MAX_BALANCE).contains(&wallet) || !(0..=MAX_BALANCE).contains(&bank) {
        return;
    }
    let Some((field, shown)) = search(g, wallet as i32, None) else { return };
    if i64::from(shown) == bank || !holds(g, field, wallet as i32, shown) {
        return;
    }
    if write(field, &(bank as i32).to_le_bytes()) {
        notify(g, field);
    }
}

// --- The natives -------------------------------------------------------------------------------

/// `VISE::_ADD_CASH` (pathset, delta): the pathset's new balance, -1 when unknown.
fn add_cash(g: &Game, args: &[u64]) -> Result<i64, Refused> {
    if args.len() != 2 || args[0] > u64::from(u32::MAX) {
        return Err(Refused::InvalidArg);
    }
    let pathset = args[0] as u32;
    let delta = args[1] as i64;
    let before = (delta != 0 && (pathset == PATHSET_WALLET || pathset == PATHSET_BANK)).then(|| totals(g, true)).flatten();
    let found = find(g, pathset);
    if !found.items.is_empty() {
        let balance = add(&found.items, pathset, delta);
        if let Some(before) = before {
            refresh_display(g, before);
        }
        if delta != 0 && pathset == PATHSET_WALLET {
            hud_updated(g);
        }
        return Ok(balance);
    }
    let walked = found.inventory != 0 && !found.no_definition && !found.not_ready;
    if walked && delta <= 0 {
        // The title drops the item when a bucket reaches $0: the balance is $0, not unknown.
        return Ok(0);
    }
    if walked && delta > 0 && pathset == PATHSET_WALLET && let Some(pay) = g.pay_credit {
        // An empty wallet has no cash item yet: the title's own credit transaction makes one.
        let amount = delta.clamp(1, MAX_BALANCE);
        if let (Some(query), Some(none)) = (read::<u64>(found.inventory + INVENTORY_QUERY), read::<u32>(g.no_transaction_id))
            && query >= 0x10000
        {
            let mut tx = none;
            let flags = 0u8;
            // SAFETY: the title's credit, found by its bytes, on its script thread.
            unsafe {
                let f: extern "C-unwind" fn(u64, *mut u32, u32, i64, u32, *const u8) = std::mem::transmute(pay);
                f(query, &mut tx, CURRENCY_CASH, amount, PAY_CREDIT_REASON, &flags);
            }
            if tx != none {
                if let Some(before) = before {
                    refresh_display(g, before);
                }
                hud_updated(g);
                return Ok(amount);
            }
        }
        tracing::warn!(delta, "script: VISE::_ADD_CASH: empty wallet credit failed");
        return Ok(-1);
    }
    if delta != 0 {
        let why = if found.no_inventory {
            "local player inventory null"
        } else if found.not_ready {
            "inventory not ready"
        } else if found.no_definition {
            "pathset definition not found"
        } else {
            "no cash item in bucket"
        };
        tracing::warn!(pathset = format_args!("{pathset:08X}"), delta, "script: VISE::_ADD_CASH: {why}");
    }
    Ok(-1)
}

/// `VISE::_GET_BANK_BALANCE` (sync the display): the bank's balance, -1 when unknown.
fn bank_balance(g: &Game, args: &[u64]) -> Result<i64, Refused> {
    if args.len() != 1 {
        return Err(Refused::InvalidArg);
    }
    let with_wallet = args[0] != 0;
    Ok(match totals(g, with_wallet) {
        Some((wallet, bank)) => {
            if with_wallet {
                sync_bank_display(g, wallet, bank);
            }
            bank
        }
        None => -1,
    })
}

/// The local inventory's query handle and the bank's definition, when its inventory is ready.
fn bank_query(g: &Game) -> Option<(u64, usize)> {
    // SAFETY: the title's functions, found by their bytes, on its script thread.
    let inv = unsafe { std::mem::transmute::<usize, extern "C-unwind" fn() -> usize>(g.local_inventory)() };
    if inv == 0 {
        return None;
    }
    let query = read::<u64>(inv + INVENTORY_QUERY).filter(|&q| q >= 0x10000)?;
    if !ready(g, inv) {
        return None;
    }
    // SAFETY: as above.
    let def = unsafe { std::mem::transmute::<usize, extern "C-unwind" fn(u32) -> usize>(g.item_definition)(PATHSET_BANK) };
    (def != 0).then_some((query, def))
}

/// The title's slot list (VISE `BankSlotList`): four entries inline, more on the title's heap.
#[repr(C, align(16))]
struct Slots {
    capacity: u32,
    count: u32,
    data: *mut u8,
    own: [u8; 4 * SLOT_SIZE],
}

impl Slots {
    fn new() -> Box<Self> {
        let mut s = Box::new(Slots { capacity: 4, count: 0, data: std::ptr::null_mut(), own: [0; 4 * SLOT_SIZE] });
        s.data = s.own.as_mut_ptr();
        s
    }

    /// Entry `k`'s bytes.
    fn entry(&self, k: usize) -> Option<&[u8]> {
        if self.data.is_null() || k >= self.count as usize || k >= 64 {
            return None;
        }
        // SAFETY: the list the title filled: `count` entries of SLOT_SIZE at `data`.
        Some(unsafe { std::slice::from_raw_parts(self.data.add(k * SLOT_SIZE), SLOT_SIZE) })
    }

    fn release(&mut self, free: usize) {
        if !self.data.is_null() && self.data != self.own.as_mut_ptr() {
            // SAFETY: the title's heap block for a list that outgrew its four entries.
            unsafe { std::mem::transmute::<usize, extern "C-unwind" fn(*mut u8)>(free)(self.data) };
        }
        self.data = std::ptr::null_mut();
    }
}

fn word<T: Copy>(b: &[u8], at: usize) -> T {
    // SAFETY: `at + size_of::<T>()` is inside a SLOT_SIZE entry (callers' offsets).
    unsafe { b.as_ptr().add(at).cast::<T>().read_unaligned() }
}

/// A slot's key, part and id, when it is a real one.
fn slot_part(e: &[u8]) -> Option<(i64, u32)> {
    let (k0, k1, part, id) = (word::<u64>(e, 0), word::<u64>(e, 8), word::<i64>(e, 0x20), word::<u32>(e, 0x30));
    (id != 0 && k0 != 0 && k1 != 0 && part > 0).then_some((part, id))
}

/// VISE's `bank_tx_thunk`: with `commit`, pays `amount` into the bank's stacks (what fits);
/// without, asks how much of `amount` they take.
fn bank_tx(g: &Game, t: &BankTx, amount: i64, commit: bool) -> i64 {
    let Some((query, def)) = bank_query(g) else { return -1 };
    // SAFETY: the title's bank transaction functions, found by their bytes, on its script thread,
    // with the buffers laid out as they take them.
    unsafe {
        let find_slots: extern "C-unwind" fn(u64, u32, i64, *mut Slots, usize, usize) -> u8 = std::mem::transmute(t.find_slots);
        let mut slots = Slots::new();
        if !commit {
            let found = find_slots(query, CURRENCY_CASH, amount, &mut *slots, def, 0) != 0;
            let mut room = 0;
            for k in 0..slots.count as usize {
                if let Some((part, _)) = slots.entry(k).and_then(slot_part).filter(|_| found) {
                    room = add_capped(room, part);
                }
            }
            let any = found && slots.count > 0;
            slots.release(t.free);
            return if any { room } else { -1 };
        }
        let Some(none) = read::<u32>(g.no_transaction_id) else { return -1 };
        let new_tx: extern "C-unwind" fn(u64, u32, u8, u32) -> u64 = std::mem::transmute(t.new_transaction);
        let mut tx = new_tx(query, PAY_CREDIT_REASON, 0, 0);
        if tx < 0x10000 {
            return -1;
        }
        let found = find_slots(query, CURRENCY_CASH, amount, &mut *slots, def, 0) != 0;
        let make: extern "C-unwind" fn(*mut u8, u32, i64, *const u8, u32, u8, u32, *const u8, u64, u8) = std::mem::transmute(t.make_change);
        let add: extern "C-unwind" fn(u64, *mut u8, u8) = std::mem::transmute(t.add_change);
        let free_change: extern "C-unwind" fn(*mut u8) = std::mem::transmute(t.free_change);
        let no_item: [u8; 16] = read(t.no_item_id).unwrap_or_default();
        let mut fits = 0;
        for k in 0..if found { slots.count as usize } else { 0 } {
            let Some(e) = slots.entry(k) else { break };
            let Some((part, id)) = slot_part(e) else { continue };
            #[repr(C, align(16))]
            struct Change([u8; 0x200]);
            #[repr(C, align(16))]
            struct Id([u8; 16]);
            let mut change = Box::new(Change([0; 0x200]));
            let inst = Id(no_item);
            make(change.0.as_mut_ptr(), CURRENCY_CASH, part, e.as_ptr(), id, 0, PAY_CREDIT_REASON, inst.0.as_ptr(), 0, 1);
            add(tx, change.0.as_mut_ptr(), 0);
            free_change(change.0.as_mut_ptr());
            fits = add_capped(fits, part);
        }
        let mut tx_id = none;
        let changes = read::<u32>(tx as usize + TX_CHANGES).unwrap_or(0);
        if changes != 0 {
            let commit_fn: extern "C-unwind" fn(u64, *mut u32, *mut u64) = std::mem::transmute(t.commit);
            commit_fn(query, &mut tx_id, &mut tx);
        } else if let Some(delete) = read::<usize>(tx as usize).and_then(|vt| read::<usize>(vt + 3 * 8)).filter(|&f| f != 0) {
            std::mem::transmute::<usize, extern "C-unwind" fn(u64, u32)>(delete)(tx, 1);
        }
        let any = found && slots.count > 0;
        slots.release(t.free);
        if tx_id != none {
            fits
        } else if any && fits == 0 {
            0
        } else {
            -1
        }
    }
}

/// The last debit, until the title books it (VISE `debit_pending` / `_booked_at` / `_until_ms`).
struct Debit {
    pending: bool,
    booked_at: i64,
    until: Option<Instant>,
}

static DEBIT: Mutex<Debit> = Mutex::new(Debit { pending: false, booked_at: 0, until: None });

/// `VISE::_BANK_CREDIT` (amount): what was paid into the bank, -1 when nothing could be.
fn bank_credit(g: &Game, args: &[u64]) -> Result<i64, Refused> {
    if args.len() != 1 {
        return Err(Refused::InvalidArg);
    }
    let Some(t) = g.bank_tx else { return Err(Refused::Unavailable) };
    let amount = args[0] as i64;
    if !(1..=MAX_BALANCE).contains(&amount) {
        return Ok(-1);
    }
    // Held across the credit too: a debit never reads a total that has this credit in it before
    // the pending debit's mark is moved up for it.
    let mut d = DEBIT.lock().unwrap_or_else(PoisonError::into_inner);
    // The lock is ours and held outside the guard, so a crash never leaves it held.
    let paid = guarded("VISE::_BANK_CREDIT", || bank_tx(g, &t, amount, true)).unwrap_or(-1);
    if paid > 0 && d.pending {
        d.booked_at += paid;
    }
    Ok(paid)
}

/// `VISE::_BANK_ROOM`: how much more the bank's stacks take, -1 when unknown.
fn bank_room(g: &Game, args: &[u64]) -> Result<i64, Refused> {
    if !args.is_empty() {
        return Err(Refused::InvalidArg);
    }
    let Some(t) = g.bank_tx else { return Err(Refused::Unavailable) };
    Ok(guarded("VISE::_BANK_ROOM", || bank_tx(g, &t, MAX_BALANCE, false)).unwrap_or(-1))
}

/// `VISE::_BANK_DEBIT` (amount): `amount` when all of it was taken from the bank, 0 when it
/// does not hold that much (or the last debit is not booked yet), -1 when it could not be asked.
fn bank_debit(g: &Game, args: &[u64]) -> Result<i64, Refused> {
    if args.len() != 1 {
        return Err(Refused::InvalidArg);
    }
    let (Some(t), Some((find_held, add_removal))) = (g.bank_tx, g.debit) else { return Err(Refused::Unavailable) };
    let amount = args[0] as i64;
    if !(1..=MAX_BALANCE).contains(&amount) {
        return Ok(-1);
    }
    let mut d = DEBIT.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    if d.pending && d.until.is_none_or(|u| now >= u) {
        d.pending = false;
    }
    // SAFETY: the title's bank total, found by its bytes, on its script thread.
    let Some(total_before) =
        guarded("VISE::_BANK_DEBIT", || g.bank_total.map(|f| unsafe { std::mem::transmute::<usize, extern "C-unwind" fn() -> i64>(f)() }))
    else {
        return Ok(-1);
    };
    // Without the total, a pending debit holds until its time runs out.
    if d.pending && total_before.is_none_or(|t| t > d.booked_at) {
        return Ok(0);
    }
    d.pending = false; // the one before is booked (or there was none)
    let Some(result) = guarded("VISE::_BANK_DEBIT", || debit(g, &t, find_held, add_removal, amount)) else { return Ok(-1) };
    if result == amount {
        d.pending = true;
        d.booked_at = total_before.map_or(0, |t| t - amount);
        d.until = Some(now + std::time::Duration::from_millis(DEBIT_HOLD_MS));
    }
    Ok(result)
}

/// One removal from a stack, as the title's own remove-items transaction builds it.
#[repr(C)]
struct Removal {
    vtable: usize,
    zero: u64,
    reason: u32,
    flag: u8,
    pad: [u8; 3],
    instance: [u8; 16],
    amount: i64,
    item: u32,
    pad2: u32,
}
const _: () = assert!(std::mem::offset_of!(Removal, instance) == 0x18 && std::mem::offset_of!(Removal, item) == 0x30);

/// VISE's `bank_debit_thunk`: all or nothing from the bank's own stacks (never cash in hand).
fn debit(g: &Game, t: &BankTx, find_held: usize, add_removal: usize, amount: i64) -> i64 {
    let Some((query, def)) = bank_query(g) else { return -1 };
    let Some(none) = read::<u32>(g.no_transaction_id) else { return -1 };
    // SAFETY: the title's bank functions, found by their bytes, on its script thread.
    unsafe {
        let find: extern "C-unwind" fn(u64, u32, i64, *mut Slots, usize, usize) -> u8 = std::mem::transmute(find_held);
        let mut slots = Slots::new();
        let found = find(query, CURRENCY_CASH, amount, &mut *slots, def, 0) != 0;
        let mut held = 0;
        for k in 0..if found { slots.count as usize } else { 0 } {
            let Some(e) = slots.entry(k) else { break };
            let part = word::<i64>(e, 0x20);
            if part > 0 {
                held = add_capped(held, part);
            }
        }
        let mut result = -1;
        if held < amount {
            result = 0;
        } else {
            let new_tx: extern "C-unwind" fn(u64, u32, u8, u32) -> u64 = std::mem::transmute(t.new_transaction);
            let mut tx = new_tx(query, REMOVE_REASON, 0, 0);
            let mut tx_id = none;
            if tx >= 0x10000 {
                let add: extern "C-unwind" fn(u64, *mut Removal, u8) -> u8 = std::mem::transmute(add_removal);
                let (mut added, mut refused) = (0, false);
                for k in 0..slots.count as usize {
                    let Some(e) = slots.entry(k) else { break };
                    let mut r = Removal {
                        vtable: 0,
                        zero: 0,
                        reason: REMOVE_REASON,
                        flag: 0,
                        pad: [0; 3],
                        instance: word::<[u8; 16]>(e, 0x10),
                        amount: word::<i64>(e, 0x20),
                        item: CURRENCY_CASH,
                        pad2: 0,
                    };
                    if r.amount <= 0 {
                        continue;
                    }
                    if add(tx, &mut r, 0) == 0 {
                        refused = true;
                        break;
                    }
                    added += 1;
                }
                if !refused && added != 0 {
                    let commit: extern "C-unwind" fn(u64, *mut u32, *mut u64) = std::mem::transmute(t.commit);
                    commit(query, &mut tx_id, &mut tx);
                } else if let Some(vt) = read::<usize>(tx as usize).filter(|&v| v != 0) {
                    // Dropped as the title drops one whose commit it refused: abort, then delete.
                    if let Some(abort) = read::<usize>(vt + 9 * 8).filter(|&f| f != 0) {
                        std::mem::transmute::<usize, extern "C-unwind" fn(u64)>(abort)(tx);
                    }
                    if let Some(delete) = read::<usize>(vt + 3 * 8).filter(|&f| f != 0) {
                        std::mem::transmute::<usize, extern "C-unwind" fn(u64, u32)>(delete)(tx, 1);
                    }
                }
            }
            if tx_id != none {
                result = amount;
            }
        }
        slots.release(t.free);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_vises() {
        assert_eq!(ADD_CASH.to_be_bytes(), *b"VISECAS1");
        assert_eq!(BANK_BALANCE.to_be_bytes(), *b"VISEBANK");
        assert_eq!(LX_BANK.to_be_bytes(), *b"LXBANK01");
        assert_eq!(BANK_CREDIT.to_be_bytes(), *b"VISEBKCR");
        assert_eq!(BANK_ROOM.to_be_bytes(), *b"VISEBKRM");
        assert_eq!(BANK_DEBIT.to_be_bytes(), *b"VISEBKDB");
    }

    #[test]
    fn the_guard_catches_a_crash_and_lets_panics_through() {
        assert_eq!(guarded("test", || 7), Some(7));
        // SAFETY: not safe at all: a read of address 8, which the guard must catch.
        let crashed = guarded("test", || unsafe { std::ptr::read_volatile(8 as *const u64) });
        assert_eq!(crashed, None);
        assert!(OFF.swap(false, Ordering::AcqRel), "a crash turns the money natives off");
        // A Rust panic is not a crash: it goes on to whoever catches it, and nothing turns off.
        let panicked = std::panic::catch_unwind(|| guarded("test", || panic!("not a crash")));
        assert!(panicked.is_err());
        assert!(!OFF.load(Ordering::Acquire));
        // And the guard still works after both.
        assert_eq!(guarded("test", || 8), Some(8));
    }

    fn stacks(q: &[i64]) -> Vec<Box<[i64; 4]>> {
        q.iter().map(|&v| Box::new([0, 0, 0, v])).collect()
    }

    fn addrs(s: &[Box<[i64; 4]>]) -> Vec<usize> {
        s.iter().map(|b| b.as_ptr() as usize).collect()
    }

    #[test]
    fn money_goes_in_and_out_of_the_stacks_as_vise_puts_it() {
        let s = stacks(&[100, 50]);
        assert_eq!(add(&addrs(&s), PATHSET_WALLET, 25), 175);
        assert_eq!((s[0][3], s[1][3]), (125, 50));
        // The bank pays into its last (highest) stack.
        assert_eq!(add(&addrs(&s), PATHSET_BANK, 5), 180);
        assert_eq!(s[1][3], 55);
        // Takes come from the last stack first and stop at $0.
        assert_eq!(add(&addrs(&s), PATHSET_WALLET, -60), 120);
        assert_eq!((s[0][3], s[1][3]), (120, 0));
        assert_eq!(add(&addrs(&s), PATHSET_WALLET, -1000), 0);
        // And never past the most.
        assert_eq!(add(&addrs(&s), PATHSET_WALLET, i64::MAX), MAX_BALANCE);
        assert_eq!(add(&addrs(&s), PATHSET_WALLET, 0), MAX_BALANCE);
    }
}
