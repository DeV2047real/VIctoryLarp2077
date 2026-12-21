//! [nvfix] A district's logo each time the player enters it. The title shows one only the first
//! time: its district watcher (title+0x3CB9800, build 1.0.2.1) looks the district's "visited"
//! record up in the profile's stats, shows the logo only while the record is not set, and sets
//! it as it does. Districts without a record have no logo and stay without.
//!
//! Two calls in that function are ours (`larp_game::hooks::DistrictLogos`):
//! * the lookup ([`lookup`]): a district already visited is answered with a record that is not
//!   set, so the watcher goes the way of a first visit, its own waits and checks included;
//! * the set ([`set_visited`]): the watcher shows the logo when it succeeds. For a district
//!   visited before, the profile is left as it is and the answer is yes.
//!
//! Right after a logo its district is answered as visited for [`AGAIN`], so walking along a
//! border does not repeat it.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long after its logo a district does not show it again.
const AGAIN: Duration = Duration::from_secs(60);
/// Where a record holds the stat's value (bit 0: visited).
const VALUE: usize = 0x10;

type Lookup = unsafe extern "system" fn(u32) -> *const u8;
type Set = unsafe extern "system" fn(u32, u8, u32, u32, u8) -> u8;

static TITLE: OnceLock<(Lookup, Set)> = OnceLock::new();

/// A record whose district was never visited; the watcher reads nothing of it but the value.
static NOT_VISITED: [u64; 8] = [0; 8];

/// The district whose logo was shown last, and when (ms of [`now`]).
static LAST: AtomicU32 = AtomicU32::new(0);
static LAST_AT: AtomicU64 = AtomicU64::new(0);

/// Off with `LARP_DISTRICT_LOGOS=0`: once per district, as the title has it.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_DISTRICT_LOGOS").is_ok_and(|v| matches!(v.trim(), "0" | "off")))
}

/// Keeps the title's two functions for the calls of ours.
///
/// # Safety
/// `lookup` and `set` are the addresses of the title's functions the two calls named.
pub unsafe fn install(lookup: usize, set: usize) {
    // SAFETY: by contract; their signatures are read off the call sites.
    let _ = TITLE.set(unsafe { (std::mem::transmute::<usize, Lookup>(lookup), std::mem::transmute::<usize, Set>(set)) });
}

fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Whether a district visited before shows its logo now: not for [`AGAIN`] after its last one.
fn shows_again(district: u32, last: u32, since: u64) -> bool {
    district != last || since >= AGAIN.as_millis() as u64
}

/// # Safety
/// `record` is null or one of the title's.
unsafe fn visited(record: *const u8) -> bool {
    // SAFETY: by contract; the watcher reads the same byte.
    !record.is_null() && unsafe { record.add(VALUE).read_volatile() } & 1 != 0
}

/// In place of the watcher's lookup of a district's record.
///
/// # Safety
/// Called by the title at the call it stands in for, after [`install`].
pub unsafe extern "system" fn lookup(district: u32) -> *const u8 {
    let Some((lookup, _)) = TITLE.get() else { return std::ptr::null() };
    // SAFETY: the title's own call.
    let record = unsafe { lookup(district) };
    let since = now().saturating_sub(LAST_AT.load(Ordering::Relaxed));
    // SAFETY: the title's record.
    if unsafe { visited(record) } && shows_again(district, LAST.load(Ordering::Relaxed), since) {
        return NOT_VISITED.as_ptr().cast();
    }
    record
}

/// In place of the watcher's set of a district's record, right before the logo.
///
/// # Safety
/// As [`lookup`].
pub unsafe extern "system" fn set_visited(district: u32, value: u8, a: u32, b: u32, c: u8) -> u8 {
    let Some((lookup, set)) = TITLE.get() else { return 0 };
    // SAFETY: the title's own functions, called as it does.
    let shown = unsafe { if visited(lookup(district)) { 1 } else { set(district, value, a, b, c) } };
    if shown != 0 {
        LAST.store(district, Ordering::Relaxed);
        LAST_AT.store(now(), Ordering::Relaxed);
        tracing::debug!("district {district:#010x}: its logo");
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU8;

    static VISITED: [AtomicU8; 0x20] = [const { AtomicU8::new(0) }; 0x20];
    static SETS: AtomicU32 = AtomicU32::new(0);

    unsafe extern "system" fn title_lookup(district: u32) -> *const u8 {
        if district == 7 { VISITED.as_ptr().cast() } else { std::ptr::null() }
    }

    unsafe extern "system" fn title_set(_: u32, value: u8, _: u32, _: u32, _: u8) -> u8 {
        SETS.fetch_add(1, Ordering::Relaxed);
        VISITED[VALUE].store(value, Ordering::Relaxed);
        1
    }

    #[test]
    fn a_visited_district_shows_again_and_its_record_is_set_once() {
        // SAFETY: the stand-ins have the title's signatures.
        unsafe {
            install(title_lookup as *const () as usize, title_set as *const () as usize);
            // No record: no logo, now as before.
            assert!(lookup(3).is_null());
            // The first visit is the title's own.
            assert!(!visited(lookup(7)));
            assert_eq!(set_visited(7, 1, 7, 0, 1), 1);
            assert_eq!(SETS.load(Ordering::Relaxed), 1);
            // Right after its logo: visited, so none.
            assert!(visited(lookup(7)));
            // Another district's logo since: as a first visit, with the profile left alone.
            LAST.store(9, Ordering::Relaxed);
            let record = lookup(7);
            assert!(!record.is_null() && !visited(record));
            assert_eq!(set_visited(7, 1, 7, 0, 1), 1);
            assert_eq!(SETS.load(Ordering::Relaxed), 1);
        }
    }

    #[test]
    fn the_same_district_waits() {
        assert!(!shows_again(7, 7, 59_999));
        assert!(shows_again(7, 7, 60_000));
        assert!(shows_again(8, 7, 0));
    }
}
