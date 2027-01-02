//! [nvfix] Loose streamed resources (`.zdr` models, `.zdd` dictionaries, `.zft` fragments, `.ztyp`
//! archetypes) from a mod's `mods\stream` folder, without VISE, for title 1.0.2.1.
//!
//! After VISE 1.1.0 (MIT, letilav0) `plugins/vise-vfs/src/stream_hook.cpp`, its "layer 2":
//! - **Bind.** The title's loose-file collection (`RawStreamer::sm_Instance`, title+0x7BC7FC0,
//!   vtable title+0x631CDD0) gives each file an entry by its path (vtable +0x2A8), and from it the
//!   file's streaming type, its two name hashes and whether it is a resource. A file named
//!   `0x` and 16 hex digits stands for the asset of that number.
//! - **Replace at mount.** `strPackfileManager::RegisterStreamingFile` (title+0x258E220) registers
//!   each archive entry; where an archive's entry has the type and hash of a bound file, the loose
//!   file's entry is registered in its place. Not a file named by number: the mount would register
//!   it under its own name and the stock asset would go missing, so it is swapped in later. A model
//!   must match the stock one's hash and resource version. Every replaced asset keeps the stock
//!   entry's texture dependencies (title+0x518C3E0, and the lookup at title+0x528F310 answered
//!   with the stock handle): VISE does this for
//!   drawables only, which left model dictionaries (far `slod` models) and fragments white
//!   until the near model's textures came in. A late swap keeps them too.
//! - **Replace late, or add.** On the script tick, a bound file whose asset is already registered
//!   and not loaded gets its object handle swapped (title+0x5561790, +0x55AEC40); one that names
//!   no registered asset is registered as an add-on, and an added `.ztyp` gets a permanent
//!   request so its archetypes load (title+0x1A24810). Files in a folder named `addon` are added
//!   already at the first archive mount, before the title reads its type files.
//!
//! - **Phone profiles.** A file in a folder named `phone-<id>` (or `phone-<id>+<id>+…`, for
//!   several phones) stands in for its stock asset only while one of those is the phone a script
//!   says the player has ([`set_phone_profile`], the Vice
//!   Mobile store's equipped phone); otherwise the stock asset is there. It is switched on the
//!   script tick with the same object-handle swap, once the title holds the asset unloaded (the
//!   phone put away): one loaded then waits. The title keeps some loaded for good (the held
//!   phone's model), so the phone named last is saved (`cache\phone-profile.txt`) and its files
//!   go in at the next start as any replacement does, textures ([`boot_wants`]) and the runner's
//!   dock included; from there they are switched out (and in) the same way.
//!
//! VISE guards these calls against faults; Rust has none here, so each object is checked first
//! (singleton and vtable, the hooked function's bytes, the map-types store and its vtable).
//! Animations, maps and bounds (`.zcd .mrf .zfd .zmmd .zmap .zbn`) are not taken: VISE checks
//! their contents first, which is not ported.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};

const RAW_STREAMER: usize = 0x07BC_7FC0;
const RAW_VTABLE: usize = 0x0631_CDD0;
const RAW_IS_RESOURCE: usize = 0x000F_63B0;
const RAW_RESOURCE_INFO: usize = 0x02A8_9A40;
const PACK_IS_RESOURCE: usize = 0x0552_3DB0;
const PACK_RESOURCE_INFO: usize = 0x04EF_CA60;
const COLLECTIONS: usize = 0x098D_4B30;
const GET_COLLECTION: usize = 0x04EF_C9F0;
const REGISTER: usize = 0x0258_E220;
const GET_MODULE: usize = 0x055A_EC90;
const MAKE_STR_INDEX: usize = 0x04D9_EDB0;
const IS_LOADED: usize = 0x04E5_1F40;
const SET_OBJECT_HANDLE: usize = 0x0556_1790;
const SET_RESOURCE_FLAG: usize = 0x055A_EC40;
const MAP_TYPES_STORE: usize = 0x07C2_1AC8;
const MAP_TYPES_VTABLE: usize = 0x061D_0ED0;
const MAP_TYPES_VTABLE_FINAL: usize = 0x061C_EEA0;
const STREAMING_MANAGER: usize = 0x0764_B240;
const GET_MODULE_SLOT: usize = 0x04DA_24A0;
const REQUEST_MAP_TYPES: usize = 0x01A2_4810;
const DEPENDENCY_CALL: usize = 0x0528_F310;
const REGISTER_DEPENDENCIES: usize = 0x0518_C3E0;

/// The collection vtable's slots (RawStreamer and archives alike).
const V_ENTRY_INDEX: usize = 0x2A8;
const V_HASH32: usize = 0x2B0;
const V_HASH64: usize = 0x2B8;
const V_TYPE: usize = 0x2C0;
const V_IS_RESOURCE: usize = 0x308;
const V_RESOURCE_INFO: usize = 0x318;
/// A streaming module's fields and vtable slots.
const M_BASE_INDEX: usize = 0x08;
const M_POOL_ID: usize = 0x0C;
const MV_FIND_SLOT: usize = 0x10;
const MV_USES_HASH64: usize = 0xC8;

const REGISTER_ENTRY: [u8; 16] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x48];
/// `call` the stock handle lookup, at title+0x528F310.
const DEPENDENCY_CALL_BYTES: [u8; 5] = [0xE8, 0xDB, 0x0E, 0xBE, 0xFF];

const DRAWABLE: u32 = 0x02;
const BOUNDS: u32 = 0x06;
const MAP_DATA: u32 = 0x49;
const MAP_TYPES: u32 = 0x4A;
const NO_TYPE: u32 = 0xFF;
const NO_RAW: u16 = 0xFFFF;
const NO_SLOT: u32 = 0x3F_FFFF;
const NO_STR: u32 = 0xFFFF_FFFF;
/// The title's own invalid streaming index and those above it.
const GAME_NO_STR: u32 = 0xFFFF_FFFE;
/// RawStreamer paths are at most 255 characters with their NUL (VISE's limit is 250 bytes).
const MAX_PATH_BYTES: usize = 250;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum State {
    Pending,
    Bound,
    Intercepted,
    Added,
    ReplacedLate,
    SkippedLoaded,
    RequestedTypes,
    Failed,
}

#[derive(Clone, Debug)]
struct Entry {
    path: String,
    stem: String,
    ext: String,
    early: bool,
    state: State,
    raw: u16,
    kind: u32,
    hash32: u32,
    hash64: u64,
    resource: bool,
    str_index: u32,
    /// The phone whose file this is (a `phone-<id>` folder), lowercased.
    profile: Option<String>,
}

#[derive(Default)]
struct Index {
    entries: Vec<Entry>,
    by64: HashMap<(u32, u64), usize>,
    by32: HashMap<(u32, u32), usize>,
}

#[derive(Clone, Copy, Default)]
struct Meta {
    kind: u32,
    hash32: u32,
    hash64: u64,
    resource: bool,
    version: u32,
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_HANDLE: AtomicUsize = AtomicUsize::new(0);
static BOUND: AtomicBool = AtomicBool::new(false);
static BINDING: AtomicBool = AtomicBool::new(false);
static EARLY_DONE: AtomicBool = AtomicBool::new(false);
static INDEX: RwLock<Option<Index>> = RwLock::new(None);
/// By loose entry: the streaming index it was registered at (high half) and the stock archive
/// handle it stands in for (low half), for the texture-dependency lookup.
static STOCK: [AtomicU64; 0xFFFF] = [const { AtomicU64::new(0) }; 0xFFFF];
static SYNC: Mutex<f64> = Mutex::new(0.0);
/// The phone a script named (`None`: none yet, or none of its own), and whether one was named.
static ACTIVE: Mutex<Option<String>> = Mutex::new(None);
static NAMED: AtomicBool = AtomicBool::new(false);
static LAST_SWITCH: Mutex<String> = Mutex::new(String::new());
/// By entry: a profile file put in at start, its streaming index and the stock handle.
static BOOT_IN: Mutex<Option<HashMap<usize, (u32, u32)>>> = Mutex::new(None);

fn note_boot_in(i: usize, str_index: u32, stock: u32) {
    let has_profile = INDEX.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|x| x.entries.get(i)).is_some_and(|e| e.profile.is_some());
    if has_profile {
        BOOT_IN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(i, (str_index, stock));
    }
}

fn saved_profile_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("larp"))
        .unwrap_or_else(std::env::temp_dir)
        .join("cache")
        .join("phone-profile.txt")
}

/// The phone named last in the session before (none: the stock files).
pub fn boot_profile() -> Option<&'static str> {
    static BOOT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    BOOT.get_or_init(|| {
        let text = std::fs::read_to_string(saved_profile_path()).ok()?;
        let id = text.trim().to_ascii_lowercase();
        (!id.is_empty()).then_some(id)
    })
    .as_deref()
}

/// Whether a `phone-` folder's files go in at start (the saved phone is one it names).
pub fn boot_wants(profile: &str) -> bool {
    boot_profile().is_some_and(|id| for_phone(profile, id))
}
/// By entry: a profile file's streaming index, the stock handle and resource flag it stands in
/// for, and whether it is in now.
static SWITCHES: Mutex<Option<HashMap<usize, Switch>>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct Switch {
    str_index: u32,
    stock: u32,
    stock_resource: bool,
    ours: bool,
}
static WARNED: AtomicUsize = AtomicUsize::new(0);

fn ignored(stem: &str, ext: &str) -> bool {
    matches!(ext, "txt" | "md" | "ini") || (stem == "readme" && ext.is_empty())
}

/// What VISE checks the contents of first (not ported).
fn unchecked(ext: &str) -> bool {
    matches!(ext, "zcd" | "mrf" | "zfd" | "zmmd" | "zmap" | "zbn")
}

/// The asset number a `0x` and 16 hex digits file name stands for.
fn number(stem: &str) -> Option<u64> {
    let hex = stem.strip_prefix("0x")?;
    (hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then(|| u64::from_str_radix(hex, 16).ok())?
}

fn mount_only(kind: u32) -> bool {
    kind == BOUNDS || kind == MAP_DATA
}

/// A resource has to read as one where its extension says so (VISE `resource_bind_error`).
/// Not `.zmt`: the title keeps many of those as plain RBF0/PSIN data (its phone's screens), for
/// which the collection rightly finds no resource ([`plain_allowed`] still checks them).
fn needs_resource(kind: u32, ext: &str) -> bool {
    matches!(kind, DRAWABLE | 4 | MAP_TYPES | BOUNDS | MAP_DATA | 0x43 | 0x56 | 0x66)
        || matches!(ext, "zdd" | "ztd" | "zdr" | "zbn" | "zcd" | "zft" | "zpt" | "zvr" | "zmap" | "ztyp" | "zfd" | "zmmd")
}

/// Whether a file the collection does not read as a resource may still be taken as plain data
/// (VISE 1.2): not one that starts as a resource (`RSC8`), and not a `.zmt` that cannot be read.
fn plain_allowed(ext: &str, head: Option<[u8; 4]>) -> bool {
    match head {
        Some(magic) => &magic != b"RSC8",
        None => ext != "zmt",
    }
}

fn head(path: &str) -> Option<[u8; 4]> {
    use std::io::Read;
    let mut magic = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).ok().map(|()| magic)
}

/// A phone screen the runner puts its own things in (`larp_hle::phonelayout`: the home screen's
/// dock and the square app frame), sized against the title's own copy: a pack's copy of it is
/// left out, so that the phone stays as the runner draws it.
fn runner_phone_screen(path: &str) -> bool {
    larp_hle::phonelayout::on()
        && std::fs::read(path).is_ok_and(|b| larp_hle::phonelayout::is_home(&b) || larp_hle::phonelayout::is_tile(&b))
}

/// RawStreamer's path for a host file: `G:` is the title's package, reached as `xg:` (VISE).
fn raw_path(path: &str) -> String {
    let b = path.as_bytes();
    if b.len() >= 3 && b[0].eq_ignore_ascii_case(&b'g') && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
        format!("xg{}", &path[1..])
    } else {
        path.to_string()
    }
}

/// The stream folders of the mods folders: `<mods>\stream` and `<mods>\<pack>\mods\stream`.
pub fn stream_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in super::mod_dirs() {
        dirs.push(root.join("stream"));
        if let Ok(entries) = std::fs::read_dir(&root) {
            let mut packs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            packs.sort();
            dirs.extend(packs.into_iter().map(|p| p.join("mods").join("stream")));
        }
    }
    dirs.retain(|d| d.is_dir());
    dirs
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn scan(dirs: &[PathBuf]) -> (Vec<Entry>, Vec<String>) {
    let mut files = Vec::new();
    for dir in dirs {
        walk(dir, &mut files);
    }
    let (mut entries, mut skipped) = (Vec::new(), Vec::new());
    for path in files {
        let stem = path.file_stem().map_or(String::new(), |s| s.to_string_lossy().to_ascii_lowercase());
        let ext = path.extension().map_or(String::new(), |s| s.to_string_lossy().to_ascii_lowercase());
        if ignored(&stem, &ext) {
            continue;
        }
        let Some(text) = path.to_str() else {
            skipped.push(format!("{}: not a Unicode path", path.display()));
            continue;
        };
        if unchecked(&ext) {
            skipped.push(format!("{text}: .{ext} files are not taken (their contents would need checking)"));
            continue;
        }
        if raw_path(text).len() > MAX_PATH_BYTES {
            skipped.push(format!("{text}: path longer than {MAX_PATH_BYTES} bytes"));
            continue;
        }
        let early = path.parent().and_then(|p| p.file_name()).is_some_and(|n| n.eq_ignore_ascii_case("addon"));
        let profile = profile_of(&path);
        entries.push(Entry {
            path: text.to_string(),
            stem,
            ext,
            early,
            state: State::Pending,
            raw: NO_RAW,
            kind: NO_TYPE,
            hash32: 0,
            hash64: 0,
            resource: false,
            str_index: NO_STR,
            profile,
        });
    }
    (entries, skipped)
}

/// The phone a file belongs to: the id of the nearest folder named `phone-<id>` above it.
pub fn profile_of(path: &Path) -> Option<String> {
    path.parent()?.ancestors().find_map(|dir| {
        let name = dir.file_name()?.to_str()?.to_ascii_lowercase();
        name.strip_prefix("phone-").filter(|id| !id.is_empty()).map(str::to_owned)
    })
}

/// Whether a `phone-` folder's ids (`a+b+…`) name this phone.
pub fn for_phone(profile: &str, id: &str) -> bool {
    profile.split('+').any(|p| p == id)
}

/// The phone the player has now (`None`: one with no files of its own). The runner's dock on
/// the home screen goes with the phones that have files of their own.
pub fn set_phone_profile(id: Option<&str>) {
    let id = id.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    let has_files = id.as_ref().is_some_and(|id| snapshot().iter().any(|e| e.profile.as_deref().is_some_and(|p| for_phone(p, id))));
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let changed = !NAMED.swap(true, Ordering::AcqRel) || *active != id;
    if changed {
        tracing::info!(phone = id.as_deref().unwrap_or("none"), own_files = has_files, "mod stream: phone profile");
        larp_hle::phonelayout::set_dock(has_files);
        *SYNC.lock().unwrap_or_else(|e| e.into_inner()) = 0.0;
        let path = saved_profile_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, id.as_deref().unwrap_or(""));
    }
    *active = id;
}

/// Puts each profile file in or out as the named phone wants; the ones held loaded wait.
fn switch_profiles(base: usize) {
    if !NAMED.load(Ordering::Acquire) {
        return;
    }
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let lookup = ORIGINAL_HANDLE.load(Ordering::Acquire);
    if lookup == 0 {
        return;
    }
    // SAFETY: the title's handle lookup, its address read from the patched call.
    let get = unsafe { std::mem::transmute::<usize, GetHandleFn>(lookup) };
    let mut guard = SWITCHES.lock().unwrap_or_else(|e| e.into_inner());
    let switches = guard.get_or_insert_with(HashMap::new);
    let (mut switched, mut waiting) = (0, Vec::new());
    for (i, e) in snapshot().into_iter().enumerate() {
        let Some(profile) = &e.profile else { continue };
        if e.raw == NO_RAW {
            continue;
        }
        let want = active.as_deref().is_some_and(|id| for_phone(profile, id));
        let booted = matches!(e.state, State::Intercepted | State::ReplacedLate);
        if !booted && e.state != State::Bound {
            continue;
        }
        let sw = match switches.get(&i) {
            Some(sw) => *sw,
            None if booted => {
                let Some(&(str_index, stock)) = BOOT_IN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&i)) else { continue };
                let stock_resource = collection_meta(base, stock, false).is_some_and(|(m, _)| m.resource);
                let sw = Switch { str_index, stock, stock_resource, ours: true };
                switches.insert(i, sw);
                sw
            }
            None => {
                if !want {
                    continue; // never put in: the stock asset is there
                }
                let Some((local, str_index)) = find_slot(base, e.kind, e.hash32, e.hash64) else { continue };
                if local == NO_SLOT || str_index == NO_STR {
                    set_state(i, State::Failed, NO_STR);
                    tracing::warn!(path = e.path, "mod stream: a phone's file needs a stock asset to stand in for");
                    continue;
                }
                let mut stock = u32::MAX;
                get(&mut stock, str_index);
                if stock >> 16 == 0 || stock == u32::MAX {
                    continue;
                }
                let stock_resource = collection_meta(base, stock, false).is_some_and(|(m, _)| m.resource);
                let sw = Switch { str_index, stock, stock_resource, ours: false };
                switches.insert(i, sw);
                sw
            }
        };
        if sw.ours == want {
            continue;
        }
        if at::<IsLoadedFn>(base, IS_LOADED)(sw.str_index) != 0 {
            waiting.push(format!("{}.{}", e.stem, e.ext));
            continue;
        }
        let mut copy = sw.str_index;
        if want {
            if usize::from(e.raw) < STOCK.len() {
                STOCK[usize::from(e.raw)].store((u64::from(sw.str_index) << 32) | u64::from(sw.stock), Ordering::Release);
            }
            at::<SetObjectHandleFn>(base, SET_OBJECT_HANDLE)(&mut copy, u32::from(e.raw));
            at::<SetResourceFlagFn>(base, SET_RESOURCE_FLAG)(sw.str_index, u8::from(e.resource));
        } else {
            at::<SetObjectHandleFn>(base, SET_OBJECT_HANDLE)(&mut copy, sw.stock);
            at::<SetResourceFlagFn>(base, SET_RESOURCE_FLAG)(sw.str_index, u8::from(sw.stock_resource));
        }
        switches.insert(i, Switch { ours: want, ..sw });
        switched += 1;
    }
    // Once per change: the same files waiting every second said nothing new.
    let said = format!("{active:?} {switched} {waiting:?}");
    let mut last = LAST_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
    if (switched > 0 || !waiting.is_empty()) && *last != said {
        tracing::info!(phone = active.as_deref().unwrap_or("none"), switched, waiting_loaded = ?waiting, "mod stream: phone files switched (the waiting ones are held loaded by the title)");
    }
    *last = said;
}

fn read<T: Copy>(at: usize) -> T {
    // SAFETY: an address the caller checked is the title's (its image or an object it made).
    unsafe { std::ptr::read_unaligned(at as *const T) }
}

fn slot<F: Copy>(vtable: usize, offset: usize) -> F {
    // SAFETY: a function pointer the title stores in its vtable.
    unsafe { std::mem::transmute_copy(&read::<usize>(vtable + offset)) }
}

fn at<F: Copy>(base: usize, rva: usize) -> F {
    // SAFETY: a function of the title's 1.0.2.1 image (the caller's version check).
    unsafe { std::mem::transmute_copy(&(base + rva)) }
}

type EntryIndexFn = extern "C" fn(usize, *const u8) -> u16;
type Hash32Fn = extern "C" fn(usize, u32) -> u32;
type Hash64Fn = extern "C" fn(usize, u32) -> u64;
type TypeFn = extern "C" fn(usize, u32) -> u32;
type IsResourceFn = extern "C" fn(usize, u32) -> u8;
type ResourceInfoFn = extern "C" fn(usize, *mut u32, u32) -> usize;
type GetCollectionFn = extern "C" fn(usize, u32) -> usize;
type RegisterFn = extern "C" fn(*mut u32, u32) -> *mut u32;
type GetModuleFn = extern "C" fn(u32) -> usize;
type UsesHash64Fn = extern "C" fn(usize) -> u8;
type FindSlotFn = extern "C" fn(usize, *mut u32, *const LookupKey);
type MakeStrIndexFn = extern "C" fn(u32, *mut u32, u32) -> *mut u32;
type IsLoadedFn = extern "C" fn(u32) -> u8;
type SetObjectHandleFn = extern "C" fn(*mut u32, u32);
type SetResourceFlagFn = extern "C" fn(u32, u8);
type GetModuleSlotFn = extern "C" fn(usize, u32) -> *mut u8;
type RequestMapTypesFn = extern "C" fn(*mut MapTypesLookup, *const u32, *const u32, *const u16);
type GetHandleFn = extern "C" fn(*mut u32, u32);
type RegisterDependenciesFn = extern "C" fn(u32, u32, usize);

#[repr(C)]
struct LookupKey {
    kind: u32,
    pad: u32,
    hash: u64,
}

#[repr(C)]
struct MapTypesLookup {
    table: usize,
    capacity: u32,
    slot: u32,
    inserted: u8,
}

/// The loose-file collection, once the title made it.
fn raw_streamer(base: usize) -> Option<usize> {
    let instance: usize = read(base + RAW_STREAMER);
    (instance != 0 && read::<usize>(instance) == base + RAW_VTABLE).then_some(instance)
}

fn raw_meta(raw: usize, vtable: usize, index: u16) -> Option<Meta> {
    let handle = u32::from(index);
    let kind = slot::<TypeFn>(vtable, V_TYPE)(raw, handle);
    if kind >= NO_TYPE {
        return None;
    }
    Some(Meta {
        kind,
        hash32: slot::<Hash32Fn>(vtable, V_HASH32)(raw, handle),
        hash64: slot::<Hash64Fn>(vtable, V_HASH64)(raw, handle),
        resource: slot::<IsResourceFn>(vtable, V_IS_RESOURCE)(raw, handle) != 0,
        version: 0x100,
    })
}

/// The type, hashes and (with `version`) resource version of `handle`'s asset, from its
/// collection (an archive's for a packfile handle, RawStreamer's for a loose one).
fn collection_meta(base: usize, handle: u32, version: bool) -> Option<(Meta, usize)> {
    let registry: usize = read(base + COLLECTIONS);
    if registry == 0 {
        return None;
    }
    let col = at::<GetCollectionFn>(base, GET_COLLECTION)(registry, handle);
    if col == 0 {
        return None;
    }
    let vt: usize = read(col);
    if vt == 0 {
        return None;
    }
    let kind = slot::<TypeFn>(vt, V_TYPE)(col, handle);
    if kind >= NO_TYPE {
        return None;
    }
    let mut meta = Meta {
        kind,
        hash32: slot::<Hash32Fn>(vt, V_HASH32)(col, handle),
        hash64: slot::<Hash64Fn>(vt, V_HASH64)(col, handle),
        resource: false,
        version: 0x100,
    };
    if version {
        let pack = handle >> 16 != 0;
        let is_resource: usize = read(vt + V_IS_RESOURCE);
        let info: usize = read(vt + V_RESOURCE_INFO);
        let expected = if pack { (PACK_IS_RESOURCE, PACK_RESOURCE_INFO) } else { (RAW_IS_RESOURCE, RAW_RESOURCE_INFO) };
        if is_resource != base + expected.0 || info != base + expected.1 {
            return None;
        }
        if slot::<IsResourceFn>(vt, V_IS_RESOURCE)(col, handle) != 0 {
            let mut words = [0u32; 2];
            slot::<ResourceInfoFn>(vt, V_RESOURCE_INFO)(col, words.as_mut_ptr(), handle);
            // The title takes the version's nibbles from the virtual and physical size words.
            meta.resource = words[0] & 0x7FFF_FFF0 != 0;
            meta.version = ((words[0] & 0xF) << 4) | (words[1] & 0xF);
        }
    }
    Some((meta, col))
}

/// A model replaces a stock one only with the same hash and resource version (VISE).
fn same_model(stock: &Meta, loose: &Meta) -> bool {
    stock.kind == loose.kind && stock.hash64 != 0 && stock.hash64 == loose.hash64 && stock.resource && loose.resource && stock.version < 0x100 && stock.version == loose.version
}

/// Binds every pending file to a RawStreamer entry (on the mount or title thread). Once.
fn bind(base: usize) {
    if BOUND.load(Ordering::Acquire) || BINDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(raw) = raw_streamer(base) else {
        BINDING.store(false, Ordering::Release);
        return;
    };
    let vtable = base + RAW_VTABLE;
    let pending: Vec<(usize, String, String, String)> = {
        let guard = INDEX.read().unwrap_or_else(|e| e.into_inner());
        let Some(index) = guard.as_ref() else {
            BINDING.store(false, Ordering::Release);
            return;
        };
        index.entries.iter().enumerate().filter(|(_, e)| e.state == State::Pending).map(|(i, e)| (i, e.path.clone(), e.stem.clone(), e.ext.clone())).collect()
    };
    let mut results = Vec::with_capacity(pending.len());
    for (i, path, stem, ext) in pending {
        let mut c = raw_path(&path).into_bytes();
        c.push(0);
        let raw_index = slot::<EntryIndexFn>(vtable, V_ENTRY_INDEX)(raw, c.as_ptr());
        let outcome = if raw_index == NO_RAW {
            Err("the title's loose-file collection did not take it")
        } else {
            match raw_meta(raw, vtable, raw_index) {
                None => Err("not a streaming type the title knows"),
                Some(m) if m.hash32 == 0 && m.hash64 == 0 => Err("the title gives it no name hash"),
                Some(m) if !m.resource && (needs_resource(m.kind, &ext) || !plain_allowed(&ext, head(&path))) => {
                    Err("not read as a resource (unreadable RSC8 header)")
                }
                Some(_) if ext == "zmt" && runner_phone_screen(&path) => {
                    Err("a phone screen the runner puts its own dock and app frame in; the title's copy is kept")
                }
                Some(m) if mount_only(m.kind) => Err("maps and bounds are not taken"),
                Some(mut m) => {
                    if let Some(n) = number(&stem) {
                        m.hash32 = 0;
                        m.hash64 = n;
                    }
                    Ok((raw_index, m))
                }
            }
        };
        results.push((i, outcome));
    }
    let (mut ok, mut failed) = (0, 0);
    {
        let mut guard = INDEX.write().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = guard.as_mut() {
            for (i, outcome) in results {
                match outcome {
                    Ok((raw_index, m)) => {
                        let e = &mut index.entries[i];
                        (e.raw, e.kind, e.hash32, e.hash64, e.resource, e.state) = (raw_index, m.kind, m.hash32, m.hash64, m.resource, State::Bound);
                        let taken64 = m.hash64 != 0 && index.by64.contains_key(&(m.kind, m.hash64));
                        let taken32 = m.hash32 != 0 && index.by32.contains_key(&(m.kind, m.hash32));
                        if taken64 || (m.hash64 == 0 && taken32) {
                            index.entries[i].state = State::Failed;
                            tracing::debug!(path = index.entries[i].path, "mod stream: another file already stands for this asset");
                            failed += 1;
                            continue;
                        }
                        if m.hash64 != 0 {
                            index.by64.insert((m.kind, m.hash64), i);
                        }
                        if m.hash32 != 0 {
                            index.by32.entry((m.kind, m.hash32)).or_insert(i);
                        }
                        ok += 1;
                    }
                    Err(why) => {
                        index.entries[i].state = State::Failed;
                        failed += 1;
                        if WARNED.fetch_add(1, Ordering::Relaxed) < 20 {
                            tracing::warn!(path = index.entries[i].path, why, "mod stream: file not taken");
                        }
                    }
                }
            }
        }
    }
    tracing::info!(bound = ok, failed, "mod stream: files bound to the title's loose-file collection");
    BOUND.store(true, Ordering::Release);
    BINDING.store(false, Ordering::Release);
}

/// The registered slot of an asset: its local index and streaming index, or `None` before the
/// title made its streaming module.
fn find_slot(base: usize, kind: u32, hash32: u32, hash64: u64) -> Option<(u32, u32)> {
    let module = at::<GetModuleFn>(base, GET_MODULE)(kind);
    if module == 0 {
        return None;
    }
    let vt: usize = read(module);
    if vt == 0 {
        return None;
    }
    let base_index: u32 = read(module + M_BASE_INDEX);
    let key = if slot::<UsesHash64Fn>(vt, MV_USES_HASH64)(module) != 0 {
        LookupKey { kind: 4, pad: 0, hash: hash64 }
    } else {
        LookupKey { kind: 3, pad: 0, hash: u64::from(hash32) }
    };
    let mut local = NO_SLOT;
    slot::<FindSlotFn>(vt, MV_FIND_SLOT)(module, &mut local, &key);
    let mut str_index = NO_STR;
    if local != NO_SLOT {
        at::<MakeStrIndexFn>(base, MAKE_STR_INDEX)(base_index, &mut str_index, local);
    }
    Some((local, str_index))
}

fn set_state(i: usize, state: State, str_index: u32) {
    let mut guard = INDEX.write().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = guard.as_mut().and_then(|x| x.entries.get_mut(i)) {
        e.state = state;
        if str_index != NO_STR {
            e.str_index = str_index;
        }
    }
}

fn snapshot() -> Vec<Entry> {
    INDEX.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or_else(Vec::new, |x| x.entries.clone())
}

#[derive(Default, Debug)]
struct Summary {
    added: usize,
    late: usize,
    skipped_loaded: usize,
    types: usize,
    failed: usize,
    not_ready: usize,
}

/// Registers, replaces or skips bound files whose assets were not replaced at mount. With
/// `early`, only adds files of `addon` folders.
fn reconcile(base: usize, original: RegisterFn, early: bool) -> Summary {
    let mut s = Summary::default();
    for (i, e) in snapshot().into_iter().enumerate() {
        if e.state != State::Bound || e.raw == NO_RAW || (early && !e.early) || e.profile.as_deref().is_some_and(|p| !boot_wants(p)) {
            continue;
        }
        let Some((local, str_index)) = find_slot(base, e.kind, e.hash32, e.hash64) else {
            s.not_ready += 1;
            continue;
        };
        if local == NO_SLOT {
            if number(&e.stem).is_some() {
                if !early {
                    set_state(i, State::Failed, NO_STR);
                    s.failed += 1;
                    tracing::warn!(path = e.path, "mod stream: no stock asset of this type has this number");
                }
                continue;
            }
            let mut added = NO_STR;
            original(&mut added, u32::from(e.raw));
            if added < GAME_NO_STR {
                set_state(i, State::Added, added);
                s.added += 1;
            } else {
                set_state(i, State::Failed, NO_STR);
                s.failed += 1;
                tracing::warn!(path = e.path, "mod stream: the title did not register the added file");
            }
        } else if early || str_index == NO_STR {
            continue;
        } else if at::<IsLoadedFn>(base, IS_LOADED)(str_index) == 0 {
            // Its texture links stay the stock file's: the lookup is answered with that handle.
            let lookup = ORIGINAL_HANDLE.load(Ordering::Acquire);
            if lookup != 0 && usize::from(e.raw) < STOCK.len() {
                let mut stock = u32::MAX;
                // SAFETY: the title's handle lookup, its address read from the patched call.
                let get = unsafe { std::mem::transmute::<usize, GetHandleFn>(lookup) };
                get(&mut stock, str_index);
                if stock >> 16 != 0 && stock != u32::MAX {
                    STOCK[usize::from(e.raw)].store((u64::from(str_index) << 32) | u64::from(stock), Ordering::Release);
                    note_boot_in(i, str_index, stock);
                }
            }
            let mut copy = str_index;
            at::<SetObjectHandleFn>(base, SET_OBJECT_HANDLE)(&mut copy, u32::from(e.raw));
            at::<SetResourceFlagFn>(base, SET_RESOURCE_FLAG)(str_index, u8::from(e.resource));
            set_state(i, State::ReplacedLate, str_index);
            s.late += 1;
        } else {
            set_state(i, State::SkippedLoaded, str_index);
            s.skipped_loaded += 1;
            tracing::info!(path = e.path, "mod stream: already loaded when found; not replaced this session");
        }
    }
    s
}

enum TypesRequest {
    Requested,
    NotReady,
    Failed(String),
}

/// A permanent request for an added `.ztyp`, as the title's data-file loader makes one
/// (title+0x5807E81), so its archetypes load.
fn request_types(base: usize, str_index: u32) -> TypesRequest {
    if read::<usize>(base + STREAMING_MANAGER) == 0 {
        return TypesRequest::NotReady;
    }
    let module = at::<GetModuleFn>(base, GET_MODULE)(MAP_TYPES);
    if module == 0 {
        return TypesRequest::NotReady;
    }
    if module != base + MAP_TYPES_STORE {
        return TypesRequest::Failed(format!("the map-types store is not where expected ({module:#x})"));
    }
    let vt: usize = read(module);
    if vt != base + MAP_TYPES_VTABLE_FINAL && vt != base + MAP_TYPES_VTABLE {
        return TypesRequest::Failed(format!("the map-types store has an unexpected vtable {vt:#x}"));
    }
    let base_index: u32 = read(module + M_BASE_INDEX);
    let pool: u32 = read(module + M_POOL_ID);
    if str_index < base_index || str_index - base_index >= NO_SLOT {
        return TypesRequest::Failed(format!("streaming index {str_index} is outside the store"));
    }
    let store_index = ((pool & 0x3F) << 22) | (str_index - base_index);
    let slot_ptr = at::<GetModuleSlotFn>(base, GET_MODULE_SLOT)(module, store_index);
    if slot_ptr.is_null() {
        return TypesRequest::Failed("the store has no slot for it".into());
    }
    // SAFETY: the store's slot, as the title's loader marks it.
    unsafe { *slot_ptr.add(0xC) |= 1 };
    let flags: u16 = 2;
    let mut lookup = MapTypesLookup { table: 0, capacity: 0, slot: 0, inserted: 0xFF };
    at::<RequestMapTypesFn>(base, REQUEST_MAP_TYPES)(&mut lookup, &store_index, &str_index, &flags);
    if lookup.inserted <= 1 {
        TypesRequest::Requested
    } else {
        TypesRequest::Failed(format!("unexpected insert state {}", lookup.inserted))
    }
}

/// The detour of `RegisterStreamingFile(out, handle)`.
extern "C" fn register(out: *mut u32, handle: u32) -> *mut u32 {
    let original: RegisterFn = {
        let at = ORIGINAL.load(Ordering::Acquire);
        // SAFETY: the relay to the function as it was, stored before the hook went in.
        unsafe { std::mem::transmute::<usize, RegisterFn>(at) }
    };
    let base = BASE.load(Ordering::Relaxed);
    let pack = handle >> 16 != 0;
    if !pack || base == 0 {
        return original(out, handle);
    }
    if !BOUND.load(Ordering::Acquire) {
        bind(base);
    }
    if BOUND.load(Ordering::Acquire) && !EARLY_DONE.load(Ordering::Acquire) && !BINDING.swap(true, Ordering::AcqRel) {
        let s = reconcile(base, original, true);
        if s.not_ready == 0 {
            EARLY_DONE.store(true, Ordering::Release);
        }
        if s.added > 0 {
            tracing::info!(added = s.added, "mod stream: addon files registered at the first archive mount");
        }
        BINDING.store(false, Ordering::Release);
    }

    let mut effective = handle;
    let mut matched: Option<(usize, u16, u32, String)> = None;
    let mut stock_col = 0;
    if BOUND.load(Ordering::Acquire)
        && let Some((meta, _)) = collection_meta(base, handle, false)
    {
        let found = {
            let guard = INDEX.read().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(|x| {
                let i = (meta.hash64 != 0).then(|| x.by64.get(&(meta.kind, meta.hash64))).flatten().or_else(|| (meta.hash32 != 0).then(|| x.by32.get(&(meta.kind, meta.hash32))).flatten())?;
                let e = &x.entries[*i];
                // A file named after an asset's number is not mounted in its place: the mount
                // registers the file under its own name, so the stock asset would go missing
                // (Real Brands' shoes left peds without feet). `reconcile` swaps it in later.
                (e.raw != NO_RAW && e.state != State::Failed && number(&e.stem).is_none() && e.profile.as_deref().is_none_or(boot_wants)).then(|| (*i, e.raw, e.resource, e.path.clone()))
            })
        };
        if let Some((i, raw, resource, path)) = found {
            let stock = collection_meta(base, handle, true);
            if !resource && stock.is_some_and(|(m, _)| m.resource) {
                set_state(i, State::Failed, NO_STR);
                tracing::warn!(path, "mod stream: the stock asset is a resource and this file does not read as one");
            } else if meta.kind != DRAWABLE && !mount_only(meta.kind) {
                // Model dictionaries (the far `slod` ones too) and fragments name textures
                // outside themselves as a drawable does: they keep the stock file's links.
                stock_col = stock.map_or(0, |(_, col)| col);
                matched = Some((i, raw, meta.kind, path));
            } else if let (Some((s, col)), Some((l, _))) = (stock, collection_meta(base, u32::from(raw), true))
                && same_model(&s, &l)
            {
                stock_col = col;
                matched = Some((i, raw, meta.kind, path));
            } else {
                set_state(i, State::Failed, NO_STR);
                tracing::warn!(path, "mod stream: a model replaces a stock one only with the same hash and resource version");
            }
        }
    }
    if let Some((_, raw, _, _)) = &matched {
        effective = u32::from(*raw);
    }
    let result = original(out, effective);
    if let Some((i, raw, _, path)) = matched {
        let at_ptr = if out.is_null() { result } else { out };
        let assigned = if at_ptr.is_null() { NO_STR } else { read::<u32>(at_ptr as usize) };
        if assigned >= GAME_NO_STR {
            set_state(i, State::Failed, NO_STR);
            tracing::warn!(path, "mod stream: the mount gave the replacement an invalid streaming index");
            return result;
        }
        // The mount gives a loose file no texture links (its collection is not a packfile's),
        // so the title would never ask for the textures a replaced model draws with: it showed
        // them white until the near model's set came in. The stock file's links stand for it.
        if stock_col != 0 {
            STOCK[usize::from(raw)].store((u64::from(assigned) << 32) | u64::from(handle), Ordering::Release);
            at::<RegisterDependenciesFn>(base, REGISTER_DEPENDENCIES)(assigned, handle, stock_col);
        }
        set_state(i, State::Intercepted, assigned);
        note_boot_in(i, assigned, handle);
        tracing::debug!(path, handle = format_args!("{handle:#x}"), raw, assigned, "mod stream: replaced at mount");
    }
    result
}

/// The texture-dependency lookup's call: answers a replaced model's stock handle.
extern "C" fn dependency_handle(out: *mut u32, slot_index: u32) {
    let at = ORIGINAL_HANDLE.load(Ordering::Acquire);
    // SAFETY: the function the call named, its address taken from the call before patching.
    let original = unsafe { std::mem::transmute::<usize, GetHandleFn>(at) };
    original(out, slot_index);
    if out.is_null() {
        return;
    }
    // SAFETY: the title's out-parameter, just written by the original.
    let got = unsafe { *out } as usize;
    if got >= STOCK.len() {
        return;
    }
    let saved = STOCK[got].load(Ordering::Acquire);
    if (saved >> 32) as u32 == slot_index && (saved as u32) >> 16 != 0 {
        // SAFETY: as above.
        unsafe { *out = saved as u32 };
    }
}

fn tick(dt: f64) {
    let base = BASE.load(Ordering::Relaxed);
    {
        let mut wait = SYNC.lock().unwrap_or_else(|e| e.into_inner());
        *wait -= dt;
        if *wait > 0.0 {
            return;
        }
        *wait = 1.0;
    }
    if !BOUND.load(Ordering::Acquire) {
        bind(base);
        if !BOUND.load(Ordering::Acquire) {
            return;
        }
    }
    let entries = snapshot();
    if !entries.iter().any(|e| e.state == State::Bound || (e.state == State::Added && e.kind == MAP_TYPES)) {
        return;
    }
    if BINDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let original: RegisterFn = {
        let at = ORIGINAL.load(Ordering::Acquire);
        // SAFETY: as in `register`.
        unsafe { std::mem::transmute::<usize, RegisterFn>(at) }
    };
    let mut s = reconcile(base, original, false);
    switch_profiles(base);
    for (i, e) in snapshot().into_iter().enumerate() {
        if e.state != State::Added || e.kind != MAP_TYPES || e.str_index >= GAME_NO_STR {
            continue;
        }
        if !e.resource {
            set_state(i, State::Failed, NO_STR);
            s.failed += 1;
            continue;
        }
        match request_types(base, e.str_index) {
            TypesRequest::Requested => {
                set_state(i, State::RequestedTypes, NO_STR);
                s.types += 1;
            }
            TypesRequest::NotReady => s.not_ready += 1,
            TypesRequest::Failed(why) => {
                set_state(i, State::Failed, NO_STR);
                s.failed += 1;
                tracing::warn!(path = e.path, why, "mod stream: added archetypes not requested");
            }
        }
    }
    BINDING.store(false, Ordering::Release);
    if s.added + s.late + s.skipped_loaded + s.types + s.failed > 0 {
        let counts = counts();
        tracing::info!(
            added = s.added,
            replaced_late = s.late,
            skipped_loaded = s.skipped_loaded,
            archetypes_requested = s.types,
            failed = s.failed,
            replaced_at_mount = counts.get(&State::Intercepted).copied().unwrap_or(0),
            "mod stream: synced"
        );
    }
}

fn counts() -> HashMap<State, usize> {
    let mut map = HashMap::new();
    for e in snapshot() {
        *map.entry(e.state).or_insert(0) += 1;
    }
    map
}

/// Scans the mods' stream folders and, if any file is there, hooks the title's streaming
/// registration (before the title runs) and the script tick. `LARP_MOD_STREAM=0` turns it off.
pub fn start(base: usize) {
    if std::env::var("LARP_MOD_STREAM").is_ok_and(|v| v.trim() == "0") {
        tracing::info!("mod stream: off (LARP_MOD_STREAM=0)");
        return;
    }
    let dirs = stream_dirs();
    if dirs.is_empty() || base == 0 {
        return;
    }
    let (entries, skipped) = scan(&dirs);
    for s in skipped.iter().take(20) {
        tracing::warn!(file = s, "mod stream: file not taken");
    }
    if entries.is_empty() {
        return;
    }
    // SAFETY: inside the 1.0.2.1 image (the caller's version check); no title thread runs yet.
    let entry = unsafe { std::slice::from_raw_parts((base + REGISTER) as *const u8, REGISTER_ENTRY.len()) };
    if entry != REGISTER_ENTRY {
        tracing::warn!("mod stream: RegisterStreamingFile is not as expected; the mods' stream folders are not used");
        return;
    }
    let call = base + DEPENDENCY_CALL;
    // SAFETY: as above.
    let call_bytes: [u8; 5] = unsafe { std::ptr::read_unaligned(call as *const [u8; 5]) };
    let dependencies = call_bytes == DEPENDENCY_CALL_BYTES;
    if dependencies {
        let rel = i32::from_le_bytes(call_bytes[1..].try_into().unwrap());
        ORIGINAL_HANDLE.store((call + 5).wrapping_add_signed(rel as isize), Ordering::Release);
    }
    let files = entries.len();
    let boot_has = entries.iter().any(|e| e.profile.as_deref().is_some_and(boot_wants));
    larp_hle::phonelayout::set_dock(boot_profile().is_none() || boot_has);
    if let Some(id) = boot_profile() {
        tracing::info!(phone = id, own_files = boot_has, "mod stream: starting with the phone named last");
    }
    *INDEX.write().unwrap_or_else(|e| e.into_inner()) = Some(Index { entries, ..Index::default() });
    BASE.store(base, Ordering::Release);
    // SAFETY: the function's entry, its bytes checked above; three whole push instructions.
    if let Err(e) = unsafe { larp_loader::detour(base + REGISTER, &REGISTER_ENTRY[..6], &[], register as *const () as usize, &ORIGINAL) } {
        tracing::warn!(error = %e, "mod stream: RegisterStreamingFile not hooked; the mods' stream folders are not used");
        BASE.store(0, Ordering::Release);
        return;
    }
    if dependencies {
        // SAFETY: the call's bytes checked above; nothing of the title runs yet.
        if let Err(e) = unsafe { larp_loader::call_site(call, &DEPENDENCY_CALL_BYTES, dependency_handle as *const () as usize) } {
            ORIGINAL_HANDLE.store(0, Ordering::Release);
            tracing::warn!(error = %e, "mod stream: the texture-dependency lookup not hooked; replaced models may lose their textures");
        }
    } else {
        tracing::warn!("mod stream: the texture-dependency lookup is not as expected; replaced models may lose their textures");
    }
    larp_hle::script::on_tick(std::sync::Arc::new(tick));
    tracing::info!(files, folders = dirs.len(), skipped = skipped.len(), "mod stream: streaming registration hooked");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_profiles_come_from_their_folder() {
        assert_eq!(profile_of(Path::new(r"C:\m\stream\phone-iPhone_18_Pro\ui\a.zmt")).as_deref(), Some("iphone_18_pro"));
        assert_eq!(profile_of(Path::new(r"C:\m\stream\real-iphone\a.zmt")), None);
        assert_eq!(profile_of(Path::new(r"C:\m\stream\phone-\a.zmt")), None);
        assert!(for_phone("s23_ultra+pixel_8_pro", "pixel_8_pro"));
        assert!(!for_phone("s23_ultra+pixel_8_pro", "pixel_8"));
    }

    #[test]
    fn names_numbers_and_paths() {
        assert_eq!(number("0xeee9f6b752ffb582"), Some(0xeee9_f6b7_52ff_b582));
        assert_eq!(number("0xEEE9"), None);
        assert_eq!(number("prop_am_smartphone_01a"), None);
        assert!(ignored("readme", "") && ignored("notes", "txt") && !ignored("x", "zdr"));
        assert!(unchecked("zmap") && !unchecked("ztyp"));
        assert_eq!(raw_path(r"G:\mods\a.zdr"), r"xg:\mods\a.zdr");
        assert_eq!(raw_path(r"C:\mods\a.zdr"), r"C:\mods\a.zdr");
        assert!(needs_resource(0x10, "zdr") && !needs_resource(0x10, "bin"));
        // Phone screens are plain RBF0 .zmt data (VISE 1.2); a .zmt still has to be readable,
        // and anything that starts as a resource has to read as one.
        assert!(!needs_resource(0x10, "zmt"));
        assert!(plain_allowed("zmt", Some(*b"RBF0")) && plain_allowed("bin", None));
        assert!(!plain_allowed("zmt", Some(*b"RSC8")) && !plain_allowed("bin", Some(*b"RSC8")) && !plain_allowed("zmt", None));
        let m = |v| Meta { kind: DRAWABLE, hash32: 1, hash64: 9, resource: true, version: v };
        assert!(same_model(&m(0x29), &m(0x29)) && !same_model(&m(0x29), &m(0x28)) && !same_model(&m(0x100), &m(0x100)));
        assert_eq!(std::mem::size_of::<LookupKey>(), 16);
        assert_eq!(std::mem::offset_of!(MapTypesLookup, inserted), 0x10);
    }

    #[test]
    fn scan_skips_docs_and_unchecked_and_marks_addons() {
        let root = std::env::temp_dir().join(format!("larp-stream-{}", std::process::id()));
        let addon = root.join("addon");
        std::fs::create_dir_all(&addon).unwrap();
        for (dir, name) in [(&root, "readme.txt"), (&root, "a.zdr"), (&root, "b.zmap"), (&addon, "bigw.ztyp")] {
            std::fs::write(dir.join(name), b"RSC8").unwrap();
        }
        let (entries, skipped) = scan(std::slice::from_ref(&root));
        std::fs::remove_dir_all(&root).ok();
        let names: Vec<(&str, bool)> = entries.iter().map(|e| (e.stem.as_str(), e.early)).collect();
        assert_eq!(names, vec![("a", false), ("bigw", true)]);
        assert_eq!(skipped.len(), 1);
    }
}
