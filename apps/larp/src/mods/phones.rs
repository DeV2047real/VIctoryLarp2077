//! [nvfix] The player's phones, each with its own model and pictures, changed while the game runs.
//!
//! - **The model.** The title makes the phone in a ped's hand through one function (title
//!   +0x4C221A0, behind the natives `_CREATE_MOBILE_PHONE_FOR_PED` and `…_WITH_PARAMS`), whose
//!   parameters carry the model's 64-bit hash at +0x10 (0: the ped's own phone). A script names
//!   the model for the player's ped ([`set_model`], Luau `vise.larp_phone_model`), and each phone
//!   the title makes for that ped from then on is of that model: the game's own screen is on it,
//!   as on the phone it would have made. Nothing is streamed in or out for it, so the phone can
//!   change at any time and the next one taken out is the new one.
//! - **The pictures.** Texture changes (`.dgtex`) in a folder named `phone-<id>` (or
//!   `phone-<id>+<id>+…`) are the pictures of those phones only ([`profile_of`]): they go in as
//!   textures of their own (`super::textures`), and while a phone is named ([`set_profile`], Luau
//!   `vise.larp_phone_profile`) the title's texture each stands for shows it instead
//!   (`larp_gpu::alternates`). Naming another phone, or none, gives the title's pictures back.
//! - **The colours.** A model file in a `phones\phone-<id>` folder of the mods ([`Bytes`]) is
//!   that phone's own bytes of the title's model of the same name, where it differs from the copy
//!   in the stream folders (the same layout, other vertex colours, say): while the phone is named,
//!   the runner writes those bytes over the title's in memory, and puts the title's back when
//!   another phone, or none, is named ([`tick`]). So one model is every colour of a phone, and
//!   the colour changes at once. A phone `<id>@<colour>` is phone `<id>` too ([`for_phone`]): its
//!   pictures are the phone's and its bytes the colour's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// The title's "make the phone for a ped" (1.0.2.1).
const CREATE: usize = 0x04C2_21A0;
/// Its first bytes: pushes of r15, r14, r13, r12, rsi, rdi, rbp, rbx, then `sub rsp, 0x158`.
const CREATE_ENTRY: [u8; 19] =
    [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x58, 0x01, 0x00, 0x00];
/// Where the model's hash is in the parameters.
const MODEL_AT: usize = 0x10;

type CreateFn = extern "C" fn(*const [u64; 2], *mut u8);

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The model named for the player's phone (0: the game's own).
static MODEL: AtomicU64 = AtomicU64::new(0);
/// The player's ped, as the script gave it.
static PED: Mutex<[u64; 2]> = Mutex::new([0; 2]);
static PROFILE: Mutex<Option<String>> = Mutex::new(None);
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The phones' own bytes of models, read at the start.
static MODELS: Mutex<Vec<Bytes>> = Mutex::new(Vec::new());
/// By model: where it is in memory now and the title's bytes there.
static LIVE: Mutex<Option<HashMap<String, Live>>> = Mutex::new(None);
static WAIT: Mutex<f64> = Mutex::new(0.0);

/// A resource's pointers into its graphics part: `0x6000_0000` + the offset there.
const GFX: u64 = 0x6000_0000;
/// Differences closer than this are one run.
const JOIN: usize = 64;

/// One run of a phone's own bytes: in the graphics data a pointer of the system part, at
/// `field`, points to (its place in the file `start`), `at` bytes on from there.
#[derive(Debug, Clone, PartialEq)]
struct Run {
    field: usize,
    at: usize,
    bytes: Vec<u8>,
}

/// One phone's own bytes of a title model, read from its file.
#[derive(Debug)]
struct Bytes {
    /// The phones they are for (`id+id+…`).
    phones: String,
    /// The model's file name (stem, lower case) and extension, as in the stream folders.
    stem: String,
    runs: Vec<Run>,
    /// Bytes of the system part the title's must have too: (offset, bytes).
    checks: Vec<(usize, Vec<u8>)>,
    path: PathBuf,
}

/// A title model's bytes in memory.
struct Live {
    root: usize,
    /// For each run of the phones' bytes, by `(field, at, len)`: the title's bytes there.
    title: HashMap<(usize, usize, usize), Vec<u8>>,
    shown: Option<String>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The phone a file is for: its nearest folder named `phone-<id>` (lower case), if any.
pub fn profile_of(path: &Path) -> Option<String> {
    path.ancestors()
        .filter_map(|p| p.file_name()?.to_str())
        .find_map(|n| n.get(..6).filter(|h| h.eq_ignore_ascii_case("phone-")).map(|_| n[6..].to_ascii_lowercase()))
        .filter(|id| !id.is_empty())
}

/// Whether the phones of a folder (`id+id+…`) include `id`: a phone `<id>@<colour>` is also
/// phone `<id>`.
pub fn for_phone(profile: &str, id: &str) -> bool {
    let phone = id.split('@').next().unwrap_or(id);
    profile.split('+').any(|p| p == id || p == phone)
}

/// The phone the player has now (None: the game's own), for its pictures.
pub fn set_profile(id: Option<&str>) {
    let id = id.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    let mut now = lock(&PROFILE);
    if *now == id {
        return;
    }
    tracing::info!(phone = id.as_deref().unwrap_or("none"), "phones: the player's phone");
    larp_hle::alternates::select(id.as_deref());
    if id.is_some() {
        super::textures::say_phone_mips();
    }
    *now = id;
}

/// A resource file's two parts, where it is plain (RSC8, not compressed).
fn parts(bytes: &[u8]) -> Result<(&[u8], &[u8]), &'static str> {
    let word = |o: usize| bytes.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or("short");
    if bytes.get(..4) != Some(b"RSC8".as_slice()) {
        return Err("not a resource (RSC8)");
    }
    let sys_len = (word(8)? & 0x7FFF_FFF0) as usize;
    let gfx_len = (word(12)? & 0xFFFF_FFF0) as usize;
    if bytes.len() != 16 + sys_len + gfx_len {
        return Err("a compressed or unknown resource layout");
    }
    Ok((&bytes[16..16 + sys_len], &bytes[16 + sys_len..]))
}

/// A phone's own bytes of a model (`ours`) where they differ from the stream folders' copy
/// (`theirs`): runs in the graphics part, each placed from the nearest pointer of the system part
/// at or before it, and the system part's words the title's copy must have too.
fn differences(theirs: &[u8], ours: &[u8]) -> Result<(Vec<Run>, Vec<(usize, Vec<u8>)>), &'static str> {
    let (sys, gfx) = parts(theirs)?;
    let (our_sys, our_gfx) = parts(ours)?;
    if sys != our_sys {
        return Err("another layout (the system parts differ)");
    }
    if gfx.len() != our_gfx.len() {
        return Err("another layout (the graphics parts differ in size)");
    }
    // The system part's pointers into the graphics part: (field, offset there).
    let mut pointers: Vec<(usize, usize)> = (0..sys.len().saturating_sub(7))
        .step_by(8)
        .filter_map(|o| {
            let v = u64::from_le_bytes(sys[o..o + 8].try_into().ok()?);
            let off = v.checked_sub(GFX)? as usize;
            (v >= GFX && off < gfx.len()).then_some((o, off))
        })
        .collect();
    pointers.sort_by_key(|&(o, off)| (off, o));
    let mut runs = Vec::new();
    let mut i = 0;
    while i < gfx.len() {
        if gfx[i] == our_gfx[i] {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i + 1;
        let mut same = 0;
        let mut j = end;
        while j < gfx.len() && same < JOIN {
            if gfx[j] == our_gfx[j] {
                same += 1;
            } else {
                same = 0;
                end = j + 1;
            }
            j += 1;
        }
        let Some(&(field, off)) = pointers.iter().rev().find(|&&(_, off)| off <= start) else {
            return Err("a difference no pointer leads to");
        };
        runs.push(Run { field, at: start - off, bytes: our_gfx[start..end].to_vec() });
        i = end;
    }
    if runs.is_empty() {
        return Err("the same bytes as the stream folders' copy");
    }
    // What the title's copy is checked by: each run's pointer's neighbours (the buffer's count
    // and size words before it), and the first name in the system part.
    let mut checks = Vec::new();
    for r in &runs {
        let from = r.field.saturating_sub(16);
        checks.push((from, sys[from..r.field].to_vec()));
    }
    if let Some(n) = sys.windows(12).position(|w| w.iter().all(|c| c.is_ascii_lowercase() || *c == b'_' || c.is_ascii_digit())) {
        checks.push((n, sys[n..n + 12].to_vec()));
    }
    checks.sort();
    checks.dedup();
    Ok((runs, checks))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The phones' own bytes of models: files in `phones\phone-<id>` folders of the mods folders
/// (`<mods>\phones` and `<mods>\<pack>\mods\phones`), against the stream folders' file of the
/// same name.
fn read_models() -> Vec<Bytes> {
    let mut dirs = Vec::new();
    for root in super::mod_dirs() {
        dirs.push(root.join("phones"));
        if let Ok(entries) = std::fs::read_dir(&root) {
            dirs.extend(entries.flatten().map(|e| e.path().join("mods").join("phones")));
        }
    }
    let mut files = Vec::new();
    for dir in dirs.iter().filter(|d| d.is_dir()) {
        walk(dir, &mut files);
    }
    files.retain(|p| p.extension().is_some_and(|x| ["zft", "zdr"].iter().any(|e| x.eq_ignore_ascii_case(e))));
    files.sort();
    if files.is_empty() {
        return Vec::new();
    }
    let mut stream = Vec::new();
    for dir in super::stream::stream_dirs() {
        walk(&dir, &mut stream);
    }
    let mut models = Vec::new();
    for path in files {
        let Some(phones) = profile_of(&path) else {
            tracing::warn!(path = %path.display(), "phones: a model not in a phone-<id> folder left out");
            continue;
        };
        let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let stem = path.file_stem().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let Some(theirs) = stream.iter().find(|s| s.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&name))) else {
            tracing::warn!(path = %path.display(), "phones: a model with no copy of the same name in the stream folders left out");
            continue;
        };
        let read = |p: &Path| std::fs::read(p).map_err(|_| "unreadable");
        match read(theirs).and_then(|t| read(&path).and_then(|o| differences(&t, &o))) {
            Ok((runs, checks)) => {
                let bytes: usize = runs.iter().map(|r| r.bytes.len()).sum();
                tracing::info!(path = %path.display(), phones, runs = runs.len(), bytes, "phones: a phone's own bytes of a model");
                models.push(Bytes { phones, stem, runs, checks, path });
            }
            Err(why) => tracing::warn!(path = %path.display(), why, "phones: a model left out"),
        }
    }
    models
}

/// Whether `[at, at + len)` is committed readable memory.
fn readable(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
    let Some(end) = at.checked_add(len) else { return false };
    if at < 0x10000 || len == 0 {
        return false;
    }
    // SAFETY: a plain structure, all zero.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let size = size_of::<MEMORY_BASIC_INFORMATION>();
    // SAFETY: VirtualQuery only probes the address.
    if unsafe { VirtualQuery(at as *const _, &mut info, size) } != size {
        return false;
    }
    let limit = (info.BaseAddress as usize).saturating_add(info.RegionSize);
    info.State == MEM_COMMIT && info.Protect & (PAGE_GUARD | PAGE_NOACCESS) == 0 && info.Protect != 0 && end <= limit
}

/// Title memory `[at, at + len)`, where it is readable.
fn look(at: usize, len: usize) -> Option<Vec<u8>> {
    // SAFETY: checked readable just before; title memory.
    readable(at, len).then(|| unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec())
}

/// Where each run of `model` is in the title's copy in memory, if it is loaded and of the same
/// layout.
fn places(base: usize, model: &Bytes) -> Result<Option<(usize, Vec<usize>)>, &'static str> {
    let Some((_, kind, hash32, hash64)) = super::stream::known(&model.stem) else { return Ok(None) };
    let Some(root) = super::stream::loaded(base, kind, hash32, hash64) else { return Ok(None) };
    for (at, bytes) in &model.checks {
        if look(root + at, bytes.len()).as_deref() != Some(bytes.as_slice()) {
            return Err("the title's copy is not of the file's layout");
        }
    }
    let mut out = Vec::new();
    for r in &model.runs {
        let data = look(root + r.field, 8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()) as usize).ok_or("a pointer not readable")?;
        let at = data.checked_add(r.at).ok_or("a pointer out of range")?;
        if !readable(at, r.bytes.len()) {
            return Err("the bytes' place is not readable");
        }
        out.push(at);
    }
    Ok(Some((root, out)))
}

/// Each half second: the chosen phone's own bytes in, the title's back where no phone's are.
fn tick(dt: f64) {
    {
        let mut wait = lock(&WAIT);
        *wait -= dt;
        if *wait > 0.0 {
            return;
        }
        *wait = 0.5;
    }
    let base = BASE.load(Ordering::Acquire);
    let phone = lock(&PROFILE).clone();
    let models = lock(&MODELS);
    let mut live = lock(&LIVE);
    let live = live.get_or_insert_with(HashMap::new);
    let mut stems: Vec<&str> = models.iter().map(|m| m.stem.as_str()).collect();
    stems.sort_unstable();
    stems.dedup();
    for stem in stems {
        let want = phone.as_deref().and_then(|p| models.iter().find(|m| m.stem == stem && m.phones.split('+').any(|x| x == p)));
        // The places of every phone's runs, so each can be put back.
        let mut found = Vec::new();
        let mut root = 0;
        for m in models.iter().filter(|m| m.stem == stem) {
            match places(base, m) {
                Ok(Some((r, at))) => {
                    root = r;
                    found.push((m, at));
                }
                Ok(None) => {}
                Err(why) => {
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| tracing::warn!(model = stem, why, path = %m.path.display(), "phones: the title's model is not as the file says; it stays the title's"));
                }
            }
        }
        if found.is_empty() {
            if live.remove(stem).is_some() {
                tracing::info!(model = stem, "phones: the model left memory");
            }
            continue;
        }
        let entry = live.entry(stem.to_string()).or_insert_with(|| Live { root: 0, title: HashMap::new(), shown: None });
        if entry.root != root {
            *entry = Live { root, title: HashMap::new(), shown: None };
            tracing::info!(model = stem, "phones: the model is in memory");
        }
        // The title's bytes, where not yet kept (kept before any of ours went in).
        for (m, at) in &found {
            for (r, &a) in m.runs.iter().zip(at) {
                let key = (r.field, r.at, r.bytes.len());
                if !entry.title.contains_key(&key) && entry.shown.is_none() {
                    if let Some(b) = look(a, r.bytes.len()) {
                        entry.title.insert(key, b);
                    }
                }
            }
        }
        let mut wrote = 0;
        // Back to the title's first, then the chosen phone's.
        for (m, at) in &found {
            for (r, &a) in m.runs.iter().zip(at) {
                let Some(title) = entry.title.get(&(r.field, r.at, r.bytes.len())) else { continue };
                let wanted = match want {
                    Some(w) if std::ptr::eq(w, *m) => &r.bytes,
                    Some(w) if w.runs.iter().any(|x| x.field == r.field && x.at == r.at && x.bytes.len() == r.bytes.len()) => continue,
                    _ => title,
                };
                if look(a, wanted.len()).as_deref() != Some(wanted.as_slice()) {
                    larp_hle::alternates::put(a, wanted);
                    wrote += wanted.len();
                }
            }
        }
        let now = want.map(|w| w.phones.clone());
        if wrote > 0 || entry.shown != now {
            tracing::info!(model = stem, phone = now.as_deref().unwrap_or("the game's"), bytes = wrote, "phones: the model's bytes are the chosen phone's");
            entry.shown = now;
        }
    }
}

/// The model of the phones the title makes for `ped` from now on (0: the game's own).
pub fn set_model(ped: [u64; 2], model: u64) {
    *lock(&PED) = ped;
    if MODEL.swap(model, Ordering::AcqRel) != model {
        tracing::info!(model = format!("{model:#018x}"), "phones: the model of the player's phone");
    }
}

/// The detour of the title's "make the phone for `ped`".
extern "C" fn create(ped: *const [u64; 2], params: *mut u8) {
    let model = MODEL.load(Ordering::Acquire);
    if model != 0 && !ped.is_null() && !params.is_null() {
        // SAFETY: the title's 16-byte handle and its parameters, for this call.
        unsafe {
            if ped.read_unaligned() == *lock(&PED) {
                let at = params.add(MODEL_AT).cast::<u64>();
                let asked = at.read_unaligned();
                if asked != model {
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| tracing::info!(asked = format!("{asked:#018x}"), "phones: the player's phone made as the model named"));
                    at.write_unaligned(model);
                }
            }
        }
    }
    let at = ORIGINAL.load(Ordering::Acquire);
    // SAFETY: the relay to the function as it was, stored before the hook went in.
    let original = unsafe { std::mem::transmute::<usize, CreateFn>(at) };
    original(ped, params)
}

/// Hooks the title's phone making (1.0.2.1), before the title runs.
pub fn install(base: usize) {
    BASE.store(base, Ordering::Release);
    let models = read_models();
    if !models.is_empty() {
        *lock(&MODELS) = models;
        larp_hle::script::on_tick(std::sync::Arc::new(tick));
    }
    // SAFETY: the mapped image's code.
    let entry = unsafe { std::slice::from_raw_parts((base + CREATE) as *const u8, CREATE_ENTRY.len()) };
    if entry != CREATE_ENTRY {
        tracing::warn!("phones: the title's phone making is not as expected; every phone is the game's own model");
        return;
    }
    // SAFETY: the function's entry, its bytes checked above; three whole push instructions.
    match unsafe { larp_loader::detour(base + CREATE, &CREATE_ENTRY[..6], &[], create as *const () as usize, &ORIGINAL) } {
        Ok(()) => tracing::info!("phones: the player's phone model can be named"),
        Err(e) => tracing::warn!(error = %e, "phones: the title's phone making not hooked; every phone is the game's own model"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_folders_name_their_phones() {
        assert_eq!(profile_of(Path::new(r"C:\m\textures\phone-iPhone_18_Pro\icons\a.dgtex")).as_deref(), Some("iphone_18_pro"));
        assert_eq!(profile_of(Path::new(r"C:\m\textures\real-apps\a.dgtex")), None);
        assert_eq!(profile_of(Path::new(r"C:\m\textures\phone-\a.dgtex")), None);
        assert!(for_phone("iphone_7_plus+s23_ultra", "s23_ultra"));
        assert!(!for_phone("iphone_7_plus+s23_ultra", "s23"));
    }

    #[test]
    fn a_colour_is_its_phone_too() {
        assert!(for_phone("iphone_18_pro", "iphone_18_pro@gold"));
        assert!(for_phone("iphone_18_pro@gold", "iphone_18_pro@gold"));
        assert!(!for_phone("iphone_18_pro@gold", "iphone_18_pro@black"));
        assert!(!for_phone("iphone_18_pro@gold", "iphone_18_pro"));
    }

    /// A model of two parts: `sys` with a pointer at 0x10 to graphics offset 0x20, a name, and
    /// `gfx` bytes.
    fn model(gfx: &[u8]) -> Vec<u8> {
        let mut sys = vec![0u8; 0x40];
        sys[0x10..0x18].copy_from_slice(&(GFX + 0x20).to_le_bytes());
        sys[0x20..0x2C].copy_from_slice(b"phone_body_a");
        let mut b = b"RSC8".to_vec();
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&(sys.len() as u32).to_le_bytes());
        b.extend_from_slice(&(gfx.len() as u32).to_le_bytes());
        b.extend_from_slice(&sys);
        b.extend_from_slice(gfx);
        b
    }

    #[test]
    fn a_colour_is_the_bytes_that_differ() {
        let theirs = vec![7u8; 0x200];
        let mut ours = theirs.clone();
        ours[0x30..0x34].copy_from_slice(&[1, 2, 3, 4]);
        ours[0x50] = 9; // within 64 bytes: the same run
        let (runs, checks) = differences(&model(&theirs), &model(&ours)).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].field, runs[0].at, runs[0].bytes.len()), (0x10, 0x10, 0x21));
        assert!(checks.contains(&(0x00, vec![0; 16])));
        assert!(checks.iter().any(|(o, b)| *o == 0x20 && b == b"phone_body_a"));
        assert!(differences(&model(&theirs), &model(&theirs)).is_err());
        let mut before = ours.clone();
        before[0x10] = 5; // before every pointer
        assert!(differences(&model(&theirs), &model(&before)).is_err());
    }

    /// Two colours of one phone, where they are on this machine.
    #[test]
    #[ignore = "needs two colours of Marni's iPhone 18 Pro Max"]
    fn two_colours_of_a_phone_differ_in_one_run() {
        let read = |k: &str| std::fs::read(std::env::var(k).expect(k)).unwrap();
        let (runs, checks) = differences(&read("LARP_TEST_THEIRS"), &read("LARP_TEST_OURS")).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].field, runs[0].at), (0x2E68, 0));
        assert!(runs[0].bytes.len() >= 1015 && runs[0].bytes.len() < 1100);
        assert!(checks.iter().any(|(o, _)| *o == 0x2E58));
    }

    #[test]
    fn the_slot_s_model_is_named_as_the_hook_names_it() {
        assert_eq!(super::super::luau::mm3_64(b"prop_am_smartphone_02a"), 0xcb33_4a63_7b45_ca42);
    }

    #[test]
    fn what_is_not_a_plain_resource_is_left_out() {
        assert!(parts(b"RSC7....").is_err());
        assert!(parts(b"RSC8\0\0\0\0\0\0\0\0\x10\0\0\0").is_err());
    }

}
