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
    let mut todo = vec![(at, len, depth)];
    while let Some((at, len, depth)) = todo.pop() {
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
                    todo.push((v, want, depth - 1));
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
pub use hooks::install;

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
        let mut out = vec![0u8; len];
        let mut done = 0usize;
        // SAFETY: into our vector of that length; the kernel checks the source.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), len, &mut done) };
        (ok != 0 && done == len).then_some(out)
    }

    /// Whether the page is drawn with rc25's look.
    static CLASSIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The painter of the 0.4.0 Homestead at `base` hooked: its page shown with rc25's look, and
    /// recorded while drawing is.
    ///
    /// # Safety
    /// `base` is the loaded Homestead's base, before its threads draw.
    pub unsafe fn install(base: usize, mods: Option<&std::path::Path>) {
        let classic = !mods.is_some_and(|m| m.join("larp-homestead-040-look").exists());
        CLASSIC.store(classic, Ordering::Relaxed);
        if !classic && !super::super::record::on() {
            return;
        }
        let target = base + PAINTER;
        if read(target, PROLOGUE.len()).as_deref() != Some(&PROLOGUE[..]) {
            return;
        }
        // SAFETY: the 0.4.0 painter's first instructions, five bytes of pushes, which no branch targets.
        match unsafe { larp_loader::detour(target, &PROLOGUE, &[], painter as *const () as usize, &ORIGINAL) } {
            Ok(()) => tracing::info!(classic, recorded = super::super::record::on(), "homestead 0.4.0: its painter hooked (rc25's look where classic)"),
            Err(e) => tracing::warn!(%e, "homestead 0.4.0: its painter could not be hooked"),
        }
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
            classic(b, state);
        }
        r
    }

    thread_local! {
        /// Pictures loaded, the last good page and the picture drawn of it (with its size).
        static DRAWN: std::cell::RefCell<(crate::mods::classic::paint::Pictures, Option<crate::mods::classic::Page>, Vec<u32>, usize, usize)> =
            std::cell::RefCell::new(Default::default());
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
        DRAWN.with(|d| {
            let mut d = d.borrow_mut();
            let (pictures, last, picture, w, h) = &mut *d;
            let page = if page.title.is_empty() && page.chosen.is_empty() { last.clone() } else { Some(page) };
            let Some(page) = page else { return };
            if last.as_ref() != Some(&page) || *w != width || *h != height || picture.len() != len {
                picture.resize(len, 0);
                if !crate::mods::classic::paint::draw(&page, picture, width, height, pictures) {
                    return;
                }
                (*w, *h) = (width, height);
                *last = Some(page);
            }
            // SAFETY: the canvas's own pixels, `len` of them, checked readable above; 0.4.0's window
            // thread, which drew them and shows them next.
            unsafe { std::ptr::copy_nonoverlapping(picture.as_ptr(), ptr as *mut u32, len) };
        });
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
