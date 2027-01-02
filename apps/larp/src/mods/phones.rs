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
//! - **The screen.** Every phone of the game shows its screen on one drawable the title shares
//!   (`le_screen_b_smartphone_01a`), so a phone whose glass is larger than the game's cannot be
//!   given a larger one in the stream folder without every phone's screen growing. A drawable in
//!   a `phones\phone-<id>` folder of the mods ([`Screen`]) is that phone's own shape of the
//!   title's drawable of the same name: while the phone is named, the runner writes its vertices
//!   over the title's in memory, and puts the title's back when another phone, or none, is named
//!   ([`tick`]). Only a drawable of the very layout of the title's (one geometry, the same vertex
//!   count and format) is taken, and only its vertices change.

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
/// The phones' own screens, read at the start.
static SCREENS: Mutex<Vec<Screen>> = Mutex::new(Vec::new());
/// By drawable name: where its vertices are in memory now, and the title's own.
static LIVE: Mutex<Option<HashMap<String, Live>>> = Mutex::new(None);
static WAIT: Mutex<f64> = Mutex::new(0.0);

/// A drawable's place: `sys` pointers are `0x5000_0000` + offset, `gfx` ones `0x6000_0000` +.
const SYS: u64 = 0x5000_0000;
const GFX: u64 = 0x6000_0000;
/// The drawable's fields: its name block, its detail levels.
const D_NAME: usize = 0x08;
const D_LODS: usize = 0x50;
/// The name's text in its block.
const N_TEXT: usize = 0x20;
/// A model's geometries and their count; a geometry's vertex buffer; the buffer's shape word,
/// its data and its format record.
const M_GEOMETRIES: usize = 0x08;
const M_COUNT: usize = 0x10;
const G_VERTICES: usize = 0x08;
const V_WORD: usize = 0x08;
const V_DATA: usize = 0x18;
const V_FORMAT: usize = 0x40;
const FORMAT_LEN: usize = 0x140;
/// The vertex data's streams' table (at most 32 offsets) in the format record.
const FORMAT_OFFSETS: usize = 32;
/// Where the vertex data's bounds begin (its first bytes, before, say where its streams are).
const DATA_BOUNDS: usize = 0x60;

/// One phone's own shape of a title drawable, read from its `.zdr`.
#[derive(Debug)]
struct Screen {
    /// The phones it is for (`id+id+…`).
    phones: String,
    /// The title's drawable's name, lower case, and its hashes.
    name: String,
    hash32: u32,
    hash64: u64,
    /// The vertex buffer's shape word and format record, which the title's must match.
    word: u64,
    format: Vec<u8>,
    /// The vertex data from its bounds to the end of its last stream, and that end.
    vertices: Vec<u8>,
    end: usize,
    path: PathBuf,
}

/// A title drawable's vertices in memory.
struct Live {
    at: usize,
    title: Vec<u8>,
    /// The phone whose vertices are in now (None: the title's).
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

/// Whether the phones of a folder (`id+id+…`) include `id`.
pub fn for_phone(profile: &str, id: &str) -> bool {
    profile.split('+').any(|p| p == id)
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
    *now = id;
}

/// Reads a `.zdr` as a phone's own shape of the title drawable of its name (see [`Screen`]).
fn read_screen(bytes: &[u8]) -> Result<(String, u64, Vec<u8>, Vec<u8>, usize), &'static str> {
    let u32_at = |b: &[u8], o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap_or_default()));
    let u64_at = |b: &[u8], o: usize| b.get(o..o + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap_or_default()));
    if bytes.get(..4) != Some(b"RSC8".as_slice()) {
        return Err("not a resource (RSC8)");
    }
    let sys_len = (u32_at(bytes, 8).ok_or("short")? & 0x7FFF_FFF0) as usize;
    let gfx_len = (u32_at(bytes, 12).ok_or("short")? & 0xFFFF_FFF0) as usize;
    if bytes.len() != 16 + sys_len + gfx_len {
        return Err("a compressed or unknown resource layout");
    }
    let sys = &bytes[16..16 + sys_len];
    let gfx = &bytes[16 + sys_len..];
    let sp = |o: usize| -> Result<usize, &'static str> {
        let p = u64_at(sys, o).ok_or("a pointer outside the file")?;
        p.checked_sub(SYS).filter(|&r| (r as usize) < sys_len).map(|r| r as usize).ok_or("a pointer outside the file")
    };
    let name_at = sp(D_NAME)? + N_TEXT;
    let text = sys.get(name_at..).ok_or("no name")?;
    let text = &text[..text.iter().position(|&c| c == 0).ok_or("no name")?];
    let name = std::str::from_utf8(text).map_err(|_| "no name")?.to_ascii_lowercase();
    let name = name.strip_suffix(".#dr").unwrap_or(&name).to_string();
    let model = sp(sp(sp(D_LODS)?)?)?;
    if sys.get(model + M_COUNT..model + M_COUNT + 2) != Some([1u8, 0].as_slice()) {
        return Err("not one geometry");
    }
    let geometry = sp(sp(model + M_GEOMETRIES)?)?;
    let vb = sp(geometry + G_VERTICES)?;
    let word = u64_at(sys, vb + V_WORD).ok_or("short")?;
    let format_at = sp(vb + V_FORMAT)?;
    let format = sys.get(format_at..format_at + FORMAT_LEN).ok_or("short format")?.to_vec();
    let data = u64_at(sys, vb + V_DATA).and_then(|p| p.checked_sub(GFX)).map(|p| p as usize).filter(|&p| p < gfx_len).ok_or("no vertex data")?;
    let mut offsets: Vec<usize> = (0..FORMAT_OFFSETS).filter_map(|i| u32_at(&format, i * 4)).map(|o| o as usize).collect();
    offsets.sort_unstable();
    offsets.dedup();
    let [.., before, last] = offsets[..] else { return Err("fewer than two vertex streams") };
    let end = last + (last - before);
    let data = gfx.get(data..).ok_or("no vertex data")?;
    if end <= DATA_BOUNDS || data.len() < end || data[end..data.len().min(end + 0x20)].iter().any(|&b| b != 0) {
        return Err("vertex streams not where the format says");
    }
    Ok((name, word, format, data[DATA_BOUNDS..end].to_vec(), end))
}

/// The phones' own screens: `.zdr` files in `phones\phone-<id>` folders of the mods folders
/// (`<mods>\phones` and `<mods>\<pack>\mods\phones`).
fn read_screens() -> Vec<Screen> {
    let mut dirs = Vec::new();
    for root in super::mod_dirs() {
        dirs.push(root.join("phones"));
        if let Ok(entries) = std::fs::read_dir(&root) {
            dirs.extend(entries.flatten().map(|e| e.path().join("mods").join("phones")));
        }
    }
    let mut files = Vec::new();
    for dir in dirs.into_iter().filter(|d| d.is_dir()) {
        let mut stack = vec![dir];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("zdr")) {
                    files.push(p);
                }
            }
        }
    }
    files.sort();
    let mut screens = Vec::new();
    for path in files {
        let Some(phones) = profile_of(&path) else {
            tracing::warn!(path = %path.display(), "phones: a screen not in a phone-<id> folder left out");
            continue;
        };
        match std::fs::read(&path).map_err(|_| "unreadable").and_then(|b| read_screen(&b)) {
            Ok((name, word, format, vertices, end)) => {
                tracing::info!(path = %path.display(), phones, name, bytes = vertices.len(), "phones: a phone's own screen");
                let hash32 = super::luau::joaat(name.as_bytes(), true);
                let hash64 = super::luau::mm3_64(name.as_bytes());
                screens.push(Screen { phones, name, hash32, hash64, word, format, vertices, end, path });
            }
            Err(why) => tracing::warn!(path = %path.display(), why, "phones: a screen left out"),
        }
    }
    screens
}

/// Whether `[at, at + len)` is committed readable memory.
fn readable(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
    let Some(end) = at.checked_add(len) else { return false };
    if at < 0x10000 || len == 0 {
        return false;
    }
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let size = size_of::<MEMORY_BASIC_INFORMATION>();
    // SAFETY: VirtualQuery only probes the address.
    if unsafe { VirtualQuery(at as *const _, &mut info, size) } != size {
        return false;
    }
    let limit = (info.BaseAddress as usize).saturating_add(info.RegionSize);
    info.State == MEM_COMMIT && info.Protect & (PAGE_GUARD | PAGE_NOACCESS) == 0 && info.Protect != 0 && end <= limit
}

fn peek<T: Copy + Default>(at: usize) -> Option<T> {
    // SAFETY: checked readable just before; title memory.
    readable(at, size_of::<T>()).then(|| unsafe { std::ptr::read_unaligned(at as *const T) })
}

/// Where the title's drawable `screen` is named by has its vertices in memory, if it is loaded
/// and of the same layout as `screen`'s file.
fn locate(base: usize, screen: &Screen) -> Result<Option<usize>, &'static str> {
    let Some(d) = super::stream::loaded_drawable(base, screen.hash32, screen.hash64) else { return Ok(None) };
    let name_block: usize = peek(d + D_NAME).ok_or("no name block")?;
    let text = name_block + N_TEXT;
    if !readable(text, screen.name.len()) {
        return Err("no name");
    }
    // SAFETY: checked readable.
    let named = unsafe { std::slice::from_raw_parts(text as *const u8, screen.name.len()) };
    if !named.eq_ignore_ascii_case(screen.name.as_bytes()) {
        return Err("another drawable's name");
    }
    let lods: usize = peek(d + D_LODS).ok_or("no detail levels")?;
    let models: usize = peek(lods).ok_or("no models")?;
    let model: usize = peek(models).ok_or("no model")?;
    if peek::<u16>(model + M_COUNT) != Some(1) {
        return Err("not one geometry");
    }
    let geometries: usize = peek(model + M_GEOMETRIES).ok_or("no geometries")?;
    let geometry: usize = peek(geometries).ok_or("no geometry")?;
    let vb: usize = peek(geometry + G_VERTICES).ok_or("no vertex buffer")?;
    if peek::<u64>(vb + V_WORD) != Some(screen.word) {
        return Err("another vertex count or size");
    }
    let format: usize = peek(vb + V_FORMAT).ok_or("no vertex format")?;
    if !readable(format, FORMAT_LEN) || unsafe { std::slice::from_raw_parts(format as *const u8, FORMAT_LEN) } != screen.format.as_slice() {
        return Err("another vertex format");
    }
    let data: usize = peek(vb + V_DATA).ok_or("no vertex data")?;
    if !readable(data, screen.end) {
        return Err("vertex data not readable");
    }
    Ok(Some(data + DATA_BOUNDS))
}

/// Each half second: the chosen phone's own screens in, the title's back where no phone's is.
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
    let screens = lock(&SCREENS);
    if screens.is_empty() {
        return;
    }
    let mut live = lock(&LIVE);
    let live = live.get_or_insert_with(HashMap::new);
    let mut names: Vec<&str> = screens.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    for name in names {
        let want = phone.as_deref().and_then(|p| screens.iter().find(|s| s.name == name && for_phone(&s.phones, p)));
        let Some(layout) = want.or_else(|| screens.iter().find(|s| s.name == name)) else { continue };
        let at = match locate(base, layout) {
            Ok(Some(at)) => at,
            Ok(None) => {
                live.remove(name);
                continue;
            }
            Err(why) => {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::warn!(name, why, path = %layout.path.display(), "phones: the title's screen is not of this screen's layout; it stays the title's"));
                continue;
            }
        };
        let len = layout.vertices.len();
        // SAFETY: `locate` found `[at, at + len)` readable.
        let now = || unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec();
        let entry = live.entry(name.to_string()).or_insert_with(|| Live { at: 0, title: Vec::new(), shown: None });
        if entry.at != at {
            *entry = Live { at, title: now(), shown: None };
        }
        let target = want.map_or(entry.title.as_slice(), |s| s.vertices.as_slice());
        if now() != target {
            larp_hle::alternates::put(at, target);
            entry.shown = want.map(|s| s.phones.clone());
            tracing::info!(name, phone = entry.shown.as_deref().unwrap_or("the game's"), "phones: the screen drawn to the chosen phone's size");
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
    let screens = read_screens();
    if !screens.is_empty() {
        *lock(&SCREENS) = screens;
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

    /// Real iPhone 1.3.3's edge-to-edge screen, where it is on this machine.
    #[test]
    #[ignore = "needs Real iPhone 1.3.3's optional screen"]
    fn an_edge_to_edge_screen_reads_as_the_title_s_drawable() {
        let path = std::env::var("LARP_TEST_SCREEN").expect("LARP_TEST_SCREEN");
        let (name, word, format, vertices, end) = read_screen(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(name, "le_screen_b_smartphone_01a");
        assert_eq!(word, 0x0009_0004_0000_0138);
        assert_eq!(format.len(), FORMAT_LEN);
        assert_eq!(end, 0x4E0);
        assert_eq!(vertices.len(), 0x4E0 - DATA_BOUNDS);
        assert_eq!(super::super::luau::mm3_64(name.as_bytes()), 0x1db5_1f17_073d_eb43);
        assert_eq!(super::super::luau::joaat(name.as_bytes(), true), 0x3d8a_c636);
    }

    #[test]
    fn what_is_not_a_plain_drawable_is_left_out() {
        assert!(read_screen(b"RSC7....").is_err());
        assert!(read_screen(b"RSC8\0\0\0\0\0\0\0\0\0\0\0\0").is_err());
    }
}
