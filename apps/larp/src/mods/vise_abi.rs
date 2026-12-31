//! [nvfix] A mod built as a VISE plugin (an `.asi` that exports `vise_plugin_init`), run by the
//! runner itself, without VISE: the drift smoke mod (`fumee_drift.asi`). VISE 1.1.0 (MIT,
//! letilav0) is the manual: `sdk/include/vise.h` gives the host table a plugin is handed.
//!
//! What a plugin gets here: its log, ticks on the title's script thread, the title's natives by
//! hash and by name (`larp_hle::script`, VISE 1.2.1's native map), the title image's identity,
//! event subscriptions (taken; no event is sent), and VISE's core with its game UI table for a
//! phone app (`super::vise_gameui`). The rest of the table (VISE's menu, overlay, pause rows,
//! hooks) says "not supported", so such a plugin keeps out of the runner's own pause menu and
//! overlay.
//!
//! The mod's `.asi` is loaded with the other mods (`mods::load_mod`), which only notes its entry;
//! [`start`] calls it once the title is mapped and the interpreter is hooked.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const ABI_MAJOR: u16 = 1;
const ABI_MINOR: u16 = 11;

const OK: i32 = 0;
const INVALID_ARG: i32 = 1;
const ABI_MISMATCH: i32 = 2;
const NOT_SUPPORTED: i32 = 3;
const NOT_FOUND: i32 = 6;
const UNAVAILABLE: i32 = 7;

#[repr(C)]
#[derive(Clone, Copy)]
struct StrView {
    data: *const u8,
    len: usize,
}

impl StrView {
    fn text(&self) -> String {
        if self.data.is_null() || self.len == 0 {
            return String::new();
        }
        // SAFETY: a borrowed view the plugin passes for this call.
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(self.data, self.len) }).into_owned()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Handle {
    id: u32,
    generation: u32,
}

#[repr(C)]
struct NativeCtx {
    size: u32,
    arg_count: u32,
    return_count: u32,
    flags: u32,
    args: [u64; 32],
    returns: [u64; 4],
}

#[repr(C)]
struct ImageInfo {
    size: u32,
    coff_timestamp: u32,
    base_address: u64,
    image_size: u64,
    build: StrView,
}

#[repr(C)]
struct PluginInfo {
    size: u32,
    abi_major: u16,
    abi_minor: u16,
    name: StrView,
    version: StrView,
    author: StrView,
}

type TickFn = unsafe extern "C" fn(user: *mut c_void, dt: f64);
type Unsupported = unsafe extern "C" fn() -> i32;

/// `vise_host_api_v1` (ABI 1.10; its last slot came in 1.7).
#[repr(C)]
struct Host {
    size: u32,
    abi_major: u16,
    abi_minor: u16,
    ctx: *mut c_void,
    log: unsafe extern "C" fn(*mut c_void, i32, StrView),
    register_tick: unsafe extern "C" fn(*mut c_void, Option<TickFn>, *mut c_void, *mut Handle) -> i32,
    unregister_tick: unsafe extern "C" fn(*mut c_void, Handle) -> i32,
    query_capability: unsafe extern "C" fn(*mut c_void, StrView, *mut i32) -> i32,
    register_ui: Unsupported,
    unregister_ui: Unsupported,
    invoke_native: unsafe extern "C" fn(*mut c_void, u64, *mut NativeCtx) -> i32,
    invoke_interface: Unsupported,
    resolve_native_name: unsafe extern "C" fn(*mut c_void, StrView, *mut u64) -> i32,
    is_menu_open: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
    target_image: unsafe extern "C" fn(*mut c_void, *mut ImageInfo) -> i32,
    subscribe_event: unsafe extern "C" fn(*mut c_void, StrView, *const c_void, *mut c_void, *mut Handle) -> i32,
    unsubscribe_event: unsafe extern "C" fn(*mut c_void, Handle) -> i32,
    emit_event: unsafe extern "C" fn(*mut c_void, StrView, StrView, u32) -> i32,
    register_script: Unsupported,
    unregister_script: Unsupported,
    script_wait: Unsupported,
    register_hud: Unsupported,
    unregister_hud: Unsupported,
    register_key: Unsupported,
    unregister_key: Unsupported,
    register_pause_entry: Unsupported,
    unregister_pause_entry: Unsupported,
    set_pause_page_active: Unsupported,
    return_to_pause_entry: Unsupported,
    register_hook: Unsupported,
    unregister_hook: Unsupported,
    read_log: Unsupported,
}
// SAFETY: function pointers and a context pointer that is never dereferenced as shared data.
unsafe impl Sync for Host {}
unsafe impl Send for Host {}

/// One plugin: its file name, as the log names it.
struct Plugin {
    name: String,
}

fn plugins() -> &'static Mutex<Vec<Plugin>> {
    static P: OnceLock<Mutex<Vec<Plugin>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Vec::new()))
}

fn plugin_name(ctx: *mut c_void) -> String {
    let i = ctx as usize;
    plugins().lock().ok().and_then(|p| p.get(i.wrapping_sub(1)).map(|p| p.name.clone())).unwrap_or_else(|| "plugin".into())
}

/// `vise.log` beside the first VISE plugin: the plugins' starts and all their messages, so a
/// plugin's trouble can be read after the play log has moved on.
pub(super) fn file_log(line: &str) {
    use std::io::Write;
    static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
    static DIR: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    let Some(dir) = DIR.get_or_init(|| super::vise_gameui::core_dir()) else { return };
    let mut file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if file.is_none() {
        *file = std::fs::File::create(dir.join("vise.log")).ok();
    }
    if let Some(f) = file.as_mut() {
        let _ = writeln!(f, "{} {line}", elapsed());
        let _ = f.flush();
    }
}

/// Seconds since the first line, for `vise.log`.
fn elapsed() -> String {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    format!("{:>9.3}", START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64())
}

unsafe extern "C" fn log(ctx: *mut c_void, level: i32, message: StrView) {
    let name = plugin_name(ctx);
    let text = message.text();
    file_log(&format!("[{name}] {level} {text}"));
    match level {
        4 => tracing::error!(plugin = %name, "{text}"),
        3 => tracing::warn!(plugin = %name, "{text}"),
        0 | 1 => tracing::debug!(plugin = %name, "{text}"),
        _ => tracing::info!(plugin = %name, "{text}"),
    }
}

/// Tick ids of ours by handle id.
static NEXT_HANDLE: AtomicUsize = AtomicUsize::new(1);

fn tick_ids() -> &'static Mutex<Vec<(u32, u64)>> {
    static T: OnceLock<Mutex<Vec<(u32, u64)>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(Vec::new()))
}

unsafe extern "C" fn register_tick(_: *mut c_void, f: Option<TickFn>, user: *mut c_void, out: *mut Handle) -> i32 {
    let Some(f) = f else { return INVALID_ARG };
    let user = user as usize;
    // SAFETY: the plugin's callback with its own user pointer, as VISE calls it (on the script thread).
    let id = larp_hle::script::on_tick(Arc::new(move |dt| unsafe { f(user as *mut c_void, dt) }));
    let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed) as u32;
    if let Ok(mut t) = tick_ids().lock() {
        t.push((handle, id));
    }
    if !out.is_null() {
        // SAFETY: the plugin's out slot.
        unsafe { out.write(Handle { id: handle, generation: 1 }) };
    }
    OK
}

unsafe extern "C" fn unregister_tick(_: *mut c_void, handle: Handle) -> i32 {
    let Ok(mut t) = tick_ids().lock() else { return UNAVAILABLE };
    match t.iter().position(|(h, _)| *h == handle.id) {
        Some(i) => {
            let (_, id) = t.remove(i);
            larp_hle::script::remove_tick(id);
            OK
        }
        None => NOT_FOUND,
    }
}

unsafe extern "C" fn query_capability(_: *mut c_void, name: StrView, out: *mut i32) -> i32 {
    if out.is_null() {
        return INVALID_ARG;
    }
    let present = matches!(name.text().as_str(), "natives" | "script_tick") && larp_hle::script::installed();
    // SAFETY: the plugin's out slot.
    unsafe { out.write(present as i32) };
    OK
}

unsafe extern "C" fn invoke_native(_: *mut c_void, hash: u64, call: *mut NativeCtx) -> i32 {
    if call.is_null() {
        return INVALID_ARG;
    }
    // SAFETY: the plugin's call context for this call.
    let call = unsafe { &mut *call };
    if (call.size as usize) < size_of::<NativeCtx>() || call.arg_count > 32 {
        return INVALID_ARG;
    }
    match invoke(hash, &call.args[..call.arg_count as usize]) {
        Ok(r) => {
            call.returns = r;
            call.return_count = 4;
            OK
        }
        Err(status) => status,
    }
}

/// A status's name, as VISE's `vise_status_name` gives it.
pub(super) fn status_name(status: i32) -> &'static str {
    match status {
        OK => "ok",
        INVALID_ARG => "invalid argument",
        ABI_MISMATCH => "abi mismatch",
        NOT_SUPPORTED => "not supported",
        NOT_FOUND => "not found",
        UNAVAILABLE => "unavailable",
        _ => "error",
    }
}

/// Native `hash` with `args` for a plugin or a Luau script (`super::luau`): VISE's own natives,
/// a mod app's phone screen, then the title's. Its four result words, or VISE's status.
pub(super) fn invoke(hash: u64, args: &[u64]) -> Result<[u64; 4], i32> {
    // VISE's own natives (`VISE::_SHOW_OBJECTIVE` and the like), answered as VISE does.
    if let Some(r) = larp_hle::script::vise_own::call(hash, args) {
        note_vise_own(hash, &r);
        return match r {
            Ok(r) => Ok(r),
            Err(larp_hle::script::vise_own::Refused::InvalidArg) => Err(INVALID_ARG),
            Err(larp_hle::script::vise_own::Refused::Unavailable) => Err(UNAVAILABLE),
        };
    }
    if !larp_hle::script::known(hash) {
        // Once a hash: a plugin that calls by hash (RealDeath) never resolves a name we would warn of.
        static UNKNOWN: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
        let mut unknown = UNKNOWN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !unknown.contains(&hash) && unknown.len() < 256 {
            unknown.push(hash);
            let bytes = hash.to_be_bytes();
            let text = bytes.iter().all(|b| b.is_ascii_graphic()).then(|| String::from_utf8_lossy(&bytes).into_owned());
            tracing::warn!(hash = format_args!("{hash:#018X}"), as_text = text.as_deref().unwrap_or("-"), "vise plugin: calls a native by a hash the runner does not know (said once)");
        }
        return Err(NOT_FOUND);
    }
    // Each of the title's natives a plugin calls, once: what plugins do to the game shows in the log.
    {
        static SEEN: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
        let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !seen.contains(&hash) {
            seen.push(hash);
            tracing::info!(native = larp_hle::script::name_of(hash).unwrap_or("?"), "vise plugin: calls a title native (said once)");
        }
    }
    // A mod's app's phone screen (`super::vise_gameui`): its phone, target and sprites are ours.
    let mut ours = [0u64; 4];
    if let Some(status) = super::vise_gameui::native(hash, args, &mut ours) {
        return if status == OK { Ok(ours) } else { Err(status) };
    }
    larp_hle::script::call(hash, args).ok_or(UNAVAILABLE)
}

/// Each of VISE's own natives a plugin calls, once for each kind of answer it gets: refused (the
/// title's bytes differ, or not on the script tick), a bad argument, nothing (0), or an answer.
fn note_vise_own(hash: u64, r: &Result<[u64; 4], larp_hle::script::vise_own::Refused>) {
    use larp_hle::script::vise_own::Refused;
    let kind = match r {
        Err(Refused::Unavailable) => "refused: unavailable",
        Err(Refused::InvalidArg) => "refused: a bad argument",
        Ok(v) if v[0] == 0 => "answered 0 (nothing, or not yet)",
        Ok(_) => "answered",
    };
    static SEEN: std::sync::Mutex<Vec<(u64, &str)>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !seen.contains(&(hash, kind)) {
        seen.push((hash, kind));
        let name = larp_hle::script::vise_own::name_of(hash).unwrap_or("?");
        let first = r.as_ref().map(|v| v[0]).unwrap_or(0);
        tracing::info!(native = name, first, "vise plugin: VISE's own native {kind} (said once each)");
    }
}

unsafe extern "C" fn resolve_native_name(_: *mut c_void, name: StrView, out: *mut u64) -> i32 {
    if out.is_null() {
        return INVALID_ARG;
    }
    let name = name.text();
    match larp_hle::script::hash_of(&name).or_else(|| larp_hle::script::vise_own::hash_of(&name)) {
        Some(h) => {
            // SAFETY: the plugin's out slot.
            unsafe { out.write(h) };
            OK
        }
        None => {
            // Once a name: a plugin that asks again each frame would fill the play log.
            static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
            let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !seen.contains(&name) {
                tracing::warn!(native = %name, "vise plugin: a native the runner's ports do not know (said once)");
                seen.push(name.clone());
            }
            NOT_FOUND
        }
    }
}

unsafe extern "C" fn is_menu_open(_: *mut c_void, out: *mut i32) -> i32 {
    if out.is_null() {
        return INVALID_ARG;
    }
    // SAFETY: the plugin's out slot.
    unsafe { out.write(0) };
    OK
}

static BUILD: &str = "1.0.2.1";

unsafe extern "C" fn target_image(_: *mut c_void, out: *mut ImageInfo) -> i32 {
    let base = larp_hle::script::image_base();
    if out.is_null() {
        return INVALID_ARG;
    }
    if base == 0 {
        return UNAVAILABLE;
    }
    // SAFETY: the mapped title image's headers.
    let (size, stamp) = unsafe { larp_hle::script::image_identity(base) };
    // SAFETY: the plugin's out struct.
    unsafe {
        out.write(ImageInfo {
            size: size_of::<ImageInfo>() as u32,
            coff_timestamp: stamp,
            base_address: base as u64,
            image_size: size as u64,
            build: StrView { data: BUILD.as_ptr(), len: BUILD.len() },
        })
    };
    OK
}

unsafe extern "C" fn unsupported() -> i32 {
    NOT_SUPPORTED
}

/// Events: taken, and none sent to plugins (the runner has none of VISE's); what a plugin sends
/// reaches the Luau scripts (`super::luau`), as VISE's bus forwards it.
unsafe extern "C" fn subscribe_event(_: *mut c_void, _: StrView, _: *const c_void, _: *mut c_void, out: *mut Handle) -> i32 {
    if !out.is_null() {
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed) as u32;
        // SAFETY: the plugin's out slot.
        unsafe { out.write(Handle { id: handle, generation: 1 }) };
    }
    OK
}

unsafe extern "C" fn unsubscribe_event(_: *mut c_void, _: Handle) -> i32 {
    OK
}

unsafe extern "C" fn emit_event(_: *mut c_void, name: StrView, payload: StrView, _: u32) -> i32 {
    let name = name.text();
    if name.is_empty() || name.len() > 128 {
        return INVALID_ARG;
    }
    super::luau::from_plugin(&name, &payload.text());
    OK
}

fn host(ctx: usize) -> &'static Host {
    let host = Host {
        size: size_of::<Host>() as u32,
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        ctx: ctx as *mut c_void,
        log,
        register_tick,
        unregister_tick,
        query_capability,
        register_ui: unsupported,
        unregister_ui: unsupported,
        invoke_native,
        invoke_interface: unsupported,
        resolve_native_name,
        is_menu_open,
        target_image,
        subscribe_event,
        unsubscribe_event,
        emit_event,
        register_script: unsupported,
        unregister_script: unsupported,
        script_wait: unsupported,
        register_hud: unsupported,
        unregister_hud: unsupported,
        register_key: unsupported,
        unregister_key: unsupported,
        register_pause_entry: unsupported,
        unregister_pause_entry: unsupported,
        set_pause_page_active: unsupported,
        return_to_pause_entry: unsupported,
        register_hook: unsupported,
        unregister_hook: unsupported,
        read_log: unsupported,
    };
    Box::leak(Box::new(host))
}

type Init = unsafe extern "C" fn(*const Host, *mut PluginInfo) -> i32;

/// Entries noted at load, called by [`start`]: (name, `vise_plugin_init`).
fn pending() -> &'static Mutex<Vec<(String, usize)>> {
    static P: OnceLock<Mutex<Vec<(String, usize)>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Vec::new()))
}

/// Notes the VISE plugin entry of a mod just loaded at `module`, if it has one.
pub fn note(module: usize, name: &str) -> bool {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    // SAFETY: a module just loaded and kept loaded.
    let Some(init) = (unsafe { GetProcAddress(module as _, c"vise_plugin_init".as_ptr().cast()) }) else {
        return false;
    };
    if let Ok(mut p) = pending().lock() {
        p.push((name.to_owned(), init as usize));
    }
    super::vise_gameui::stand_in(module);
    tracing::info!(plugin = name, "vise plugin: noted; it starts once the title is mapped");
    true
}

/// Starts the plugins [`note`] found. Call once the title is mapped and `larp_hle::script` is
/// installed, before the title runs.
pub fn start() {
    let list = std::mem::take(&mut *pending().lock().unwrap_or_else(|e| e.into_inner()));
    for (name, init) in list {
        let ctx = {
            let mut p = plugins().lock().unwrap_or_else(|e| e.into_inner());
            p.push(Plugin { name: name.clone() });
            p.len()
        };
        let host = host(ctx);
        let mut info = PluginInfo {
            size: size_of::<PluginInfo>() as u32,
            abi_major: 0,
            abi_minor: 0,
            name: StrView { data: std::ptr::null(), len: 0 },
            version: StrView { data: std::ptr::null(), len: 0 },
            author: StrView { data: std::ptr::null(), len: 0 },
        };
        // SAFETY: the plugin's exported entry, with a host table that lives for the process.
        let status = unsafe { std::mem::transmute::<usize, Init>(init)(host, &mut info) };
        file_log(&format!("[{name}] started: status {status} ({} {})", info.name.text(), info.version.text()));
        match status {
            OK => tracing::info!(plugin = %name, name = %info.name.text(), version = %info.version.text(), "vise plugin: started by the runner"),
            ABI_MISMATCH => tracing::warn!(plugin = %name, "vise plugin: wants a newer host than the runner's (ABI {ABI_MAJOR}.{ABI_MINOR})"),
            other => tracing::warn!(plugin = %name, status = other, "vise plugin: its start failed"),
        }
        eprintln!("Mod {name}: started by the runner (VISE plugin, status {status}).");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_table_matches_vise_h() {
        // 4 + 2 + 2 + ctx + 28 function slots (ABI 1.0 to 1.7).
        assert_eq!(size_of::<Host>(), 16 + 28 * 8);
        assert_eq!(std::mem::offset_of!(Host, invoke_native), 16 + 6 * 8);
        assert_eq!(std::mem::offset_of!(Host, read_log), 16 + 27 * 8);
        assert_eq!(size_of::<NativeCtx>(), 16 + 36 * 8);
        assert_eq!(size_of::<PluginInfo>(), 8 + 3 * 16);
        assert_eq!(size_of::<ImageInfo>(), 24 + 16);
    }

    #[test]
    fn capabilities_and_names() {
        let mut present = 7;
        let name = |s: &'static str| StrView { data: s.as_ptr(), len: s.len() };
        // SAFETY: our own functions with valid out slots.
        unsafe {
            assert_eq!(query_capability(std::ptr::null_mut(), name("pause_menu"), &mut present), OK);
            assert_eq!(present, 0);
            let mut hash = 0;
            assert_eq!(resolve_native_name(std::ptr::null_mut(), name("ENTITY::GET_ENTITY_COORDS"), &mut hash), OK);
            assert_eq!(Some(hash), larp_hle::script::hash_of("ENTITY::GET_ENTITY_COORDS"));
            assert_eq!(resolve_native_name(std::ptr::null_mut(), name("NOPE::NOTHING"), &mut hash), NOT_FOUND);
        }
    }
}
