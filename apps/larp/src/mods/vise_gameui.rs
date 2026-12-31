//! [nvfix] What a VISE plugin with a phone app asks of VISE's core, answered by the runner:
//! `vise_core.dll`'s exports and its game UI table (VISE 1.2.1 `core/include/vise/game_ui.hpp`
//! `vise_gameui_api_v1`, `core_runtime.h`; MIT, letilav0).
//!
//! - **The core.** A plugin finds the core with `GetModuleHandleW(L"vise_core.dll")` and asks it
//!   for its exports by name. Its imports of both are ours (`super::xinput::bridge`): the core is
//!   the first VISE plugin's own module ([`stand_in`]), so a plugin that keeps its files beside
//!   the core keeps them beside itself, in the mods folder, and its exports of the core's names
//!   are ours ([`export`]).
//! - **The table.** The phone app (`larp_hle::modapp`, the dock's middle icon), pictures from RGBA
//!   ([`picture_rgba`]), script save data in the story saves (`larp_hle::modules::saveblobs`),
//!   the screen state and its holder. Every other entry says "not supported".
//! - **The phone's screen.** A plugin shows its app by drawing its pictures into a render target
//!   it puts on the phone in the player's hand. While the app's screen is up, those natives are
//!   answered here ([`native`]): the phone, its target and the sprites drawn into it are ours,
//!   and what is drawn is the live picture of the app's screen.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use larp_hle::modapp;
use larp_hle::modules::saveblobs;

const OK: i32 = 0;
const INVALID_ARG: i32 = 1;
const NOT_SUPPORTED: i32 = 3;
const OUT_OF_MEMORY: i32 = 5;
const NOT_FOUND: i32 = 6;
const UNAVAILABLE: i32 = 7;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A C string the plugin passes for this call.
fn text(p: *const c_char) -> Option<String> {
    // SAFETY: a NUL-terminated string the plugin owns for the call.
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

/// Writes `value` to the plugin's out slot, when it gave one.
fn put<T>(out: *mut T, value: T) {
    if !out.is_null() {
        // SAFETY: the plugin's out slot for this call.
        unsafe { out.write_unaligned(value) };
    }
}

// --- The core -----------------------------------------------------------------------------------

/// The module that is `vise_core.dll` to plugins (0: none yet).
static STAND_IN: AtomicUsize = AtomicUsize::new(0);

/// A VISE plugin was loaded at `module`: the first one stands in for the core.
pub fn stand_in(module: usize) {
    if STAND_IN.compare_exchange(0, module, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        tracing::info!("vise core: plugins find the core's exports in the runner");
    }
}

/// The module a plugin gets for `vise_core.dll`, if it asked for that one.
pub fn core_module(name: &[u8]) -> Option<usize> {
    let module = STAND_IN.load(Ordering::Acquire);
    (module != 0 && name.eq_ignore_ascii_case(b"vise_core.dll")).then_some(module)
}

/// The core's export `name`, when `module` is the core: ours, or 0 for one the runner has not.
pub fn export(module: usize, name: &[u8]) -> Option<usize> {
    if module == 0 || module != STAND_IN.load(Ordering::Acquire) || !name.starts_with(b"vise_core_") {
        return None;
    }
    Some(match name {
        b"vise_core_get_gameui_api" => get_gameui_api as *const () as usize,
        b"vise_core_get_status" => get_status as *const () as usize,
        b"vise_core_game_input_fallback_mode" => game_input_fallback_mode as *const () as usize,
        b"vise_core_note_game_input_fallback_suppressed" => note_game_input_fallback_suppressed as *const () as usize,
        _ => 0,
    })
}

/// The scripts folder: `scripts` beside the core.
fn scripts() -> Option<PathBuf> {
    Some(core_dir()?.join("scripts"))
}

/// The folder of the core's stand-in (the mods folder).
pub fn core_dir() -> Option<PathBuf> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    let module = STAND_IN.load(Ordering::Acquire);
    if module == 0 {
        return None;
    }
    let mut path = vec![0u16; 32768];
    // SAFETY: a loaded module and a buffer of the size given.
    let n = unsafe { GetModuleFileNameW(module as _, path.as_mut_ptr(), path.len() as u32) } as usize;
    if n == 0 || n >= path.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&path[..n])).parent()?.to_owned())
}

/// `vise_core_get_gameui_api`: the table copied, up to `size` bytes; its size field the bytes copied.
unsafe extern "C" fn get_gameui_api(out: *mut u8, size: u32) -> i32 {
    if out.is_null() || size < 8 {
        return 0;
    }
    let table = table();
    let n = (size as usize).min(size_of::<Table>());
    // SAFETY: the plugin's buffer of `size` bytes; ours is the table.
    unsafe {
        std::ptr::copy_nonoverlapping(std::ptr::from_ref(table).cast::<u8>(), out, n);
        out.cast::<u32>().write_unaligned(n as u32);
    }
    1
}

/// `vise_core_status_info_t`.
#[repr(C)]
struct Status {
    size: u32,
    state: i32,
    loaded_plugins: u32,
    failed_plugins: u32,
    matched_image_base: u64,
    tick_count: u64,
    luau_watch_active: u32,
    reserved: u32,
}

unsafe extern "C" fn get_status(out: *mut Status) -> i32 {
    // SAFETY: the plugin's struct, its size first.
    let Some(size) = (unsafe { out.as_ref() }).map(|s| s.size as usize) else { return 0 };
    if size < 24 {
        return 0;
    }
    let base = larp_hle::script::image_base() as u64;
    let status = Status {
        size: size.min(size_of::<Status>()) as u32,
        state: if base != 0 { 2 } else { 1 },
        loaded_plugins: 1,
        failed_plugins: 0,
        matched_image_base: base,
        tick_count: larp_hle::script::tick_count() as u64,
        luau_watch_active: 0,
        reserved: 0,
    };
    // SAFETY: at most the bytes the plugin said it has.
    unsafe { std::ptr::copy_nonoverlapping(std::ptr::from_ref(&status).cast::<u8>(), out.cast::<u8>(), status.size as usize) };
    1
}

/// Off: a plugin reads the pad through XInput, which the runner bridges to the host's pads.
extern "C" fn game_input_fallback_mode() -> i32 {
    2
}

extern "C" fn note_game_input_fallback_suppressed() {}

// --- The table -----------------------------------------------------------------------------------

/// The function entries after the header, to `settings_row_needs` (0x3B0).
const SLOTS: usize = (0x3B8 - 0x18) / 8;

#[repr(C)]
struct Table {
    size: u32,
    version: u32,
    available: u32,
    reserved: u32,
    ctx: *mut c_void,
    slots: [usize; SLOTS],
}
// SAFETY: function addresses and a context that is never written through.
unsafe impl Sync for Table {}
unsafe impl Send for Table {}

const _: () = assert!(size_of::<Table>() == 0x3B8);

unsafe extern "C" fn unsupported() -> i32 {
    NOT_SUPPORTED
}

fn table() -> &'static Table {
    static TABLE: std::sync::OnceLock<Table> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut slots = [unsupported as *const () as usize; SLOTS];
        let mut set = |offset: usize, f: usize| slots[(offset - 0x18) / 8] = f;
        set(0x18, status as *const () as usize);
        set(0x40, prompt_show as *const () as usize);
        set(0x48, prompt_pressed as *const () as usize);
        set(0x50, prompt_hide as *const () as usize);
        set(0x2B0, prompt_show_for as *const () as usize);
        set(0x2B8, prompt_shown as *const () as usize);
        set(0x90, phone_app_add as *const () as usize);
        set(0x98, phone_app_remove as *const () as usize);
        set(0x120, picture_load as *const () as usize);
        set(0x128, picture_release as *const () as usize);
        set(0x150, phone_is_open as *const () as usize);
        set(0x180, phone_app_poll as *const () as usize);
        set(0x1A0, save_data_get as *const () as usize);
        set(0x1A8, save_data_set as *const () as usize);
        set(0x238, phone_selected_app as *const () as usize);
        set(0x250, picture_rgba as *const () as usize);
        set(0x278, phone_screen_state as *const () as usize);
        set(0x280, phone_overlay_set as *const () as usize);
        set(0x2F0, save_data_reset as *const () as usize);
        set(0x390, sprite_budget as *const () as usize);
        // A plugin checks the context is there (it passes it back to each entry; ours ignore it).
        static CONTEXT: u8 = 0;
        let ctx = (&raw const CONTEXT).cast_mut().cast();
        Table { size: size_of::<Table>() as u32, version: 1, available: 1, reserved: 0, ctx, slots }
    })
}

unsafe extern "C" fn status(_: *mut c_void, out: *mut *const c_char) -> i32 {
    put(out, c"larp runner: phone app, pictures, save data".as_ptr());
    OK
}

// --- Prompts: the title's prompt manager, as VISE makes them (`larp_hle::script::vise_own`) --------------

use larp_hle::script::vise_own;

fn status_of(r: Result<(), i32>) -> i32 {
    r.err().unwrap_or(vise_own::status::OK)
}

unsafe extern "C" fn prompt_show(_: *mut c_void, desc: *const c_char, out: *mut u32) -> i32 {
    unsafe { prompt_show_for(std::ptr::null_mut(), desc, vise_own::PROMPT_CONTEXT_A, out) }
}

unsafe extern "C" fn prompt_show_for(_: *mut c_void, desc: *const c_char, action: u32, out: *mut u32) -> i32 {
    if out.is_null() {
        return INVALID_ARG;
    }
    put(out, 0u32);
    let r = vise_own::prompt_show(desc.cast(), action);
    if let Ok(id) = r {
        put(out, id);
    }
    status_of(r.map(drop))
}

unsafe extern "C" fn prompt_pressed(_: *mut c_void, id: u32, out: *mut i32) -> i32 {
    if out.is_null() {
        return INVALID_ARG;
    }
    let r = vise_own::prompt_pressed(id);
    put(out, r.unwrap_or(false) as i32);
    status_of(r.map(drop))
}

unsafe extern "C" fn prompt_hide(_: *mut c_void, id: u32) -> i32 {
    status_of(vise_own::prompt_hide(id))
}

unsafe extern "C" fn prompt_shown(_: *mut c_void, id: u32, out: *mut i32) -> i32 {
    if out.is_null() {
        return INVALID_ARG;
    }
    let r = vise_own::prompt_shown(id);
    put(out, r.unwrap_or(false) as i32);
    status_of(r.map(drop))
}

unsafe extern "C" fn phone_app_add(_: *mut c_void, name: *const c_char, label: *const c_char, icon: u64, out: *mut u32) -> i32 {
    let (Some(name), Some(label)) = (text(name), text(label)) else { return INVALID_ARG };
    if name.is_empty() || icon == 0 {
        return INVALID_ARG;
    }
    let registered = modapp::name();
    if !registered.is_empty() && registered != name {
        tracing::warn!(name, registered, "vise game ui: the phone's dock has room for one mod's app");
        return OUT_OF_MEMORY;
    }
    put(out, modapp::register(&name, &label));
    OK
}

unsafe extern "C" fn phone_app_remove(_: *mut c_void, id: u32) -> i32 {
    if modapp::remove(id) { OK } else { NOT_FOUND }
}

unsafe extern "C" fn phone_is_open(_: *mut c_void, out: *mut i32) -> i32 {
    if out.is_null() {
        return INVALID_ARG;
    }
    put(out, modapp::open() as i32);
    OK
}

unsafe extern "C" fn phone_app_poll(_: *mut c_void, id: u32, out: *mut u32) -> i32 {
    match modapp::poll(id) {
        Some(launched) => {
            put(out, if launched { id } else { 0 });
            OK
        }
        None => {
            put(out, 0);
            NOT_FOUND
        }
    }
}

unsafe extern "C" fn phone_selected_app(_: *mut c_void, _: *mut c_void) -> i32 {
    NOT_FOUND
}

/// `vise_gameui_phone_state_v1`.
#[repr(C)]
struct PhoneState {
    size: u32,
    home_active: u32,
    home_fill_active: u32,
    native_overlay_busy: u32,
    focused_app_id: u32,
    focused_app_kind: u32,
    focused_tile_id: u32,
    focused_slot: i32,
    home_fill_generation: u64,
    home_clear_generation: u64,
    home_change_generation: u64,
    overlay_token: u32,
    reserved: u32,
    overlay_label: [u8; 64],
}

unsafe extern "C" fn phone_screen_state(_: *mut c_void, out: *mut PhoneState) -> i32 {
    // SAFETY: the plugin's struct, its size first.
    let Some(size) = (unsafe { out.as_ref() }).map(|s| s.size as usize) else { return INVALID_ARG };
    if size < size_of::<PhoneState>() {
        return INVALID_ARG;
    }
    let s = modapp::state();
    let state = PhoneState {
        size: size_of::<PhoneState>() as u32,
        home_active: s.home as u32,
        home_fill_active: 0,
        native_overlay_busy: (s.token != 0) as u32,
        focused_app_id: 0,
        focused_app_kind: if s.token != 0 { 2 } else { 0 },
        focused_tile_id: 0,
        focused_slot: -1,
        home_fill_generation: 1,
        home_clear_generation: 0,
        home_change_generation: s.changes,
        overlay_token: s.token,
        reserved: 0,
        overlay_label: [0; 64],
    };
    put(out, state);
    OK
}

unsafe extern "C" fn phone_overlay_set(_: *mut c_void, token: u32, active: i32, _label: *const c_char) -> i32 {
    match modapp::overlay(token, active != 0) {
        Ok(()) => OK,
        Err(modapp::Refused::Closed) => UNAVAILABLE,
        Err(modapp::Refused::Held) => {
            if active != 0 {
                UNAVAILABLE
            } else {
                NOT_FOUND
            }
        }
    }
}

/// `vise_gameui_sprite_budget_v1`: no count is kept here.
#[repr(C)]
struct SpriteBudget {
    size: u32,
    frame: u32,
    current: u32,
    peak: u32,
    cap: u32,
    warn_at: u32,
    other: u32,
}

unsafe extern "C" fn sprite_budget(_: *mut c_void, out: *mut SpriteBudget) -> i32 {
    if out.is_null() {
        return INVALID_ARG;
    }
    put(out, SpriteBudget { size: size_of::<SpriteBudget>() as u32, frame: 0, current: 0, peak: 0, cap: 400, warn_at: 360, other: 0 });
    OK
}

// --- Save data -----------------------------------------------------------------------------------

fn refused(r: saveblobs::Refused) -> i32 {
    match r {
        saveblobs::Refused::BadName => INVALID_ARG,
        saveblobs::Refused::TooMany | saveblobs::Refused::TooLarge => OUT_OF_MEMORY,
        saveblobs::Refused::Stale => NOT_FOUND,
    }
}

unsafe extern "C" fn save_data_get(
    _: *mut c_void,
    name: *const c_char,
    generation: *mut u64,
    buffer: *mut u8,
    capacity: u32,
    size: *mut u32,
    present: *mut i32,
) -> i32 {
    let Some(name) = text(name) else { return INVALID_ARG };
    let got = match larp_hle::modules::xgamesave::mod_blob(&name) {
        Ok(g) => g,
        Err(r) => return refused(r),
    };
    put(generation, got.generation);
    put(size, got.data.len() as u32);
    put(present, got.present.map_or(-1, i32::from));
    if got.data.len() > capacity as usize || (buffer.is_null() && !got.data.is_empty()) {
        return OUT_OF_MEMORY;
    }
    if !got.data.is_empty() {
        // SAFETY: the plugin's buffer of `capacity` bytes, checked above.
        unsafe { std::ptr::copy_nonoverlapping(got.data.as_ptr(), buffer, got.data.len()) };
    }
    OK
}

unsafe extern "C" fn save_data_set(_: *mut c_void, name: *const c_char, generation: u64, data: *const u8, size: u32) -> i32 {
    let Some(name) = text(name) else { return INVALID_ARG };
    if data.is_null() && size != 0 {
        return INVALID_ARG;
    }
    let bytes = if size == 0 {
        &[][..]
    } else {
        // SAFETY: the plugin passes `size` bytes.
        unsafe { std::slice::from_raw_parts(data, size as usize) }
    };
    match saveblobs::set(&name, generation, bytes) {
        Ok(()) => OK,
        Err(r) => refused(r),
    }
}

unsafe extern "C" fn save_data_reset(_: *mut c_void, generation: *mut u64) -> i32 {
    put(generation, saveblobs::reset());
    OK
}

// --- Pictures ------------------------------------------------------------------------------------

/// A picture of the plugin's: tight RGBA rows (none for a file's, which only names an icon).
struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn pictures() -> MutexGuard<'static, HashMap<u64, Arc<Picture>>> {
    static P: std::sync::OnceLock<Mutex<HashMap<u64, Arc<Picture>>>> = std::sync::OnceLock::new();
    lock(P.get_or_init(Default::default))
}

/// A picture's key: the low half of MurmurHash3 x64-128 of its name, seed 0, as VISE has it.
pub fn picture_key(name: &str) -> u64 {
    murmur3_x64_128(name.as_bytes(), 0).0
}

fn murmur3_x64_128(data: &[u8], seed: u64) -> (u64, u64) {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    let fmix = |mut k: u64| {
        k ^= k >> 33;
        k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^= k >> 33;
        k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    };
    let (mut h1, mut h2) = (seed, seed);
    let blocks = data.chunks_exact(16);
    let tail = blocks.remainder();
    for b in blocks {
        let k1 = u64::from_le_bytes(b[..8].try_into().expect("8 bytes"));
        let k2 = u64::from_le_bytes(b[8..].try_into().expect("8 bytes"));
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let (mut k1, mut k2) = (0u64, 0u64);
    for (i, &b) in tail.iter().enumerate() {
        if i < 8 {
            k1 |= u64::from(b) << (8 * i);
        } else {
            k2 |= u64::from(b) << (8 * (i - 8));
        }
    }
    if tail.len() > 8 {
        h2 ^= k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    }
    if !tail.is_empty() {
        h1 ^= k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    }
    let len = data.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    (h1, h2)
}

/// A picture file in the scripts folder: only its key is kept (the dock's icon is drawn from the
/// player's own file, `larp_hle::phonelayout::dock_icon`).
unsafe extern "C" fn picture_load(_: *mut c_void, path: *const c_char, name: *const c_char, out: *mut u64) -> i32 {
    let Some(relative) = text(path) else { return INVALID_ARG };
    let relative = PathBuf::from(relative.replace('/', "\\"));
    let inside = relative.components().all(|c| matches!(c, std::path::Component::Normal(_)));
    let image = relative
        .extension()
        .is_some_and(|e| ["png", "jpg", "jpeg", "bmp", "gif"].iter().any(|x| e.eq_ignore_ascii_case(x)));
    if !inside || !image {
        return INVALID_ARG;
    }
    let Some(file) = scripts().map(|s| s.join(&relative)) else { return UNAVAILABLE };
    if !file.is_file() {
        tracing::warn!(path = %file.display(), "vise game ui: no such picture");
        return NOT_FOUND;
    }
    let name = text(name).filter(|n| !n.is_empty()).unwrap_or_else(|| {
        relative.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    });
    let key = picture_key(&name);
    pictures().insert(key, Arc::new(Picture { width: 0, height: 0, rgba: Vec::new() }));
    put(out, key);
    OK
}

unsafe extern "C" fn picture_release(_: *mut c_void, key: u64) -> i32 {
    if pictures().remove(&key).is_some() { OK } else { NOT_FOUND }
}

unsafe extern "C" fn picture_rgba(
    _: *mut c_void,
    name: *const c_char,
    width: u32,
    height: u32,
    pixels: *const u8,
    len: usize,
    out: *mut u64,
) -> i32 {
    let Some(name) = text(name).filter(|n| !n.is_empty()) else { return INVALID_ARG };
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || pixels.is_null() {
        return INVALID_ARG;
    }
    let bytes = width as usize * height as usize * 4;
    if len < bytes {
        return INVALID_ARG;
    }
    // SAFETY: the plugin's `len` bytes, at least `bytes`.
    let rgba = unsafe { std::slice::from_raw_parts(pixels, bytes) }.to_vec();
    let key = picture_key(&name);
    pictures().insert(key, Arc::new(Picture { width, height, rgba }));
    put(out, key);
    OK
}

// --- The phone's screen --------------------------------------------------------------------------

mod hashes {
    pub const PHONE_MODEL: u64 = 0xC9C4_698B_3094_82AE; // MOBILE::_GET_MOBILE_PHONE_MODEL_FOR_PED
    pub const RIGHT_HAND: u64 = 0x562E_4C2A_72A2_0A2F; // ENTITY::_GET_ENTITY_ATTACHED_TO_PED_RIGHT_HAND
    pub const LEFT_HAND: u64 = 0xECDA_45FE_2912_BC38; // ENTITY::_GET_ENTITY_ATTACHED_TO_PED_LEFT_HAND
    pub const MODEL: u64 = 0x6DEF_2C9A_2589_560C; // ENTITY::GET_ENTITY_MODEL
    pub const EXISTS: u64 = 0xD1F0_E988_2BD4_2914; // ENTITY::DOES_ENTITY_EXIST
    pub const TARGET_ID: u64 = 0x05DB_53CE_80F9_4EE6; // HUD::_GET_ENTITY_RENDER_TARGET_ID
    pub const ALLOCATE: u64 = 0x1C97_BB4B_5767_1734; // GRAPHICS::_ALLOCATE_RENDER_TARGET
    pub const UPDATE_ON_ENTITY: u64 = 0x8322_B519_6D98_C143; // GRAPHICS::_UPDATE_RENDER_TARGET_ON_ENTITY
    pub const SET_RENDER_ID: u64 = 0xD72A_98A8_1AAF_321E; // HUD::SET_TEXT_RENDER_ID
    pub const SCRIPT_SPRITE: u64 = 0x9F47_B86C_D5A2_8148; // the script sprite with UVs (VISE ui_kit_draw)
    pub const SPRITE_WITH_UV: u64 = 0x8D4D_B9B0_A2CE_7065; // GRAPHICS::_DRAW_SPRITE_WITH_UV
}

/// The phone in the player's hand while the app's screen is up, its model, the screen's own
/// target and the target the plugin draws into.
const PHONE: [u64; 2] = [0x4C58_5048_4F4E_4501, 0x4C58];
const OUR_MODEL: u64 = 0x4C58_5048;
const STOCK_TARGET: u64 = 0x4C58_0100;
const OUR_TARGET: u64 = 0x4C58_0101;

/// One sprite drawn into our target: its picture, its centre and size on the target (0 to 1),
/// and the part of the picture (`u0, v0, u1, v1`).
#[derive(Clone, PartialEq)]
struct Drawn {
    key: u64,
    place: [f32; 4],
    uv: [f32; 4],
}

#[derive(Default)]
struct Screen {
    /// Our target is on the phone.
    bound: bool,
    /// Sprites go to our target now.
    drawing: bool,
    drawn: Vec<Drawn>,
    /// What the screen shows.
    shown: Vec<Drawn>,
    canvas: Vec<u8>,
}

static SCREEN: Mutex<Option<Screen>> = Mutex::new(None);

fn f(w: u64) -> f32 {
    f32::from_bits(w as u32)
}

/// Native `hash` answered here while the app's screen is up: its status, its results written.
pub fn native(hash: u64, args: &[u64], returns: &mut [u64; 4]) -> Option<i32> {
    use hashes::*;
    let open = modapp::open();
    let ours = |a: &[u64]| a.len() >= 2 && a[..2] == PHONE;
    let mut g = lock(&SCREEN);
    let screen = g.get_or_insert_with(Screen::default);
    if !open {
        *screen = Screen { canvas: std::mem::take(&mut screen.canvas), ..Default::default() };
    }
    let answer = |returns: &mut [u64; 4], words: &[u64]| {
        *returns = [0; 4];
        returns[..words.len()].copy_from_slice(words);
        Some(OK)
    };
    match hash {
        PHONE_MODEL if open => answer(returns, &[OUR_MODEL]),
        RIGHT_HAND if open => answer(returns, &PHONE),
        LEFT_HAND if open => answer(returns, &[0, 0]),
        MODEL if ours(args) => answer(returns, &[OUR_MODEL]),
        EXISTS if ours(args) => answer(returns, &[1]),
        TARGET_ID if ours(args) => answer(returns, &[if screen.bound { OUR_TARGET } else { STOCK_TARGET }]),
        ALLOCATE if open => answer(returns, &[OUR_TARGET]),
        UPDATE_ON_ENTITY if ours(args) => {
            screen.bound = args.get(3) == Some(&OUR_TARGET);
            answer(returns, &[1])
        }
        SET_RENDER_ID if args.first() == Some(&OUR_TARGET) => {
            screen.drawing = open;
            screen.drawn.clear();
            answer(returns, &[])
        }
        SET_RENDER_ID if screen.drawing => {
            screen.drawing = false;
            let drawn = std::mem::take(&mut screen.drawn);
            if !drawn.is_empty() && drawn != screen.shown {
                present(screen, drawn);
            }
            None // the title's own target set too
        }
        SCRIPT_SPRITE | SPRITE_WITH_UV if screen.drawing => {
            if hash == SCRIPT_SPRITE && args.len() >= 15 {
                screen.drawn.push(Drawn {
                    key: args[0],
                    place: [f(args[2]), f(args[3]), f(args[4]), f(args[5])],
                    uv: [f(args[11]), f(args[12]), f(args[13]), f(args[14])],
                });
            }
            answer(returns, &[])
        }
        _ => None,
    }
}

/// The sprites drawn this frame made the app's screen's picture.
fn present(screen: &mut Screen, drawn: Vec<Drawn>) {
    const W: usize = larp_hle::phonelayout::W as usize;
    const H: usize = larp_hle::phonelayout::H as usize;
    screen.canvas.resize(W * H * 4, 0);
    let all = pictures();
    for d in &drawn {
        let Some(p) = all.get(&d.key).filter(|p| !p.rgba.is_empty()) else { continue };
        let [cx, cy, w, h] = d.place;
        let (x0, y0) = (((cx - w / 2.0) * W as f32).round() as i64, ((cy - h / 2.0) * H as f32).round() as i64);
        let (x1, y1) = (((cx + w / 2.0) * W as f32).round() as i64, ((cy + h / 2.0) * H as f32).round() as i64);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let [u0, v0, u1, v1] = d.uv;
        let (pw, ph) = (p.width as f32, p.height as f32);
        for y in y0.max(0)..y1.min(H as i64) {
            let v = v0 + (y as f32 + 0.5 - y0 as f32) / (y1 - y0) as f32 * (v1 - v0);
            let sy = (v * ph - 0.5).clamp(0.0, ph - 1.0);
            let (ya, fy) = (sy.floor() as usize, sy.fract());
            let yb = (ya + 1).min(p.height as usize - 1);
            for x in x0.max(0)..x1.min(W as i64) {
                let u = u0 + (x as f32 + 0.5 - x0 as f32) / (x1 - x0) as f32 * (u1 - u0);
                let sx = (u * pw - 0.5).clamp(0.0, pw - 1.0);
                let (xa, fx) = (sx.floor() as usize, sx.fract());
                let xb = (xa + 1).min(p.width as usize - 1);
                let at = |xx: usize, yy: usize, c: usize| f32::from(p.rgba[(yy * p.width as usize + xx) * 4 + c]);
                let o = (y as usize * W + x as usize) * 4;
                // RGBA in, BGRA out.
                for (c, to) in [(2, 0), (1, 1), (0, 2), (3, 3)] {
                    let top = at(xa, ya, c) * (1.0 - fx) + at(xb, ya, c) * fx;
                    let bottom = at(xa, yb, c) * (1.0 - fx) + at(xb, yb, c) * fx;
                    screen.canvas[o + to] = (top * (1.0 - fy) + bottom * fy).round() as u8;
                }
            }
        }
    }
    drop(all);
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(sprites = drawn.len(), "vise game ui: the mod's app's first picture on the phone"));
    modapp::present(W as u32, H as u32, &screen.canvas);
    screen.shown = drawn;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn murmur_matches_the_reference() {
        // MurmurHash3_x64_128 with seed 0: "" and the pangram (its digest 6c1b07bc7bbc4be3...,
        // little-endian), from the reference implementation.
        assert_eq!(murmur3_x64_128(b"", 0), (0, 0));
        assert_eq!(murmur3_x64_128(b"The quick brown fox jumps over the lazy dog", 0).0, 0xe34b_bc7b_bc07_1b6c);
    }

    #[test]
    fn the_table_has_the_phone_entries_a_plugin_needs() {
        let t = table();
        assert_eq!((t.size, t.version), (0x3B8, 1));
        assert!(!t.ctx.is_null(), "a plugin refuses a table without its context");
        let slot = |o: usize| t.slots[(o - 0x18) / 8];
        let stub = unsupported as *const () as usize;
        for o in [0x90, 0x98, 0x128, 0x150, 0x180, 0x1A0, 0x1A8, 0x250, 0x278, 0x280] {
            assert_ne!(slot(o), stub, "{o:#x}");
        }
        assert_eq!(slot(0x20), stub);
        assert_eq!(size_of::<PhoneState>(), 128);
    }
}
