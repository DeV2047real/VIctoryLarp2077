//! [nvfix] Research for the phone's home screen order (a temporary diagnostic): which of the
//! title's UI natives (`DATABINDING::`, `UIEVENTS::`, `UIAPPS::`) its scripts call, with what,
//! while the phone opens. The home screen's grid is `UiHomeScreenApp._homeScreenDynamicAppList`,
//! which the phone's script fills; these calls show how, so its order can be changed.
//!
//! After `vi_radio`'s `natlog` (MIT): the interpreter's one native call site (title+0x3de7503,
//! `lea rcx,[rsp+0xa8]; vzeroupper; call r15`) calls a stub of ours instead, put in before the
//! title runs, which does the same through [`dispatch`]. It only times and logs while a window of
//! [`WINDOW`] after the phone becomes active is open (at most [`SESSIONS`] times a run).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const SITE: usize = 0x03DE_7503;
const ORIGINAL: [u8; 14] = [0x48, 0x8D, 0x8C, 0x24, 0xA8, 0x00, 0x00, 0x00, 0xC5, 0xF8, 0x77, 0x41, 0xFF, 0xD7];

/// How long after the phone opens calls are logged.
const WINDOW: Duration = Duration::from_secs(15);
/// How many openings of the phone are logged.
const SESSIONS: u32 = 3;
/// The most lines one opening logs.
const LINES: u32 = 600;

static EPOCH: OnceLock<Instant> = OnceLock::new();
/// Until when (ms since [`EPOCH`]; 0 none) calls are logged.
static UNTIL: AtomicU64 = AtomicU64::new(0);
static LOGGED: AtomicU32 = AtomicU32::new(0);
static SESSION: AtomicU32 = AtomicU32::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);

fn now_ms() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The UI natives by handler address.
fn watched() -> &'static HashMap<usize, &'static str> {
    static W: OnceLock<HashMap<usize, &'static str>> = OnceLock::new();
    W.get_or_init(|| {
        let base = BASE.load(Ordering::Relaxed);
        super::natives::NATIVES
            .iter()
            .filter(|n| ["DATABINDING::", "UIEVENTS::", "UIAPPS::"].iter().any(|p| n.0.starts_with(p)))
            .map(|n| (base + n.2, n.0))
            .collect()
    })
}

/// Puts the stub in at the interpreter's call site of the image at `base`, and the tick that
/// watches the phone.
///
/// # Safety
/// `base` is the mapped 1.0.2.1 title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    BASE.store(base, Ordering::Relaxed);
    let mut stub = Vec::with_capacity(40);
    // The call to the stub put a return address on the stack: the title's rsp+0xa8 is ours+0xb0.
    stub.extend_from_slice(&[0x48, 0x8D, 0x8C, 0x24, 0xB0, 0x00, 0x00, 0x00]); // lea rcx,[rsp+0xb0]
    stub.extend_from_slice(&[0xC5, 0xF8, 0x77]); // vzeroupper
    stub.extend_from_slice(&[0x4C, 0x89, 0xFA]); // mov rdx,r15
    stub.extend_from_slice(&[0x48, 0x83, 0xEC, 0x28]); // sub rsp,0x28 (shadow space, 16-aligned)
    stub.extend_from_slice(&[0x48, 0xB8]); // mov rax, dispatch
    stub.extend_from_slice(&(dispatch as *const () as usize as u64).to_le_bytes());
    stub.extend_from_slice(&[0xFF, 0xD0]); // call rax
    stub.extend_from_slice(&[0x48, 0x83, 0xC4, 0x28]); // add rsp,0x28
    stub.push(0xC3); // ret
    // SAFETY: the interpreter's call site, its bytes checked by `call_stub`; no title thread yet.
    match unsafe { larp_loader::call_stub(base + SITE, &ORIGINAL, &stub) } {
        Ok(()) => {
            tracing::info!("phone research: the title's UI natives are logged for {}s each time the phone opens (first {SESSIONS})", WINDOW.as_secs());
            super::on_tick(Arc::new(|_| watch_phone()));
        }
        Err(e) => tracing::warn!("phone research: the interpreter's call site not hooked: {e}"),
    }
}

/// Our tick: opens a window of logging when the player's phone becomes active.
fn watch_phone() {
    static TICKS: AtomicU32 = AtomicU32::new(0);
    static ACTIVE: AtomicU32 = AtomicU32::new(0);
    if !TICKS.fetch_add(1, Ordering::Relaxed).is_multiple_of(10) || SESSION.load(Ordering::Relaxed) >= SESSIONS {
        return;
    }
    let Some(ped) = super::call_named("PLAYER::PLAYER_PED_ID", &[]) else { return };
    let active = super::call_named("MOBILE::_IS_PED_MOBILE_PHONE_ACTIVE", &[ped[0], ped[1]]).is_some_and(|r| r[0] as u8 != 0);
    if ACTIVE.swap(active as u32, Ordering::Relaxed) == 0 && active {
        let session = SESSION.fetch_add(1, Ordering::Relaxed) + 1;
        LOGGED.store(0, Ordering::Relaxed);
        watched();
        UNTIL.store(now_ms() + WINDOW.as_millis() as u64, Ordering::Relaxed);
        tracing::info!(session, "phone research: the phone is out; logging the title's UI natives");
    }
}

/// Whether `len` bytes at `at` can be read.
fn readable(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
    if at < 0x10000 || at > 0x7FFF_FFFF_0000 {
        return false;
    }
    // SAFETY: a query of our own process's memory into a struct of the size given.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
        return false;
    }
    let end = info.BaseAddress as usize + info.RegionSize;
    info.State == MEM_COMMIT && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0 && at + len <= end
}

/// A word as the log shows it: a short printable text where it points at one.
fn word(v: u64) -> String {
    let at = v as usize;
    if readable(at, 48) {
        // SAFETY: 48 readable bytes, checked just now.
        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, 48) };
        let n = bytes.iter().position(|&b| b == 0).unwrap_or(0);
        if n >= 3 && bytes[..n].iter().all(|b| (0x20..0x7F).contains(b)) {
            return format!("{v:#x}\"{}\"", String::from_utf8_lossy(&bytes[..n]));
        }
    }
    format!("{v:#x}")
}

/// The interpreter's native call: the native, and while the window is open, what a UI native
/// was given and gave.
unsafe extern "system" fn dispatch(ctx: usize, native: usize) {
    // SAFETY: the interpreter's handler and its call context, as it would have called them.
    let call = |ctx| unsafe { std::mem::transmute::<usize, extern "C" fn(usize)>(native)(ctx) };
    let until = UNTIL.load(Ordering::Relaxed);
    if until == 0 {
        return call(ctx);
    }
    if now_ms() > until {
        UNTIL.store(0, Ordering::Relaxed);
        tracing::info!(lines = LOGGED.load(Ordering::Relaxed), "phone research: window over");
        return call(ctx);
    }
    let Some(name) = watched().get(&native).copied() else { return call(ctx) };
    // SAFETY: the interpreter's context: arguments, results, argument count (`super::CallCtx`).
    let (args, results, count) = unsafe { ((ctx as *const usize).read(), ((ctx + 8) as *const usize).read(), ((ctx + 16) as *const i32).read()) };
    let shown = count.clamp(0, 8) as usize;
    let given: Vec<String> = if readable(args, shown * 8) {
        // SAFETY: readable argument words.
        (0..shown).map(|i| word(unsafe { ((args + i * 8) as *const u64).read() })).collect()
    } else {
        Vec::new()
    };
    call(ctx);
    if LOGGED.fetch_add(1, Ordering::Relaxed) >= LINES {
        return;
    }
    // SAFETY: the result words, if readable.
    let result = if readable(results, 8) { format!("{:#x}", unsafe { (results as *const u64).read() }) } else { "-".into() };
    tracing::info!(native = name, count, args = given.join(" "), result, "phone research: call");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_show_texts_they_point_at() {
        let text = *b"_homeScreenDynamicAppList\0..............................";
        let w = word(text.as_ptr() as u64);
        assert!(w.ends_with("\"_homeScreenDynamicAppList\""), "{w}");
        assert_eq!(word(0x1234), "0x1234");
    }
}
