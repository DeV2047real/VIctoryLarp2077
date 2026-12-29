//! [nvfix] Homestead 0.4.0's page state, recorded beside its pictures (`record`): its painter
//! (`look`, RVA 0x189DE0 of the 0.4.0 release, sha256 95d7ec30…) is given the page's state as its
//! third argument. While drawing is recorded, each time the text in the state changes (a new page,
//! entry or option), the state is written as `state-NNNN.txt`, at most `MOST` times a run: its bytes,
//! with every Rust `String` and `Vec` in it (capacity, pointer, length) decoded two levels down. The
//! map from 0.4.0's menu to rc25's page.
//!
//! The same hook shows the page with rc25's look (`classic`): once 0.4.0 has drawn its picture into
//! the canvas it was given (its second argument: the pixels' `Vec<u32>`, the width at +0x28), the
//! page is read from the state and drawn over it, unless `larp-homestead-040-look` is beside the
//! mod. The last good page stands in while 0.4.0 rebuilds one, and an unchanged page is copied. Beside it, `state-NNNN.bin` holds the state and every buffer
//! reachable from it, three pointers deep (`snapshot`), so a page can be replayed away from the game.

/// The painter's offset in the 0.4.0 release and its first instructions (`push rbp; push r15; push r14`).
const PAINTER: usize = 0x18_9DE0;
const PROLOGUE: [u8; 5] = [0x55, 0x41, 0x57, 0x41, 0x56];
/// How much of the state is written.
const STATE_LEN: usize = 0x600;
/// How many states a run writes at most.
const MOST: usize = 2000;
/// How many bytes one snapshot holds at most.
const SNAP_MOST: usize = 1 << 20;
/// How much behind each pointer found in it.
const BEHIND: usize = 0x200;

/// One line per 8 bytes of `bytes` (at `base` in the title's memory), with what they hold.
pub fn describe(bytes: &[u8], read: &dyn Fn(usize, usize) -> Option<Vec<u8>>, depth: u32) -> String {
    let q = |i: usize| bytes.get(i..i + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
    let mut out = String::new();
    let mut i = 0;
    while i + 8 <= bytes.len() {
        let v = q(i).unwrap_or(0);
        let mut note = String::new();
        // A String or Vec: (capacity, pointer, length), length at most the capacity.
        if let (Some(cap), Some(ptr), Some(len)) = (q(i), q(i + 8), q(i + 16))
            && plausible(ptr)
            && len <= cap
            && cap < 1 << 24
            && len > 0
        {
            if let Some(data) = read(ptr, len.min(BEHIND))
                && let Ok(text) = std::str::from_utf8(&data)
                && text.chars().all(|c| !c.is_control() || c == '\n')
            {
                note = format!("String({len}) {text:?}");
            } else if let Some(data) = read(ptr, BEHIND.min(len.saturating_mul(8)).max(64)) {
                note = format!("Vec? cap {cap} len {len} @ {ptr:#x}");
                if depth > 0 {
                    let inner = describe(&data, read, depth - 1);
                    note.push_str(&format!("\n    [{}]", inner.trim_end().replace('\n', "\n     ")));
                }
            }
        }
        if note.is_empty() && plausible(v) && depth > 0 && let Some(data) = read(v, 0x80) {
            note = format!("-> {}", describe(&data, read, 0).lines().filter(|l| l.contains('"')).collect::<Vec<_>>().join(" | "));
        }
        let f = f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let g = f32::from_le_bytes(bytes[i + 4..i + 8].try_into().unwrap());
        let floats = if (f.abs() > 0.01 && f.abs() < 10000.0) || (g.abs() > 0.01 && g.abs() < 10000.0) { format!(" f{f:.2},{g:.2}") } else { String::new() };
        out.push_str(&format!("+{i:03x} {v:016x}{floats} {note}\n"));
        i += 8;
    }
    out
}

/// The state at `at` and what it points to, `depth` pointers deep: each region once, as
/// (address, bytes), at most `SNAP_MOST` bytes in all. A (capacity, pointer, length) triple brings
/// up to 0x100 bytes per element behind the pointer, any other pointer 0x100 bytes.
pub fn snapshot(at: usize, len: usize, read: &dyn Fn(usize, usize) -> Option<Vec<u8>>, depth: u32) -> Vec<(usize, Vec<u8>)> {
    let mut out: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut total = 0usize;
    // Nearest first, so that a full snapshot keeps the state's own texts.
    let mut todo = std::collections::VecDeque::from([(at, len, depth)]);
    while let Some((at, len, depth)) = todo.pop_front() {
        if !seen.insert(at) || total >= SNAP_MOST {
            continue;
        }
        // The longest readable of the asked length, halving down to 16 bytes.
        let mut want = len.min(SNAP_MOST - total);
        let bytes = loop {
            if let Some(b) = read(at, want) {
                break Some(b);
            }
            if want <= 16 {
                break None;
            }
            want /= 2;
        };
        let Some(bytes) = bytes else { continue };
        total += bytes.len();
        if depth > 0 {
            let q = |i: usize| bytes.get(i..i + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
            let mut i = 0;
            while i + 8 <= bytes.len() {
                let v = q(i).unwrap_or(0);
                if plausible(v) {
                    // The pointer of a (capacity, pointer, length) triple: its elements.
                    let n = match (i.checked_sub(8).and_then(|j| q(j)), q(i + 8)) {
                        (Some(cap), Some(n)) if n <= cap && cap < 1 << 24 && n > 0 => n,
                        _ => 0,
                    };
                    let want = if n > 0 { (n * 0x100).clamp(0x40, 0x8000) } else { 0x100 };
                    todo.push_back((v, want, depth - 1));
                }
                i += 8;
            }
        }
        out.push((at, bytes));
    }
    out
}

/// A snapshot as a file: `LARPSNAP`, then for each region its address, its length and its bytes.
pub fn snapshot_bytes(regions: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"LARPSNAP".to_vec();
    for (at, bytes) in regions {
        out.extend_from_slice(&(*at as u64).to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

/// A hash of the text found in a state's description: changes with the page, not with pointers.
pub fn fingerprint(description: &str) -> usize {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for found in description.split("String(").skip(1) {
        found.split(['\n', '|']).next().unwrap_or("").hash(&mut h);
    }
    h.finish() as usize
}

/// Whether `v` looks like a heap or image address of a 64-bit process.
fn plausible(v: usize) -> bool {
    (0x1_0000..0x7FFF_FFFF_FFFF).contains(&v) && v % 4 == 0
}

#[cfg(windows)]
pub use hooks::{import, install, is_040, open_menu, quick_hold, rc25_look};

#[cfg(windows)]
mod hooks {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    /// The last state's text, as a hash, and how many states were written.
    static LAST: AtomicUsize = AtomicUsize::new(0);
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    type Painter = unsafe extern "system" fn(usize, usize, usize, usize, usize, usize) -> usize;

    /// `len` bytes at `at`, read through the kernel: `None` where not all are readable.
    fn read(at: usize, len: usize) -> Option<Vec<u8>> {
        use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        // Nothing read is near this large (the canvas is 15 MB at 2560x1440): a length misread.
        if len > 1 << 26 {
            return None;
        }
        let mut out = vec![0u8; len];
        let mut done = 0usize;
        // SAFETY: into our vector of that length; the kernel checks the source.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), len, &mut done) };
        (ok != 0 && done == len).then_some(out)
    }

    /// Whether the page is drawn with rc25's look.
    static CLASSIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Whether Homestead 0.4.0 is loaded with rc25's look (its page is not rc25's own).
    pub fn rc25_look() -> bool {
        CLASSIC.load(Ordering::Relaxed)
    }

    /// Whether the Homestead loaded is 0.4.0 and its painter is ours (its menu is the runner's
    /// business: another Homestead's is `mods::homestead`'s).
    pub fn is_040() -> bool {
        ORIGINAL.load(Ordering::Relaxed) != 0
    }

    /// The painter of the 0.4.0 Homestead at `base` hooked: its page shown with rc25's look, and
    /// recorded while drawing is.
    ///
    /// # Safety
    /// `base` is the loaded Homestead's base, before its threads draw.
    pub unsafe fn install(base: usize, mods: Option<&std::path::Path>) {
        let classic = !mods.is_some_and(|m| m.join("larp-homestead-040-look").exists());
        if let Some(m) = mods {
            crate::mods::classic::paint::logo_at(m.join("larp-homestead-logo.png"));
            crate::mods::classic::homes_from(&m.join("Homestead").join("listings.tsv"));
            crate::mods::classic::moorings_from(&m.join("Homestead").join("moorings.tsv"));
            crate::mods::classic::paint::cars_at(m.join("homestead-cars"));
        }
        if !classic && !super::super::record::on() {
            return;
        }
        let target = base + PAINTER;
        if read(target, PROLOGUE.len()).as_deref() != Some(&PROLOGUE[..]) {
            return;
        }
        // 0.4.0 only: another Homestead's page is its own.
        CLASSIC.store(classic, Ordering::Relaxed);
        // SAFETY: the 0.4.0 painter's first instructions, five bytes of pushes, which no branch targets.
        match unsafe { larp_loader::detour(target, &PROLOGUE, &[], painter as *const () as usize, &ORIGINAL) } {
            Ok(()) => tracing::info!(classic, recorded = super::super::record::on(), "homestead 0.4.0: its painter hooked (rc25's look where classic)"),
            Err(e) => tracing::warn!(%e, "homestead 0.4.0: its painter could not be hooked"),
        }
        if classic {
            PADS_AT.store(base + GAME_PADS, Ordering::Relaxed);
            FLAGS_AT.store(base + FLAGS, Ordering::Relaxed);
            // Its load tip ("H to open Homestead"): built as with Key prompts off.
            let at = base + TIP;
            if read(at, PROLOGUE.len()).as_deref() == Some(&PROLOGUE[..]) {
                // SAFETY: the tip's first instructions, five bytes of pushes (as the painter's), which no branch targets.
                match unsafe { larp_loader::detour(at, &PROLOGUE, &[], tip as *const () as usize, &TIP_ORIGINAL) } {
                    Ok(()) => tracing::info!("homestead 0.4.0: its load tip is not shown (the pause menu's row opens it)"),
                    Err(e) => tracing::warn!(%e, "homestead 0.4.0: its load tip could not be hooked"),
                }
            }
            // The pause menu's Homestead row opens its menu (`classic::live::open`), which 0.4.0
            // does only where it takes the game as not paused (`invoke`).
            let at = base + INVOKE;
            BASE.store(base, Ordering::Relaxed);
            let found = HOLD_WAITS.iter().all(|(at, own)| read(base + at, 2).as_deref() == Some(&own[..]));
            HOLD_FOUND.store(found, Ordering::Relaxed);
            // LEA RCX,[rip+d] is 48 8D 0D d (7 bytes); LOCK CMPXCHG [rip+d],CL is F0 0F B0 0D d (8).
            let state = read(base + STATE_LEA, 3).as_deref() == Some(&[0x48, 0x8D, 0x0D][..]) && rip_target(base + STATE_LEA, 3, 7) == Some(base + STATE);
            let lock = read(base + LOCK_CMPXCHG, 4).as_deref() == Some(&[0xF0, 0x0F, 0xB0, 0x0D][..]) && rip_target(base + LOCK_CMPXCHG, 4, 8) == Some(base + STATE_LOCK);
            STATE_FOUND.store(state && lock, Ordering::Relaxed);
            if state && lock {
                tracing::info!("homestead 0.4.0: the pause menu's row opens its menu as its own shortcut does (no buttons)");
            } else {
                tracing::warn!(state, lock, "homestead 0.4.0: its state is not where expected; the pause menu's row opens its menu with both sticks");
            }
            if !found {
                tracing::warn!("homestead 0.4.0: its sticks shortcut is not as expected; the pause menu's row opens it after its 650 ms hold");
            }
            if read(at, INVOKE_PROLOGUE.len()).as_deref() == Some(&INVOKE_PROLOGUE[..]) {
                // SAFETY: the 0.4.0 native invoker's first instructions, six bytes of pushes, which no branch targets.
                match unsafe { larp_loader::detour(at, &INVOKE_PROLOGUE, &[], invoke as *const () as usize, &INVOKE_ORIGINAL) } {
                    Ok(()) => larp_hle::pausemenu::set_homestead(crate::mods::classic::live::open),
                    Err(e) => tracing::warn!(%e, "homestead 0.4.0: its native invoker could not be hooked; no pause menu row"),
                }
            }
            // The cars' photos it reads from the game, kept for the Vehicles grid (`photos`).
            let at = base + PHOTOS;
            if read(at, PROLOGUE.len()).as_deref() == Some(&PROLOGUE[..]) {
                // SAFETY: the photo request's first instructions, five bytes of pushes (as the painter's), which no branch targets.
                match unsafe { larp_loader::detour(at, &PROLOGUE, &[], photos as *const () as usize, &PHOTOS_ORIGINAL) } {
                    Ok(()) => tracing::info!("homestead 0.4.0: the cars' photos it reads are kept for the Vehicles grid"),
                    Err(e) => tracing::warn!(%e, "homestead 0.4.0: its photo request could not be hooked; the grid draws its own cars"),
                }
            }
            // SAFETY: the loaded Homestead's own import table.
            if unsafe { import(base, b"kernel32.dll", b"ReadProcessMemory", read_memory as *const () as usize, &REAL_READ) } {
                tracing::info!("homestead 0.4.0: its read of the game's pad is ours (none while its menu is up)");
            }
            // SAFETY: the loaded Homestead's own import table.
            if !unsafe { import(base, b"user32.dll", b"UpdateLayeredWindowIndirect", update_window as *const () as usize, &REAL_UPDATE) } {
                tracing::warn!("homestead 0.4.0: its window updates could not be made whole; parts of a page may stay behind");
            }
            // SAFETY: the loaded Homestead's own import table.
            if unsafe { import(base, b"user32.dll", b"SetCursor", set_cursor as *const () as usize, &REAL_SET_CURSOR) } {
                tracing::info!("homestead 0.4.0: no cursor while its menu is up, and its window shown whole at once (no fade)");
            }
        }
    }

    /// 0.4.0's photo request (`FUN_180305c70`: out, keys, their count, and two more): the photos
    /// of `keys` it has, as a `Vec` (capacity, pointer, length) of `Arc<[u32]>` (pointer, pixel
    /// count), each 512 x 256 pixels it draws as GDI+'s 32-bit RGB (`FUN_18006d260`), in the keys'
    /// order where it has them all; the rest it reads meanwhile.
    const PHOTOS: usize = 0x30_5C70;
    static PHOTOS_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    type Photos = unsafe extern "system" fn(usize, usize, usize, usize, usize) -> usize;
    /// The cars' records its Vehicles page (`FUN_18021fc60`) asks for their photos from: 0x70
    /// bytes each, the photo's key at +0x60 and the car's name a `String` among the rest. Its
    /// `out` is `RBP + 0x590` of that frame and the records' pointer is at `RBP + 0x238`
    /// (0x180220aae), so 0x358 below `out`; their keys are checked before they are believed.
    const RECORD: usize = 0x70;
    const KEY_IN_RECORD: usize = 0x60;
    const RECORDS_BELOW_OUT: usize = 0x358;
    /// How far up the stack the records' pointer is looked for, a page at a time, where they are
    /// not where the Vehicles page keeps them.
    const STACK_LOOKED: usize = 0x4000;
    /// Calls told in the log (the first few, to check what 0.4.0 hands out).
    static CALLS_SAID: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn photos(out: usize, keys: usize, count: usize, d: usize, e: usize) -> usize {
        // SAFETY: the request as it was, with its own arguments.
        let original: Photos = unsafe { std::mem::transmute(PHOTOS_ORIGINAL.load(Ordering::Relaxed)) };
        let r = unsafe { original(out, keys, count, d, e) };
        let here = 0usize;
        keep_photos(out, keys, count, std::ptr::addr_of!(here) as usize);
        r
    }

    /// The u64 at `at`, read through the kernel.
    fn word(at: usize) -> Option<usize> {
        read(at, 8).map(|b| usize::from_le_bytes(b.try_into().unwrap_or([0; 8])))
    }

    /// The photos handed out for `keys` kept, and, where the cars' records are on the stack above
    /// `sp`, each key's car's names.
    fn keep_photos(out: usize, keys: usize, count: usize, sp: usize) {
        use crate::mods::classic::photos;
        if count == 0 || count > 512 || !plausible(keys) {
            return;
        }
        let Some(keys) = read(keys, count * 8).map(|b| b.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap_or([0; 8]))).collect::<Vec<_>>()) else { return };
        let (Some(ptr), Some(len)) = (word(out + 8), word(out + 16)) else { return };
        let said = CALLS_SAID.fetch_add(1, Ordering::Relaxed) < 6;
        if said {
            let first = (plausible(ptr) && len > 0).then(|| (word(ptr), word(ptr + 8)));
            tracing::info!(count, len, keys = ?keys.iter().take(4).map(|k| format!("{k:#x}")).collect::<Vec<_>>(), first = ?first, "homestead 0.4.0: its photos asked for");
        }
        // Each photo in the keys' order, as an `Arc` of its pixels (two counts, then the picture)
        // and its pixel count.
        let mut kept = 0;
        if len == count && plausible(ptr) {
            for (i, key) in keys.iter().enumerate() {
                if photos::has(*key) {
                    continue;
                }
                let Some(arc) = word(ptr + i * 16).filter(|a| plausible(*a)) else { continue };
                let pixels = word(ptr + i * 16 + 8);
                if !word(arc).is_some_and(|strong| (1..1 << 20).contains(&strong)) || pixels != Some(photos::WIDTH * photos::HEIGHT) {
                    continue;
                }
                if let Some(px) = read(arc + 16, photos::WIDTH * photos::HEIGHT * 4) {
                    photos::put(*key, px.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect());
                    kept += 1;
                }
            }
        }
        // The records: where the Vehicles page keeps them, else a pointer above us on the stack.
        let theirs = |at: usize| plausible(at) && (0..count.min(3)).all(|i| word(at + i * RECORD + KEY_IN_RECORD) == Some(keys[i] as usize));
        let records = word(out.wrapping_sub(RECORDS_BELOW_OUT)).filter(|&at| theirs(at)).or_else(|| {
            (0..STACK_LOOKED / 0x1000).map_while(|page| read(sp + page * 0x1000, 0x1000)).flatten().collect::<Vec<u8>>().chunks_exact(8).map(|c| usize::from_le_bytes(c.try_into().unwrap_or([0; 8]))).find(|&at| theirs(at))
        });
        let Some(records) = records else {
            if said {
                tracing::info!(kept, "homestead 0.4.0: its photos' cars not found");
            }
            return;
        };
        let Some(all) = read(records, count * RECORD) else {
            if said {
                tracing::info!(kept, "homestead 0.4.0: its photos' cars not read");
            }
            return;
        };
        let mut names = Vec::new();
        for (i, rec) in all.chunks_exact(RECORD).enumerate() {
            let w = |o: usize| usize::from_le_bytes(rec[o..o + 8].try_into().unwrap_or([0; 8]));
            let key = keys[i];
            if w(KEY_IN_RECORD) as u64 != key {
                continue;
            }
            // Its texts: each a `String` (capacity, pointer, length) somewhere in the record.
            for o in (0..=RECORD - 24).step_by(8) {
                let (cap, p, l) = (w(o), w(o + 8), w(o + 16));
                if (1..=96).contains(&l) && cap >= l && cap < 1 << 20 && plausible(p) {
                    if let Some(t) = read(p, l).and_then(|b| String::from_utf8(b).ok()).filter(|t| t.chars().all(|c| !c.is_control())) {
                        photos::name(key, &t);
                        names.push(t);
                    }
                }
            }
        }
        if said {
            tracing::info!(kept, names = ?names, "homestead 0.4.0: its photos' cars named");
        }
    }

    /// 0.4.0's state (`DAT_1822b5ec8`, what its tick `FUN_180344e70` is given) and the lock its
    /// tick takes around it (`FUN_1803625d0`: a byte, 0 free, 1 held, 2 held with waiters).
    const STATE: usize = 0x22B_5EC8;
    const STATE_LOCK: usize = 0x22B_5EC0;
    /// Its events, a `Vec` (capacity, pointer, length) of 24 bytes each, its tick takes in turn:
    /// the first byte of one says what it is, and 0x11 opens the menu (what its sticks shortcut
    /// pushes once both are held, at 0x180345f1b).
    const EVENTS: usize = 0x8C8;
    const EVENT: usize = 24;
    const OPEN_EVENT: u8 = 0x11;
    /// What its tick checks of the state (`[state + 0x18]`, 2: its menu is up).
    const MENU_STATE: usize = 0x18;
    /// Where its tick's caller takes the state (`LEA RCX, [rip + ...]` at 0x180362643) and its
    /// lock (`CMPXCHG [rip + ...]` at 0x1803625e7): both checked to be `STATE` and `STATE_LOCK`.
    const STATE_LEA: usize = 0x36_2643;
    const LOCK_CMPXCHG: usize = 0x36_25E7;
    /// Whether 0.4.0's state and lock were found as expected (`open_menu`).
    static STATE_FOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The address an instruction at `at`, `len` long, with a 32-bit displacement at `disp`,
    /// points at (`rip` relative).
    fn rip_target(at: usize, disp: usize, len: usize) -> Option<usize> {
        let d = read(at + disp, 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))?;
        Some((at + len).wrapping_add_signed(d as isize))
    }

    /// 0.4.0's menu opened as its own shortcut opens it: its "open" event put on its events, under
    /// its lock. False where that could not be done now (its lock busy for long, its events full,
    /// or its menu up already); the caller tries again on a later frame.
    pub fn open_menu() -> bool {
        use std::sync::atomic::AtomicU8;
        let base = BASE.load(Ordering::Relaxed);
        if base == 0 || !STATE_FOUND.load(Ordering::Relaxed) {
            return false;
        }
        let state = base + STATE;
        // SAFETY: 0.4.0's lock byte, a static of the loaded dll, used atomically as its own code does.
        let lock = unsafe { &*((base + STATE_LOCK) as *const AtomicU8) };
        let mut taken = false;
        for _ in 0..2000 {
            if lock.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                taken = true;
                break;
            }
            std::thread::yield_now();
        }
        if !taken {
            return false;
        }
        let pushed = (|| {
            if word(state + MENU_STATE).map(|w| w as u32) == Some(2) {
                return false;
            }
            let (Some(cap), Some(ptr), Some(len)) = (word(state + EVENTS), word(state + EVENTS + 8), word(state + EVENTS + 16)) else { return false };
            if len >= cap || len > 1 << 16 || !plausible(ptr) {
                return false;
            }
            // SAFETY: a free element of its events' buffer (len < capacity) and its length,
            // written under its lock as its tick writes them.
            unsafe {
                ((ptr + len * EVENT) as *mut u8).write(OPEN_EVENT);
                ((state + EVENTS + 16) as *mut usize).write(len + 1);
            }
            true
        })();
        if lock.swap(0, Ordering::Release) == 2 {
            use windows_sys::Win32::System::Threading::WakeByAddressSingle;
            // SAFETY: the lock's address, as its own unlock wakes a waiter.
            unsafe { WakeByAddressSingle((base + STATE_LOCK) as *const _) };
        }
        pushed
    }

    /// Where 0.4.0's sticks shortcut (`FUN_180344e70`) waits for both to be held 650 ms (the hold's
    /// start at +0xA30 of its state, its elapsed time compared with 650,000,000 ns): the `JC` that
    /// skips the opening while the hold is shorter, at its two checks, with its own bytes.
    const HOLD_WAITS: [(usize, [u8; 2]); 2] = [(0x34_6403, [0x72, 0x0B]), (0x34_5CE5, [0x72, 0x07])];
    /// Whether the hold's wait is skipped now (`quick_hold`).
    static QUICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// Whether 0.4.0's sticks shortcut was found as expected (its bytes checked at install).
    static HOLD_FOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The pause menu's row is opening 0.4.0's menu (`on`), or not: while it is, 0.4.0 opens it on
    /// the first tick both sticks are held instead of after 650 ms. A hold of the player's own
    /// (Focus, off the pause menu) keeps its wait.
    pub fn quick_hold(on: bool) {
        use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let base = BASE.load(Ordering::Relaxed);
        if base == 0 || !HOLD_FOUND.load(Ordering::Relaxed) || QUICK.swap(on, Ordering::AcqRel) == on {
            return;
        }
        for (at, own) in HOLD_WAITS {
            let at = base + at;
            let bytes = if on { [0x90, 0x90] } else { own };
            let mut old = 0;
            // SAFETY: two bytes of 0.4.0's code, checked at install; each write is one aligned-enough
            // store within a cache line, so its tick sees either the old branch or the new one.
            unsafe {
                if VirtualProtect(at as *const _, 2, PAGE_EXECUTE_READWRITE, &mut old) != 0 {
                    (at as *mut [u8; 2]).write_volatile(bytes);
                    VirtualProtect(at as *const _, 2, old, &mut old);
                    FlushInstructionCache(GetCurrentProcess(), at as *const _, 2);
                }
            }
        }
    }

    /// 0.4.0's native invoker (`FUN_180309540`: result, hash, arguments, their count, answer, its
    /// length in 8-byte words): its result is -1 when it answered.
    const INVOKE: usize = 0x30_9540;
    const INVOKE_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
    /// The natives of 0.4.0's "cutscene, load or pause" check (`FUN_1801c09f0`): while the pause
    /// menu's row opens its menu, each answers no.
    const NOT_NOW: [u64; 3] = [0x5729_0336_25ED_A6F2, 0x91C7_DC42_8878_E14F, 0x720E_1FEE_B8C2_F549];
    /// The game-state natives its menu's opening asks (`FUN_1801c09f0`, `FUN_1801bfae0`,
    /// `FUN_1801c04a0`): each answer is logged when it changes.
    const WATCHED: [u64; 8] = [
        0x5729_0336_25ED_A6F2,
        0x91C7_DC42_8878_E14F,
        0x720E_1FEE_B8C2_F549,
        0xFDF9_2E7C_584E_ED5A,
        0xAD68_86E2_12DF_34E0,
        0x6F9A_64F3_8E2B_40A7,
        0x0430_B50D_C806_5BD9,
        0x9355_1A73_4004_CA67,
    ];
    /// The last answer logged for each of `WATCHED` (u64::MAX: none yet).
    static ANSWERS: [AtomicUsize; 8] = [const { AtomicUsize::new(usize::MAX) }; 8];
    static INVOKE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    /// The loaded 0.4.0's base.
    static BASE: AtomicUsize = AtomicUsize::new(0);
    /// The game's "in any vehicle" native, as 0.4.0's on-foot check (`FUN_1801c01f0`) asks it.
    const IN_VEHICLE: u64 = 0x7736_AFC7_CCE8_2124;
    /// Where the menu's own on-foot check returns to in its tick (`FUN_18034c250`, after its call
    /// of `FUN_1801c01f0`): in a vehicle the menu does not open there, or closes ("play
    /// interrupted"). Its warps ask through `FUN_1800f1d50` instead and are not answered.
    const MENU_ON_FOOT: usize = 0x34_D58D;
    /// Whether the menu's on-foot answer was given this run (said once).
    static ON_FOOT_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Whether this native call was made by the menu's own on-foot check: its return into the
    /// menu's tick is on the stack within a few frames.
    fn asked_by_menu() -> bool {
        use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
        let base = BASE.load(Ordering::Relaxed);
        if base == 0 {
            return false;
        }
        let mut frames = [std::ptr::null_mut(); 8];
        // SAFETY: into our array of that many frames.
        let n = unsafe { RtlCaptureStackBackTrace(0, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
        frames[..n.min(frames.len())].iter().any(|&f| f as usize == base + MENU_ON_FOOT)
    }
    /// 0.4.0's settings flags (`DAT_1822b201c`, a u32 in its data, under its settings' lock).
    /// Bit 0x20 is its Key prompts setting turned off: the HUD tip ("H to open Homestead", "Hold LS
    /// + RS to open Homestead", `FUN_180168550`, `TIP`) returns at once while it is set. The bit is
    /// set only while the tip is built (`tip`): kept set, it went into the settings 0.4.0 compares
    /// with its file, and it refused every later save ("Settings changed on disk").
    const FLAGS: usize = 0x22B_201C;
    const NO_KEY_PROMPTS: u32 = 0x20;
    static FLAGS_AT: AtomicUsize = AtomicUsize::new(0);
    /// 0.4.0's load tip (`FUN_180168550`, no arguments of its own).
    const TIP: usize = 0x16_8550;
    static TIP_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    type Tip = unsafe extern "system" fn(usize, usize, usize, usize) -> usize;

    /// 0.4.0's load tip, built with its Key prompts off: none is shown. The bit is as it was after.
    unsafe extern "system" fn tip(a: usize, b: usize, c: usize, d: usize) -> usize {
        let at = FLAGS_AT.load(Ordering::Relaxed);
        // SAFETY: a 4-byte-aligned u32 in the loaded 0.4.0's data, which lives as long as the game.
        let flags = (at != 0).then(|| unsafe { &*(at as *const std::sync::atomic::AtomicU32) });
        let had = flags.is_none_or(|f| f.fetch_or(NO_KEY_PROMPTS, Ordering::AcqRel) & NO_KEY_PROMPTS != 0);
        // SAFETY: the tip as it was, with whatever its caller passed.
        let original: Tip = unsafe { std::mem::transmute(TIP_ORIGINAL.load(Ordering::Relaxed)) };
        let r = unsafe { original(a, b, c, d) };
        if !had && let Some(f) = flags {
            f.fetch_and(!NO_KEY_PROMPTS, Ordering::AcqRel);
        }
        r
    }
    type Invoke = unsafe extern "system" fn(*mut i64, u64, usize, usize, *mut u8, usize) -> *mut i64;

    /// 0.4.0's natives: while the pause menu's row has its menu open (`classic::live::from_pause`),
    /// the game is not paused to it, and the menu's own check takes the character as on foot (a
    /// vehicle too), so it opens the menu and keeps it.
    unsafe extern "system" fn invoke(result: *mut i64, hash: u64, args: usize, count: usize, out: *mut u8, words: usize) -> *mut i64 {
        if (NOT_NOW.contains(&hash) || hash == IN_VEHICLE)
            && !result.is_null()
            && !out.is_null()
            && (1..=32).contains(&words)
            && crate::mods::classic::live::from_pause()
            // The stack is walked only for this native, and only while the row's menu is open.
            && (hash != IN_VEHICLE || asked_by_menu())
        {
            if hash == IN_VEHICLE && !ON_FOOT_SAID.swap(true, Ordering::Relaxed) {
                tracing::info!("homestead 0.4.0: its menu opens in a vehicle from the pause menu's row (its warps still ask on foot)");
            }
            // SAFETY: the caller's answer, `words` words, and its result.
            unsafe {
                out.write_bytes(0, words * 8);
                result.write(-1);
            }
            return result;
        }
        // SAFETY: the invoker as it was, with its own arguments.
        let original: Invoke = unsafe { std::mem::transmute(INVOKE_ORIGINAL.load(Ordering::Relaxed)) };
        let r = unsafe { original(result, hash, args, count, out, words) };
        if let Some(i) = WATCHED.iter().position(|&h| h == hash)
            && !result.is_null()
            && !out.is_null()
            && words >= 1
        {
            // SAFETY: the caller's result and answer, just written.
            let (ok, answer) = unsafe { (result.read() == -1, (out as *const u64).read_unaligned() as usize) };
            let answer = if ok { answer } else { usize::MAX - 1 };
            if ANSWERS[i].swap(answer, Ordering::Relaxed) != answer {
                tracing::info!(native = %format!("{hash:016X}"), answer, from_pause = crate::mods::classic::live::from_pause(), "homestead 0.4.0: a game state its menu's opening asks changed");
            }
        }
        r
    }

    /// Where 0.4.0 keeps the address of the game's pads (`FUN_1803900e0` reads pad `n`'s 0x20 bytes
    /// at that address + n * 0x4B0 + 0x30, beside XInput, and ORs them in).
    const GAME_PADS: usize = 0x22B_7498;
    static PADS_AT: AtomicUsize = AtomicUsize::new(0);
    static REAL_READ: AtomicUsize = AtomicUsize::new(0);
    type ReadMemory = unsafe extern "system" fn(usize, usize, usize, usize, *mut usize) -> i32;

    /// 0.4.0's `ReadProcessMemory`: its read of the game's pads fails while its menu is up, so the
    /// menu has only XInput, which is rc25's pad then (`classic::pad`); the game's own pad would
    /// give it the D-pad and LB/RB as they are. While it is closed, both sticks pressed together
    /// are taken out of what it reads: the menu opens from the pause menu's row, and L3+R3 stays
    /// the game's (Focus).
    unsafe extern "system" fn read_memory(process: usize, at: usize, out: usize, len: usize, done: *mut usize) -> i32 {
        let pad = len == 0x20 && game_pad(at);
        if pad && crate::mods::classic::live::menu_up() {
            if !done.is_null() {
                // SAFETY: the caller's count.
                unsafe { done.write(0) };
            }
            return 0;
        }
        // SAFETY: kernel32's, with the caller's arguments.
        let real: ReadMemory = unsafe { std::mem::transmute(REAL_READ.load(Ordering::Relaxed)) };
        let ok = unsafe { real(process, at, out, len, done) };
        if pad && ok != 0 && out != 0 {
            // The pad's buttons, the first four bytes (`FUN_18004ca40`): the sticks are 0x200 and 0x400.
            let buttons = out as *mut u32;
            // SAFETY: the caller's buffer, 0x20 bytes just read into.
            unsafe {
                let b = buttons.read_unaligned();
                if b & GAME_STICKS == GAME_STICKS {
                    buttons.write_unaligned(b & !GAME_STICKS);
                }
            }
        }
        ok
    }

    static REAL_UPDATE: AtomicUsize = AtomicUsize::new(0);
    type UpdateWindow = unsafe extern "system" fn(usize, *const u8) -> i32;
    /// `UPDATELAYEREDWINDOWINFO::prcDirty`, the last field of the 0x50-byte struct.
    const DIRTY: usize = 0x48;
    const UPDATE_INFO_LEN: usize = 0x50;
    /// `UPDATELAYEREDWINDOWINFO::pblend`, its `BLENDFUNCTION` (op, flags, the window's opacity,
    /// alpha format).
    const BLEND: usize = 0x38;

    /// 0.4.0's `UpdateLayeredWindowIndirect`, always of the whole window: it passes only the part it
    /// changed in its own picture, and rc25's page changes elsewhere (a row lit, a list scrolled),
    /// which would stay as it was. With rc25's look its window is shown whole at once: 0.4.0 fades
    /// it in (and out) over about a second, the pause menu half seen through it meanwhile; one it
    /// hides (opacity 0) stays hidden.
    unsafe extern "system" fn update_window(window: usize, info: *const u8) -> i32 {
        // SAFETY: user32's, with the caller's window and a copy of its info.
        let real: UpdateWindow = unsafe { std::mem::transmute(REAL_UPDATE.load(Ordering::Relaxed)) };
        if info.is_null() || unsafe { info.cast::<u32>().read_unaligned() } as usize != UPDATE_INFO_LEN {
            return unsafe { real(window, info) };
        }
        let mut whole = [0u8; UPDATE_INFO_LEN];
        // SAFETY: the caller's info, `cbSize` bytes, as just read.
        unsafe { std::ptr::copy_nonoverlapping(info, whole.as_mut_ptr(), UPDATE_INFO_LEN) };
        whole[DIRTY..DIRTY + 8].fill(0);
        let mut blend: [u8; 4];
        let given = usize::from_le_bytes(whole[BLEND..BLEND + 8].try_into().unwrap_or([0; 8]));
        if given != 0 && CLASSIC.load(Ordering::Relaxed) {
            // SAFETY: the caller's `BLENDFUNCTION`, four bytes.
            blend = unsafe { (given as *const [u8; 4]).read_unaligned() };
            if blend[2] != 0 {
                blend[2] = 255;
                whole[BLEND..BLEND + 8].copy_from_slice(&(blend.as_ptr() as usize).to_le_bytes());
            }
        }
        // SAFETY: our copy, laid out as the caller's (its blend ours, alive to the call's end).
        unsafe { real(window, whole.as_ptr()) }
    }

    static REAL_SET_CURSOR: AtomicUsize = AtomicUsize::new(0);
    type SetCursor = unsafe extern "system" fn(usize) -> usize;

    /// 0.4.0's `SetCursor`: it shows the arrow whenever its window comes up (the game hides it). With
    /// rc25's look its menu is the pad's, so there is no cursor while it is up; its editors, which
    /// the mouse works, keep theirs.
    unsafe extern "system" fn set_cursor(cursor: usize) -> usize {
        // SAFETY: user32's.
        let real: SetCursor = unsafe { std::mem::transmute(REAL_SET_CURSOR.load(Ordering::Relaxed)) };
        let hidden = CLASSIC.load(Ordering::Relaxed) && crate::mods::classic::live::menu_up_or_coming();
        unsafe { real(if hidden { 0 } else { cursor }) }
    }

    /// Both sticks' buttons in the game's pad as 0.4.0 reads it.
    const GAME_STICKS: u32 = 0x200 | 0x400;

    /// Whether `at` is one of the game's pads as 0.4.0 reads them.
    fn game_pad(at: usize) -> bool {
        let pads = PADS_AT.load(Ordering::Relaxed);
        if pads == 0 {
            return false;
        }
        // SAFETY: a static of the loaded 0.4.0, eight bytes.
        let table = unsafe { (pads as *const usize).read_volatile() };
        let off = at.wrapping_sub(table).wrapping_sub(0x30);
        table != 0 && off < 4 * 0x4B0 && off % 0x4B0 == 0
    }

    /// The import of `symbol` from `dll` by the module at `base` pointed at `ours`, the real one kept
    /// in `real`. Whether there was one.
    ///
    /// # Safety
    /// `base` is a loaded module's base.
    pub unsafe fn import(base: usize, dll: &[u8], symbol: &[u8], ours: usize, real: &AtomicUsize) -> bool {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        let read32 = |at: usize| unsafe { (at as *const u32).read_unaligned() } as usize;
        let optional = base + read32(base + 0x3C) + 4 + 20;
        // SAFETY: the module's headers.
        if unsafe { (optional as *const u16).read_unaligned() } != 0x20B {
            return false;
        }
        let imports = read32(optional + 112 + 8);
        if imports == 0 {
            return false;
        }
        let mut found = false;
        let mut desc = base + imports;
        loop {
            let (names, name, slots) = (read32(desc), read32(desc + 12), read32(desc + 16));
            if name == 0 || slots == 0 {
                break;
            }
            // SAFETY: the descriptor's name, a C string in the module.
            let this = unsafe { std::ffi::CStr::from_ptr((base + name) as *const std::ffi::c_char) };
            if this.to_bytes().eq_ignore_ascii_case(dll) {
                let names = if names != 0 { names } else { slots };
                for i in 0.. {
                    // SAFETY: the module's import names, ended by zero.
                    let entry = unsafe { ((base + names + i * 8) as *const u64).read_unaligned() };
                    if entry == 0 {
                        break;
                    }
                    if entry & 1 << 63 != 0 {
                        continue;
                    }
                    // SAFETY: a hint/name entry of the module.
                    let s = unsafe { std::ffi::CStr::from_ptr((base + entry as usize + 2) as *const std::ffi::c_char) };
                    if s.to_bytes() != symbol {
                        continue;
                    }
                    let slot = (base + slots + i * 8) as *mut usize;
                    let mut old = 0;
                    // SAFETY: the module's own import slot, made writable for the one write.
                    unsafe {
                        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
                            continue;
                        }
                        if slot.read() != ours {
                            real.store(slot.read(), Ordering::Relaxed);
                        }
                        slot.write(ours);
                        VirtualProtect(slot.cast(), 8, old, &mut old);
                    }
                    found = true;
                }
            }
            desc += 20;
        }
        found
    }

    unsafe extern "system" fn painter(a: usize, b: usize, state: usize, d: usize, e: usize, f: usize) -> usize {
        let mut wrote = None;
        if super::super::record::on() && COUNT.load(Ordering::Relaxed) < MOST
            && let (Some(bytes), Some(dir)) = (read(state, STATE_LEN), super::super::record::dir())
        {
            let full = describe(&bytes, &read, 3);
            let h = fingerprint(&full);
            if LAST.swap(h, Ordering::Relaxed) != h {
                let n = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_millis());
                let pictures = super::super::record::written();
                let text = format!("# state @ {state:#x}, size {d} x {e}, {ms} ms, after picture {pictures:04}\n{full}");
                let _ = std::fs::write(dir.join(format!("state-{n:04}.txt")), text);
                let _ = std::fs::write(dir.join(format!("state-{n:04}.bin")), snapshot_bytes(&snapshot(state, STATE_LEN, &read, 3)));
                wrote = Some((n, dir));
            }
        }
        // SAFETY: the painter as it was, with its own arguments.
        let original: Painter = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Relaxed)) };
        let r = unsafe { original(a, b, state, d, e, f) };
        // What it gave back (first argument) and the bitmap it was given (second), with which of
        // their pointers lead to a whole picture of the window's size.
        if let Some((n, dir)) = wrote {
            let heights = [e, 1440, 1080, 2160];
            let mut text = format!("# painter returned {r:#x}; out @ {a:#x}, given @ {b:#x}, sixth @ {f:#x}\n");
            for (name, at) in [("out", a), ("given", b), ("sixth", f)] {
                let Some(bytes) = read(at, 0x100) else { continue };
                text.push_str(&format!("## {name}\n{}", describe(&bytes, &read, 1)));
                for i in (0..bytes.len()).step_by(8) {
                    let v = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap()) as usize;
                    if !plausible(v) {
                        continue;
                    }
                    for h in heights.iter().copied().filter(|h| (1..10000).contains(h)) {
                        if read(v + d * h * 4 - 4, 4).is_some() && read(v, 4).is_some() {
                            text.push_str(&format!("{name} +{i:03x} -> {v:#x}: {d} x {h} x 4 bytes readable\n"));
                            break;
                        }
                    }
                }
            }
            let _ = std::fs::write(dir.join(format!("state-{n:04}.out.txt")), text);
        }
        if CLASSIC.load(Ordering::Relaxed) {
            // A fault of ours leaves 0.4.0's own picture rather than ending the game.
            let _ = std::panic::catch_unwind(|| classic(b, state));
        }
        r
    }

    /// The canvas at `canvas` drawn over with rc25's look of the page at `state`.
    fn classic(canvas: usize, state: usize) {
        let q = |at: usize| read(at, 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
        let (Some(cap), Some(ptr), Some(len), Some(width)) = (q(canvas), q(canvas + 8), q(canvas + 0x10), read(canvas + 0x28, 4)) else { return };
        let width = u32::from_le_bytes(width.try_into().unwrap()) as usize;
        if width == 0 || len > cap || len % width != 0 || len > 16384 * 16384 || read(ptr + len * 4 - 4, 4).is_none() {
            return;
        }
        let height = len / width;
        let page = crate::mods::classic::page(&read, state);
        let page = (!(page.title.is_empty() && page.chosen.is_empty())).then_some(page);
        // SAFETY: the canvas's own pixels, `len` of them, checked readable above; 0.4.0's window
        // thread, which drew them and shows them next.
        unsafe { crate::mods::classic::live::over_canvas(page, ptr as *mut u32, len, width, height) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_in_the_state_is_read_out() {
        let text = b"Properties".to_vec();
        let ptr = 0x10_0000usize;
        let mut bytes = Vec::new();
        for v in [10usize, ptr, 10, 0] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let read = |at: usize, len: usize| (at == ptr).then(|| text[..len.min(text.len())].to_vec());
        let out = describe(&bytes, &read, 1);
        assert!(out.lines().next().unwrap().contains("String(10) \"Properties\""), "{out}");
    }

    #[test]
    fn a_snapshot_follows_a_vec_to_its_elements_once() {
        let state = 0x10_0000usize;
        let buf = 0x20_0000usize;
        let mut s = Vec::new();
        for v in [2usize, buf, 2, buf] {
            s.extend_from_slice(&v.to_le_bytes());
        }
        let read = move |at: usize, len: usize| match at {
            a if a == state => Some(s[..len.min(32)].to_vec()),
            a if a == buf && len <= 0x100 => Some(vec![7u8; len]),
            _ => None,
        };
        let regions = snapshot(state, 32, &read, 2);
        assert_eq!(regions.len(), 2, "{:?}", regions.iter().map(|r| (r.0, r.1.len())).collect::<Vec<_>>());
        assert_eq!(regions[1].0, buf);
        assert_eq!(regions[1].1.len(), 0x100);
        let file = snapshot_bytes(&regions);
        assert_eq!(&file[..8], b"LARPSNAP");
        assert_eq!(file.len(), 8 + 16 + 32 + 16 + 0x100);
    }

    #[test]
    fn the_fingerprint_follows_the_text_not_the_pointers() {
        let a = "+018 000000000000000a String(10) \"Properties\"\n+020 0000015400000000 -> \n";
        let b = "+018 000000000000000a String(10) \"Properties\"\n+020 0000099900000000 -> \n";
        let c = "+018 0000000000000008 String(8) \"Settings\"\n+020 0000015400000000 -> \n";
        assert_eq!(fingerprint(a), fingerprint(b));
        assert_ne!(fingerprint(a), fingerprint(c));
    }
}
