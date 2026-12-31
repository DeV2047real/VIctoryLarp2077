//! [nvfix] VISE's Luau scripts, run by the runner without VISE: each `<mods>\scripts\*.luau`
//! (Glock 17's `glock17.luau` and `glock17_preview.luau`) in a Luau state of its own
//! (`larp_luau`, Luau 0.748), ticked on the title's script thread. VISE 1.2.1 (MIT, letilav0) is
//! the manual: `plugins/luau/src/plugin.cpp` (its `vise.*` table), `native_marshal.hpp` (the
//! native signatures) and `scripts/lib/menu_bridge.luau` (its menu library, which a script gets
//! from `require("menu_bridge")` as it does in VISE; a copy is in `third-party/vise-1.2.1`).
//!
//! What a script gets: `vise.log`, `on_tick`, `on_unload`, `joaat`, `joaat_lit`, `mm3_64`,
//! `version`, `platform`, `native.{available, resolve, handle_valid, call}`, `events.{on, off,
//! emit}`, `storage.{get, set, remove, clear, keys}` (kept in `<mods>\scripts\.storage`),
//! `menu.{sync, poll_cmd}` (its pages show in F10's Mods tab, `larp_hle::modmenu`),
//! `time.{now, clock}`, `require` (its `scripts\lib\<name>.luau`), `print`. The rest of VISE's
//! table (audio, ui, story, input, exports, timers, WAIT) is not there: a script that uses it gets
//! an error where it does, which its own `pcall` or the tick catches.
//!
//! Scripts start at the first script tick (natives are refused while a script loads, as in
//! VISE). An event a script or a VISE plugin sends reaches the scripts listening at the start of
//! the next tick. A script call that runs too long is stopped (the game would hang).
//!
//! Host functions never raise a Luau error themselves (no C++ exception crosses a Rust frame): a
//! failure comes back as `false, message`, and the script's prelude turns it into the error.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{CString, c_int};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use larp_luau::*;

/// The menu library VISE gives scripts (MIT, letilav0).
const MENU_BRIDGE: &str = include_str!("../../../../third-party/vise-1.2.1/menu_bridge.luau");

/// What runs first in each script's state: `vise`, `require` and `print` over the host table.
const PRELUDE: &str = r#"
local H = ...
local function pass(ok, ...)
    if not ok then
        error((...), 3)
    end
    return ...
end
local function wrap(f)
    return function(...)
        return pass(f(...))
    end
end
local function frozen(t)
    return table.freeze(t)
end
local v = {
    log = function(m) H.log(tostring(m)) end,
    on_tick = wrap(H.on_tick),
    on_unload = wrap(H.on_unload),
    joaat = wrap(H.joaat),
    joaat_lit = wrap(H.joaat_lit),
    mm3_64 = wrap(H.mm3_64),
    version = function() return { version = "1.2.1 (larp)", abi_major = 1, abi_minor = 11, engine = "luau" } end,
    platform = function() return "windows" end,
    native = frozen({
        available = H.available,
        handle_valid = H.handle_valid,
        resolve = H.resolve,
        call = wrap(H.call),
    }),
    events = frozen({ on = wrap(H.ev_on), off = H.ev_off, emit = wrap(H.ev_emit) }),
    storage = frozen({
        get = wrap(H.st_get),
        set = wrap(H.st_set),
        remove = wrap(H.st_remove),
        clear = H.st_clear,
        keys = H.st_keys,
    }),
    menu = frozen({ sync = H.menu_sync, poll_cmd = H.menu_poll }),
    time = frozen({ now = H.now, clock = H.clock }),
}
vise = frozen(v)
require = wrap(H.require)
print = function(...)
    local t = table.pack(...)
    for i = 1, t.n do
        t[i] = tostring(t[i])
    end
    H.log(table.concat(t, "\t"))
end
WAIT = function()
    error("WAIT is not supported by the runner's Luau host", 2)
end
"#;

/// The longest a script's call may run: its load, a tick, an event.
const LOAD_BUDGET: Duration = Duration::from_secs(3);
const CALL_BUDGET: Duration = Duration::from_millis(400);
/// Lines a script may log in one tick (and while it loads).
const LOG_LIMIT: u32 = 64;
const LOAD_LOG_LIMIT: u32 = 256;
/// Errors of a script that are logged before it is quiet.
const ERRORS_TOLD: u32 = 20;
/// Events delivered in one tick; the rest wait.
const EVENTS_PER_TICK: usize = 256;
const MOST_EVENTS: usize = 4096;
/// Storage: keys a script keeps, and the longest value.
const MOST_KEYS: usize = 512;
const MOST_VALUE: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Nil,
    Bool(bool),
    Num(f64),
    Str(Vec<u8>),
}

struct Script {
    /// Its file name (`glock17.luau`).
    name: String,
    state: State,
    ticks: Vec<c_int>,
    unloads: Vec<c_int>,
    /// (token, event name, handler)
    subs: Vec<(u64, String, c_int)>,
    storage: BTreeMap<String, Val>,
    storage_file: PathBuf,
    lib: PathBuf,
    published: bool,
    loading: bool,
    errors: u32,
    logs: u32,
}

struct Host {
    scripts: Vec<Box<Script>>,
}

static HOST: Mutex<Option<Host>> = Mutex::new(None);
static EVENTS: Mutex<VecDeque<(String, Val)>> = Mutex::new(VecDeque::new());
static NEXT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

thread_local! {
    /// The script whose code runs now (its host functions are called).
    static CURRENT: Cell<*mut Script> = const { Cell::new(std::ptr::null_mut()) };
    /// When the running call is stopped.
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The scripts there are: `<mods>\scripts\*.luau` of each mods folder (the first of a name wins).
fn script_files() -> Vec<PathBuf> {
    let mut seen: Vec<String> = Vec::new();
    let mut files = Vec::new();
    for root in super::mod_dirs() {
        let Ok(entries) = std::fs::read_dir(root.join("scripts")) else { continue };
        let mut here: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("luau")))
            .collect();
        here.sort();
        for p in here {
            let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if !seen.contains(&name) {
                seen.push(name);
                files.push(p);
            }
        }
    }
    files
}

/// Starts the scripts' tick, if there are scripts. Call once the interpreter is hooked.
pub fn start() {
    let files = script_files();
    if files.is_empty() {
        return;
    }
    if std::env::var("LARP_LUAU").is_ok_and(|v| v.trim() == "0") {
        tracing::info!("luau: off (LARP_LUAU=0)");
        return;
    }
    let names: Vec<String> = files.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    tracing::info!(scripts = %names.join(", "), "luau: VISE Luau scripts found; they start at the first script tick");
    eprintln!("Luau scripts: {} (run by the runner, after VISE 1.2.1).", names.join(", "));
    larp_hle::script::on_tick(Arc::new(move |dt| tick(&files, dt)));
}

/// A VISE plugin sent event `name` (`super::vise_abi`): its payload is JSON, as VISE's bus carries
/// it; a string comes to the scripts as that string.
pub fn from_plugin(name: &str, payload: &str) {
    let val = match serde_json::from_str::<serde_json::Value>(payload) {
        _ if payload.is_empty() => Val::Nil,
        Ok(serde_json::Value::String(s)) => Val::Str(s.into_bytes()),
        Ok(serde_json::Value::Bool(b)) => Val::Bool(b),
        Ok(serde_json::Value::Number(n)) => n.as_f64().map_or(Val::Nil, Val::Num),
        Ok(serde_json::Value::Null) => Val::Nil,
        _ => Val::Str(payload.as_bytes().to_vec()),
    };
    queue(name, val);
}

fn queue(name: &str, val: Val) {
    let mut q = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
    if q.len() < MOST_EVENTS {
        q.push_back((name.to_owned(), val));
    }
}

fn tick(files: &[PathBuf], dt: f64) {
    let mut guard = HOST.lock().unwrap_or_else(PoisonError::into_inner);
    let host = guard.get_or_insert_with(|| {
        let scripts = files.iter().filter_map(|f| load(f)).collect::<Vec<_>>();
        tracing::info!(running = scripts.len(), of = files.len(), "luau: scripts started");
        Host { scripts }
    });
    let events: Vec<(String, Val)> = {
        let mut q = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
        let n = q.len().min(EVENTS_PER_TICK);
        q.drain(..n).collect()
    };
    for script in &mut host.scripts {
        script.logs = 0;
        for (name, val) in &events {
            let handlers: Vec<c_int> = script.subs.iter().filter(|s| &s.1 == name).map(|s| s.2).collect();
            for f in handlers {
                run(script, f, |l| unsafe { push_val(l, val) }, 1, "event");
            }
        }
        let ticks = script.ticks.clone();
        for f in ticks {
            // SAFETY: the script's own state.
            run(script, f, |l| unsafe { lua_pushnumber(l, dt) }, 1, "tick");
        }
    }
}

/// Calls the function `f` (a registry reference) of `script` with what `push` pushes.
fn run(script: &mut Script, f: c_int, push: impl FnOnce(*mut lua_State), nargs: c_int, what: &str) {
    let l = script.state.raw();
    // SAFETY: the script's state, on the thread that runs it; the reference is its own.
    unsafe {
        lua_rawgeti(l, LUA_REGISTRYINDEX, f);
        push(l);
    }
    let r = within(script, CALL_BUDGET, |s| s.state.call(nargs, 0));
    if let Err(e) = r {
        script.errors += 1;
        if script.errors <= ERRORS_TOLD {
            tracing::warn!(script = %script.name, error = %e, "luau: a script's {what} failed");
            super::vise_abi::file_log(&format!("[{}] {what} error: {e}", script.name));
        }
    }
}

/// Runs `f` with `script` as the current one and a deadline.
fn within<T>(script: &mut Script, budget: Duration, f: impl FnOnce(&mut Script) -> T) -> T {
    let previous = CURRENT.with(|c| c.replace(std::ptr::from_mut(script)));
    let deadline = DEADLINE.with(|d| d.replace(Some(Instant::now() + budget)));
    let r = f(script);
    CURRENT.with(|c| c.set(previous));
    DEADLINE.with(|d| d.set(deadline));
    r
}

unsafe extern "C-unwind" fn interrupt(l: *mut lua_State, gc: c_int) {
    if gc >= 0 {
        return;
    }
    if DEADLINE.with(Cell::get).is_some_and(|d| Instant::now() > d) {
        DEADLINE.with(|d| d.set(None));
        // SAFETY: the running state; the error goes to the `lua_pcall` that called it.
        unsafe {
            push_str(l, "the script ran too long and was stopped (runner's Luau host)");
            lua_error(l);
        }
    }
}

fn load(file: &Path) -> Option<Box<Script>> {
    let name = file.file_name()?.to_string_lossy().into_owned();
    let source = match std::fs::read(file) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            tracing::warn!(script = %name, error = %e, "luau: script not read");
            return None;
        }
    };
    let state = State::new()?;
    let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
    let key: String = name.trim_end_matches(".luau").chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    let storage_file = dir.join(".storage").join(format!("{key}.txt"));
    let mut script = Box::new(Script {
        name: name.clone(),
        state,
        ticks: Vec::new(),
        unloads: Vec::new(),
        subs: Vec::new(),
        storage: read_storage(&storage_file),
        storage_file,
        lib: dir.join("lib"),
        published: false,
        loading: true,
        errors: 0,
        logs: 0,
    });
    let l = script.state.raw();
    // SAFETY: a new state of ours.
    unsafe {
        (*lua_callbacks(l)).interrupt = Some(interrupt);
        push_host_table(l);
    }
    let r = within(&mut script, LOAD_BUDGET, |s| {
        // The prelude, given the host table (under its function on the stack).
        s.state.load("=larp-prelude", PRELUDE)?;
        // SAFETY: the prelude's function on top, the host table under it.
        unsafe { lua_insert(s.state.raw(), -2) };
        s.state.call(1, 0)?;
        s.state.load(&format!("scripts/{name}"), &source)?;
        s.state.call(0, 0)
    });
    script.loading = false;
    match r {
        Ok(()) => {
            tracing::info!(script = %name, ticks = script.ticks.len(), events = script.subs.len(), "luau: script loaded");
            super::vise_abi::file_log(&format!("[{name}] loaded"));
            Some(script)
        }
        Err(e) => {
            // SAFETY: what is left on the stack goes.
            unsafe { lua_settop(l, 0) };
            larp_hle::modmenu::publish(&name, Vec::new());
            tracing::warn!(script = %name, error = %e, "luau: script did not load");
            super::vise_abi::file_log(&format!("[{name}] did not load: {e}"));
            eprintln!("Luau script {name}: did not load ({e}).");
            None
        }
    }
}

/// The host table the prelude builds `vise` over.
unsafe fn push_host_table(l: *mut lua_State) {
    let fns: [(&std::ffi::CStr, lua_CFunction); 23] = [
        (c"log", h_log),
        (c"on_tick", h_on_tick),
        (c"on_unload", h_on_unload),
        (c"joaat", h_joaat),
        (c"joaat_lit", h_joaat_lit),
        (c"mm3_64", h_mm3_64),
        (c"available", h_available),
        (c"handle_valid", h_handle_valid),
        (c"resolve", h_resolve),
        (c"call", h_call),
        (c"ev_on", h_ev_on),
        (c"ev_off", h_ev_off),
        (c"ev_emit", h_ev_emit),
        (c"st_get", h_st_get),
        (c"st_set", h_st_set),
        (c"st_remove", h_st_remove),
        (c"st_clear", h_st_clear),
        (c"st_keys", h_st_keys),
        (c"menu_sync", h_menu_sync),
        (c"menu_poll", h_menu_poll),
        (c"require", h_require),
        (c"now", h_now),
        (c"clock", h_clock),
    ];
    // SAFETY: the caller's state.
    unsafe {
        lua_createtable(l, 0, fns.len() as c_int);
        for (name, f) in fns {
            lua_pushcclosurek(l, f, name.as_ptr(), 0, None);
            lua_setfield(l, -2, name.as_ptr());
        }
    }
}

// ---------------------------------------------------------------- helpers

fn current<'a>() -> Option<&'a mut Script> {
    let p = CURRENT.with(Cell::get);
    // SAFETY: set by `within` to a script alive for the call, on this thread only.
    (!p.is_null()).then(|| unsafe { &mut *p })
}

/// `false, message`.
unsafe fn fail(l: *mut lua_State, msg: &str) -> c_int {
    // SAFETY: the caller's state.
    unsafe {
        lua_pushboolean(l, 0);
        push_str(l, msg);
    }
    2
}

/// The bytes of the string at `i` (a number converted, as `luaL_checklstring` does).
unsafe fn text_at(l: *mut lua_State, i: c_int) -> Option<Vec<u8>> {
    // SAFETY: the caller's state.
    unsafe {
        match lua_type(l, i) {
            LUA_TSTRING | LUA_TNUMBER => {
                let mut len = 0;
                let p = lua_tolstring(l, i, &mut len);
                (!p.is_null()).then(|| std::slice::from_raw_parts(p.cast::<u8>(), len).to_vec())
            }
            _ => None,
        }
    }
}

unsafe fn number_at(l: *mut lua_State, i: c_int) -> Option<f64> {
    // SAFETY: the caller's state.
    unsafe { (lua_type(l, i) == LUA_TNUMBER).then(|| lua_tonumberx(l, i, std::ptr::null_mut())) }
}

unsafe fn push_bytes(l: *mut lua_State, b: &[u8]) {
    // SAFETY: the caller's state.
    unsafe { lua_pushlstring(l, b.as_ptr().cast(), b.len()) };
}

unsafe fn push_val(l: *mut lua_State, v: &Val) {
    // SAFETY: the caller's state.
    unsafe {
        match v {
            Val::Nil => lua_pushnil(l),
            Val::Bool(b) => lua_pushboolean(l, *b as c_int),
            Val::Num(n) => lua_pushnumber(l, *n),
            Val::Str(s) => push_bytes(l, s),
        }
    }
}

/// The value at `i`, for events and storage: nil, a boolean, a number or a string.
unsafe fn val_at(l: *mut lua_State, i: c_int) -> Option<Val> {
    // SAFETY: the caller's state.
    unsafe {
        Some(match lua_type(l, i) {
            LUA_TNIL => Val::Nil,
            -1 => Val::Nil,
            LUA_TBOOLEAN => Val::Bool(lua_toboolean(l, i) != 0),
            LUA_TNUMBER => Val::Num(lua_tonumberx(l, i, std::ptr::null_mut())),
            LUA_TSTRING => Val::Str(text_at(l, i)?),
            _ => return None,
        })
    }
}

pub(super) fn joaat(text: &[u8], lower: bool) -> u32 {
    let mut h: u32 = 0;
    for &b in text {
        let b = if lower { b.to_ascii_lowercase() } else { b };
        h = h.wrapping_add(u32::from(b));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// VISE's model hash: MurmurHash3 x64-128's low half of the name lowered, `\` as `/`.
pub(super) fn mm3_64(text: &[u8]) -> u64 {
    let lowered: String = text.iter().map(|&b| if b == b'\\' { '/' } else { b.to_ascii_lowercase() as char }).collect();
    super::vise_gameui::picture_key(&lowered)
}

fn hex64(v: u64) -> String {
    format!("0x{v:016X}")
}

fn parse_u64(text: &str) -> Option<u64> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) if !hex.is_empty() && hex.len() <= 16 => u64::from_str_radix(hex, 16).ok(),
        Some(_) => None,
        None if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => text.parse().ok(),
        None => None,
    }
}

fn parse_i64(text: &str) -> Option<i64> {
    match text.strip_prefix('-') {
        Some(rest) => parse_u64(rest).and_then(|m| if m <= i64::MAX as u64 + 1 { Some(0i64.wrapping_sub(m as i64)) } else { None }),
        None if text.starts_with("0x") || text.starts_with("0X") => parse_u64(text).map(|b| b as i64),
        None => parse_u64(text).filter(|&m| m <= i64::MAX as u64).map(|m| m as i64),
    }
}

// ---------------------------------------------------------------- native signatures

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    I32,
    U32,
    Bool,
    F32,
    I64,
    U64,
    Handle,
    Vec3,
    Buf,
    SBuf,
    Str,
}

impl Ty {
    fn of(token: &str) -> Option<Ty> {
        Some(match token {
            "i32" => Ty::I32,
            "u32" => Ty::U32,
            "b" | "bool" => Ty::Bool,
            "f32" => Ty::F32,
            "i64" => Ty::I64,
            "u64" => Ty::U64,
            "h" | "handle" => Ty::Handle,
            "v3" | "vec3" => Ty::Vec3,
            "buf" | "buffer" => Ty::Buf,
            "sbuf" => Ty::SBuf,
            "str" | "string" => Ty::Str,
            _ => return None,
        })
    }

    /// Words of the call it takes, and Luau values.
    fn size(self) -> (usize, usize) {
        match self {
            Ty::Handle => (2, 1),
            Ty::Vec3 => (2, 3),
            _ => (1, 1),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Sig {
    args: Vec<Ty>,
    rets: Vec<Ty>,
}

impl Sig {
    fn lua_args(&self) -> usize {
        self.args.iter().map(|t| t.size().1).sum()
    }
}

fn types(list: &str, most: usize) -> Result<Vec<Ty>, &'static str> {
    let list = list.trim_matches([' ', '\t']);
    if list.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut words = 0;
    for token in list.split(',') {
        let token = token.trim_matches([' ', '\t']);
        if token.is_empty() {
            return Err("empty type token in native signature");
        }
        let ty = Ty::of(token).ok_or("unknown type in native signature")?;
        words += ty.size().0;
        if words > most {
            return Err("native signature exceeds slot capacity");
        }
        out.push(ty);
    }
    Ok(out)
}

/// VISE's `parse_signature`: `args->returns`.
fn parse_sig(sig: &str) -> Result<Sig, &'static str> {
    let (a, r) = sig.split_once("->").ok_or("native signature must contain '->'")?;
    let args = types(a, larp_hle::script::MAX_ARGS)?;
    let rets = types(r, 4)?;
    if rets.iter().any(|t| matches!(t, Ty::Buf | Ty::SBuf)) {
        return Err("buf is only allowed as a native argument");
    }
    Ok(Sig { args, rets })
}

/// A buffer as passed: the script's bytes, and the 16-aligned copy passed instead when they
/// were not aligned (copied back after the call).
struct Passed {
    luau: *mut u8,
    len: usize,
    copy: Option<(Vec<u8>, usize)>,
}

impl Passed {
    fn address(&self) -> usize {
        match &self.copy {
            Some((v, off)) => v.as_ptr() as usize + off,
            None => self.luau as usize,
        }
    }
}

/// Reads a C string at `at`, at most 4 KB, through the kernel (the cell is whatever the native
/// left there).
fn read_c_string(at: u64) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if at < 0x10000 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 256];
    while out.len() < 4096 {
        let mut done = 0usize;
        // SAFETY: the kernel checks the source; the destination is ours.
        let ok = unsafe {
            ReadProcessMemory(GetCurrentProcess(), (at as usize + out.len()) as *const _, chunk.as_mut_ptr().cast(), chunk.len(), &mut done)
        };
        if ok == 0 || done == 0 {
            return None;
        }
        match chunk[..done].iter().position(|&b| b == 0) {
            Some(n) => {
                out.extend_from_slice(&chunk[..n]);
                return Some(out);
            }
            None => out.extend_from_slice(&chunk[..done]),
        }
    }
    None
}

// ---------------------------------------------------------------- the host functions

unsafe extern "C-unwind" fn h_log(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    let Some(text) = (unsafe { text_at(l, 1) }) else { return 0 };
    let limit = if s.loading { LOAD_LOG_LIMIT } else { LOG_LIMIT };
    if s.logs >= limit {
        return 0;
    }
    s.logs += 1;
    let text = String::from_utf8_lossy(&text[..text.len().min(1024)]).into_owned();
    tracing::info!(script = %s.name, "{text}");
    super::vise_abi::file_log(&format!("[{}] {text}", s.name));
    0
}

unsafe fn register(l: *mut lua_State, unload: bool) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        if lua_type(l, 1) != LUA_TFUNCTION {
            return fail(l, "expected a function");
        }
        if !unload && !s.loading {
            return fail(l, "register tick handlers during initialization");
        }
        let list = if unload { &mut s.unloads } else { &mut s.ticks };
        if list.len() >= 64 {
            return fail(l, "Luau handler limit exceeded");
        }
        list.push(lua_ref(l, 1));
        lua_pushboolean(l, 1);
    }
    1
}

unsafe extern "C-unwind" fn h_on_tick(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { register(l, false) }
}

unsafe extern "C-unwind" fn h_on_unload(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { register(l, true) }
}

unsafe fn hash_text(l: *mut lua_State, f: impl FnOnce(&[u8]) -> Result<(), String>) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let Some(text) = text_at(l, 1) else { return fail(l, "expected a string") };
        lua_pushboolean(l, 1);
        match f(&text) {
            Ok(()) => 2,
            Err(e) => {
                lua_settop(l, 1);
                fail(l, &e)
            }
        }
    }
}

unsafe extern "C-unwind" fn h_joaat(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { hash_text(l, |t| Ok(lua_pushnumber(l, f64::from(joaat(t, true))))) }
}

unsafe extern "C-unwind" fn h_joaat_lit(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { hash_text(l, |t| Ok(lua_pushnumber(l, f64::from(joaat(t, false))))) }
}

unsafe extern "C-unwind" fn h_mm3_64(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { hash_text(l, |t| Ok(push_str(l, &hex64(mm3_64(t))))) }
}

unsafe extern "C-unwind" fn h_available(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { lua_pushboolean(l, larp_hle::script::installed() as c_int) };
    1
}

unsafe extern "C-unwind" fn h_handle_valid(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let ok = lua_type(l, 1) == LUA_TSTRING && text_at(l, 1).is_some_and(|b| b.len() == 16 && b.iter().any(|&x| x != 0));
        lua_pushboolean(l, ok as c_int);
    }
    1
}

fn resolve(name: &str) -> Option<u64> {
    if name.starts_with("0x") || name.starts_with("0X") {
        return parse_u64(name).filter(|&h| h != 0);
    }
    larp_hle::script::hash_of(name).or_else(|| larp_hle::script::vise_own::hash_of(name))
}

unsafe extern "C-unwind" fn h_resolve(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        match text_at(l, 1).and_then(|n| resolve(&String::from_utf8_lossy(&n))) {
            Some(h) => push_str(l, &hex64(h)),
            None => lua_pushnil(l),
        }
    }
    1
}

unsafe extern "C-unwind" fn h_call(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state; its arguments are read by their types.
    unsafe {
        let Some(target) = text_at(l, 1).map(|t| String::from_utf8_lossy(&t).into_owned()) else {
            return fail(l, "native target must be a string");
        };
        if target.is_empty() {
            return fail(l, "native target must not be empty");
        }
        let Some(sig_text) = text_at(l, 2).map(|t| String::from_utf8_lossy(&t).into_owned()) else {
            return fail(l, "native signature must be a string");
        };
        let sig = match parse_sig(&sig_text) {
            Ok(sig) => sig,
            Err(e) => return fail(l, e),
        };
        let given = (lua_gettop(l) - 2).max(0) as usize;
        if given != sig.lua_args() {
            return fail(l, &format!("native signature expects {} arguments, got {given}", sig.lua_args()));
        }
        let mut words: Vec<u64> = Vec::with_capacity(32);
        let mut buffers: Vec<Passed> = Vec::new();
        let mut strings: Vec<CString> = Vec::new();
        let mut i = 3;
        for ty in &sig.args {
            match ty {
                Ty::I32 | Ty::U32 | Ty::F32 => {
                    let Some(v) = number_at(l, i) else { return fail(l, &format!("bad argument #{i}: number expected")) };
                    match ty {
                        Ty::I32 if !(v.is_finite() && (-2147483648.0..=2147483647.0).contains(&v)) => {
                            return fail(l, &format!("bad argument #{i}: i32 argument out of range"));
                        }
                        Ty::U32 if !(v.is_finite() && (0.0..=4294967295.0).contains(&v)) => {
                            return fail(l, &format!("bad argument #{i}: u32 argument out of range"));
                        }
                        Ty::F32 if !(v.is_finite() && (v as f32).is_finite()) => {
                            return fail(l, &format!("bad argument #{i}: f32 argument must be finite"));
                        }
                        _ => {}
                    }
                    words.push(match ty {
                        Ty::I32 => u64::from(v as i32 as u32),
                        Ty::U32 => u64::from(v as u32),
                        _ => u64::from((v as f32).to_bits()),
                    });
                    i += 1;
                }
                Ty::Bool => {
                    if lua_type(l, i) != LUA_TBOOLEAN {
                        return fail(l, &format!("bad argument #{i}: boolean expected"));
                    }
                    words.push(u64::from(lua_toboolean(l, i) != 0));
                    i += 1;
                }
                Ty::I64 | Ty::U64 => {
                    let w = match lua_type(l, i) {
                        LUA_TSTRING => {
                            let t = String::from_utf8_lossy(&text_at(l, i).unwrap_or_default()).into_owned();
                            if *ty == Ty::I64 { parse_i64(&t).map(|v| v as u64) } else { parse_u64(&t) }
                        }
                        LUA_TNUMBER => {
                            let v = lua_tonumberx(l, i, std::ptr::null_mut());
                            if *ty == Ty::I64 {
                                (v.is_finite() && (-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&v)).then(|| v as i64 as u64)
                            } else {
                                (v.is_finite() && (0.0..1.844_674_407_370_955_2e19).contains(&v)).then_some(v as u64)
                            }
                        }
                        _ => None,
                    };
                    let Some(w) = w else { return fail(l, &format!("bad argument #{i}: invalid 64-bit value")) };
                    words.push(w);
                    i += 1;
                }
                Ty::Handle => {
                    let b = if lua_type(l, i) == LUA_TSTRING { text_at(l, i) } else { None };
                    let Some(b) = b.filter(|b| b.len() == 16) else { return fail(l, &format!("bad argument #{i}: handle must be a 16-byte string")) };
                    words.push(u64::from_le_bytes(b[..8].try_into().unwrap_or_default()));
                    words.push(u64::from_le_bytes(b[8..].try_into().unwrap_or_default()));
                    i += 1;
                }
                Ty::Vec3 => {
                    let mut xyz = [0f32; 3];
                    for (k, c) in xyz.iter_mut().enumerate() {
                        let Some(v) = number_at(l, i + k as c_int) else {
                            return fail(l, &format!("bad argument #{}: number expected", i + k as c_int));
                        };
                        *c = v as f32;
                        if !(v.is_finite() && c.is_finite()) {
                            return fail(l, &format!("bad argument #{}: vec3 argument must be finite", i + k as c_int));
                        }
                    }
                    words.push(u64::from(xyz[0].to_bits()) | (u64::from(xyz[1].to_bits()) << 32));
                    words.push(u64::from(xyz[2].to_bits()));
                    i += 3;
                }
                Ty::Buf | Ty::SBuf => {
                    // A script struct's fields are 16-aligned after its 8-byte header.
                    let offset = if *ty == Ty::SBuf { 8 } else { 0 };
                    if lua_type(l, i) != LUA_TBUFFER {
                        return fail(l, &format!("bad argument #{i}: buffer expected"));
                    }
                    let mut len = 0;
                    let p = lua_tobuffer(l, i, &mut len).cast::<u8>();
                    if p.is_null() || len == 0 {
                        return fail(l, &format!("bad argument #{i}: buf argument must not be empty"));
                    }
                    let at = match buffers.iter().find(|b| b.luau == p) {
                        Some(b) if b.address() % 16 == offset => b.address(),
                        Some(_) => return fail(l, &format!("bad argument #{i}: one buffer passed as buf and sbuf")),
                        None => {
                            let copy = if p as usize % 16 == offset {
                                None
                            } else {
                                let mut v = vec![0u8; len + 32];
                                let base = v.as_ptr() as usize;
                                let off = (16 - base % 16) % 16 + offset;
                                v[off..off + len].copy_from_slice(std::slice::from_raw_parts(p, len));
                                Some((v, off))
                            };
                            let passed = Passed { luau: p, len, copy };
                            let at = passed.address();
                            buffers.push(passed);
                            at
                        }
                    };
                    words.push(at as u64);
                    i += 1;
                }
                Ty::Str => {
                    if lua_type(l, i) != LUA_TSTRING {
                        return fail(l, &format!("bad argument #{i}: string expected"));
                    }
                    let Ok(c) = CString::new(text_at(l, i).unwrap_or_default()) else {
                        return fail(l, &format!("bad argument #{i}: str argument must not contain a NUL byte"));
                    };
                    words.push(c.as_ptr() as u64);
                    strings.push(c);
                    i += 1;
                }
            }
        }
        let Some(hash) = resolve(&target) else {
            return fail(l, &format!("vise.native.call resolve failed for '{}': not found", &target[..target.len().min(96)]));
        };
        if s.loading || !larp_hle::script::in_tick() {
            return fail(l, "vise.native.call failed: unavailable");
        }
        let r = super::vise_abi::invoke(hash, &words);
        for b in &buffers {
            if let Some((v, off)) = &b.copy {
                std::ptr::copy_nonoverlapping(v.as_ptr().add(*off), b.luau, b.len);
            }
        }
        drop(strings);
        let r = match r {
            Ok(r) => r,
            Err(status) => return fail(l, &format!("vise.native.call failed: {}", super::vise_abi::status_name(status))),
        };
        lua_checkstack(l, 16);
        lua_pushboolean(l, 1);
        let mut n = 1;
        let mut slot = 0;
        for ty in &sig.rets {
            let w = r[slot.min(3)];
            match ty {
                Ty::I32 => lua_pushnumber(l, f64::from(w as u32 as i32)),
                Ty::U32 => lua_pushnumber(l, f64::from(w as u32)),
                Ty::Bool => lua_pushboolean(l, (w as u32 != 0) as c_int),
                Ty::F32 => lua_pushnumber(l, f64::from(f32::from_bits(w as u32))),
                Ty::I64 => lua_pushnumber(l, w as i64 as f64),
                Ty::U64 => push_str(l, &hex64(w)),
                Ty::Handle => {
                    let mut b = [0u8; 16];
                    b[..8].copy_from_slice(&w.to_le_bytes());
                    b[8..].copy_from_slice(&r[(slot + 1).min(3)].to_le_bytes());
                    push_bytes(l, &b);
                }
                Ty::Vec3 => {
                    lua_pushnumber(l, f64::from(f32::from_bits(w as u32)));
                    lua_pushnumber(l, f64::from(f32::from_bits((w >> 32) as u32)));
                    lua_pushnumber(l, f64::from(f32::from_bits(r[(slot + 1).min(3)] as u32)));
                    n += 2;
                }
                Ty::Str => match read_c_string(w) {
                    Some(t) => push_bytes(l, &t),
                    None => lua_pushnil(l),
                },
                Ty::Buf | Ty::SBuf => lua_pushnil(l),
            }
            n += 1;
            slot += ty.size().0;
        }
        n
    }
}

unsafe extern "C-unwind" fn h_ev_on(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let name = text_at(l, 1).filter(|n| !n.is_empty() && n.len() <= 128 && !n.contains(&0));
        let Some(name) = name else { return fail(l, "event name must be 1..128 bytes without NUL") };
        if lua_type(l, 2) != LUA_TFUNCTION {
            return fail(l, "expected a function");
        }
        if s.subs.len() >= 256 {
            return fail(l, "Luau event subscription limit exceeded");
        }
        let token = NEXT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let f = lua_ref(l, 2);
        s.subs.push((token, String::from_utf8_lossy(&name).into_owned(), f));
        lua_pushboolean(l, 1);
        lua_pushnumber(l, token as f64);
    }
    2
}

unsafe extern "C-unwind" fn h_ev_off(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let token = number_at(l, 1).unwrap_or(0.0) as u64;
        let removed = match s.subs.iter().position(|x| x.0 == token) {
            Some(i) => {
                let (_, _, f) = s.subs.remove(i);
                lua_unref(l, f);
                true
            }
            None => false,
        };
        lua_pushboolean(l, removed as c_int);
    }
    1
}

unsafe extern "C-unwind" fn h_ev_emit(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let name = text_at(l, 1).filter(|n| !n.is_empty() && n.len() <= 128 && !n.contains(&0));
        let Some(name) = name else { return fail(l, "event name must be 1..128 bytes without NUL") };
        let name = String::from_utf8_lossy(&name).into_owned();
        let val = match val_at(l, 2) {
            Some(v) => v,
            None => {
                static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    tracing::warn!(script = %s.name, event = %name, "luau: an event's table payload is sent as nil (the runner's host carries plain values)");
                }
                Val::Nil
            }
        };
        queue(&name, val);
        // VISE answers how many heard it; here they hear it at the next tick, so 0.
        lua_pushboolean(l, 1);
        lua_pushnumber(l, 0.0);
    }
    2
}

fn read_storage(file: &Path) -> BTreeMap<String, Val> {
    let mut out = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(file) else { return out };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('\t') else { continue };
        let k = unescape(k);
        let val = match v.split_at_checked(1) {
            Some(("s", rest)) => Val::Str(unescape(rest).into_bytes()),
            Some(("n", rest)) => match rest.parse() {
                Ok(n) => Val::Num(n),
                Err(_) => continue,
            },
            Some(("b", rest)) => Val::Bool(rest == "1"),
            _ => continue,
        };
        out.insert(k, val);
    }
    out
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

fn write_storage(s: &Script) {
    let mut text = String::new();
    for (k, v) in &s.storage {
        let v = match v {
            Val::Str(b) => format!("s{}", escape(&String::from_utf8_lossy(b))),
            Val::Num(n) => format!("n{n}"),
            Val::Bool(b) => format!("b{}", u8::from(*b)),
            Val::Nil => continue,
        };
        text.push_str(&format!("{}\t{v}\n", escape(k)));
    }
    if let Some(dir) = s.storage_file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&s.storage_file, text) {
        tracing::warn!(script = %s.name, error = %e, "luau: storage not written");
    }
}

unsafe fn key_at(l: *mut lua_State) -> Option<String> {
    // SAFETY: the script's state.
    unsafe { text_at(l, 1).filter(|k| !k.is_empty() && k.len() <= 256).map(|k| String::from_utf8_lossy(&k).into_owned()) }
}

unsafe extern "C-unwind" fn h_st_get(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let Some(k) = key_at(l) else { return fail(l, "storage key must be 1..256 bytes") };
        lua_pushboolean(l, 1);
        push_val(l, s.storage.get(&k).unwrap_or(&Val::Nil));
    }
    2
}

unsafe extern "C-unwind" fn h_st_set(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let Some(k) = key_at(l) else { return fail(l, "storage key must be 1..256 bytes") };
        let Some(v) = val_at(l, 2) else { return fail(l, "storage values are strings, numbers or booleans here") };
        if let Val::Str(b) = &v
            && b.len() > MOST_VALUE
        {
            return fail(l, "storage value too long");
        }
        if v == Val::Nil {
            s.storage.remove(&k);
        } else {
            if !s.storage.contains_key(&k) && s.storage.len() >= MOST_KEYS {
                return fail(l, "storage key limit exceeded");
            }
            if s.storage.get(&k) == Some(&v) {
                lua_pushboolean(l, 1);
                lua_pushboolean(l, 1);
                return 2;
            }
            s.storage.insert(k, v);
        }
        write_storage(s);
        lua_pushboolean(l, 1);
        lua_pushboolean(l, 1);
    }
    2
}

unsafe extern "C-unwind" fn h_st_remove(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let Some(k) = key_at(l) else { return fail(l, "storage key must be 1..256 bytes") };
        let had = s.storage.remove(&k).is_some();
        if had {
            write_storage(s);
        }
        lua_pushboolean(l, 1);
        lua_pushboolean(l, had as c_int);
    }
    2
}

unsafe extern "C-unwind" fn h_st_clear(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    s.storage.clear();
    write_storage(s);
    // SAFETY: the script's state.
    unsafe { lua_pushboolean(l, 1) };
    1
}

unsafe extern "C-unwind" fn h_st_keys(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        lua_createtable(l, s.storage.len() as c_int, 0);
        for (i, k) in s.storage.keys().enumerate() {
            push_str(l, k);
            lua_rawseti(l, -2, i as c_int + 1);
        }
    }
    1
}

fn text_of(v: &serde_json::Value, key: &str, most: usize) -> String {
    let t = v.get(key).and_then(|x| x.as_str()).unwrap_or_default();
    let t: String = t.chars().filter(|c| !c.is_control()).collect();
    let mut end = t.len().min(most);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    t[..end].trim().to_owned()
}

/// VISE's `menus` JSON: pages and their rows.
fn pages_of(json: &str) -> Option<Vec<larp_hle::modmenu::Page>> {
    if json.len() > 512 * 1024 {
        return None;
    }
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    let menus = root.get("menus")?.as_array()?;
    let mut pages = Vec::new();
    for m in menus {
        let id = text_of(m, "id", 64);
        let title = text_of(m, "title", 80);
        if id.is_empty() || title.is_empty() {
            continue;
        }
        let items = m
            .get("items")
            .and_then(|i| i.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|it| {
                        let id = text_of(it, "id", 64);
                        let label = text_of(it, "label", 80);
                        if id.is_empty() || label.is_empty() {
                            return None;
                        }
                        let toggle = (it.get("type").and_then(|t| t.as_str()) == Some("toggle"))
                            .then(|| it.get("value").and_then(|v| v.as_bool()).unwrap_or(false));
                        Some(larp_hle::modmenu::Item { id, label, description: text_of(it, "description", 240), toggle })
                    })
                    .collect()
            })
            .unwrap_or_default();
        pages.push(larp_hle::modmenu::Page { owner: String::new(), id, title, description: text_of(m, "description", 240), items });
    }
    Some(pages)
}

unsafe extern "C-unwind" fn h_menu_sync(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let pages = text_at(l, 1).and_then(|j| pages_of(&String::from_utf8_lossy(&j)));
        let ok = match pages {
            Some(pages) => {
                s.published = true;
                let n = pages.len();
                larp_hle::modmenu::publish(&s.name, pages);
                static SAID: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());
                let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
                if !said.contains(&(s.name.clone(), n)) {
                    said.push((s.name.clone(), n));
                    tracing::info!(script = %s.name, pages = n, "luau: the script's menu pages are in F10's Mods tab");
                }
                true
            }
            None => false,
        };
        lua_pushboolean(l, ok as c_int);
    }
    1
}

unsafe extern "C-unwind" fn h_menu_poll(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        match larp_hle::modmenu::command() {
            // A publisher, once loaded, hears only the commands of its own pages (VISE's rule).
            Some((raw, menu)) if !(s.published && !s.loading && !larp_hle::modmenu::owns(&s.name, &menu)) => push_str(l, &raw),
            _ => lua_pushnil(l),
        }
    }
    1
}

/// `require(name)`: the script's `lib\<name>.luau`, or VISE's `menu_bridge`; loaded once per state.
unsafe extern "C-unwind" fn h_require(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state; the stack is kept balanced to what is returned.
    unsafe {
        let Some(raw) = text_at(l, 1).map(|n| String::from_utf8_lossy(&n).into_owned()) else {
            return fail(l, "require expects a module name");
        };
        let name = raw.trim_end_matches(".luau").trim_start_matches("lib/").to_owned();
        let clean = !name.is_empty()
            && name.len() <= 128
            && !name.contains("..")
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/'));
        if !clean {
            return fail(l, "require() rejected invalid or missing module");
        }
        let Ok(cname) = CString::new(name.clone()) else { return fail(l, "require() rejected invalid or missing module") };
        lua_settop(l, 0);
        if lua_getfield(l, LUA_REGISTRYINDEX, c"larp.modules".as_ptr()) != LUA_TTABLE {
            lua_settop(l, 0);
            lua_createtable(l, 0, 8);
            lua_pushvalue(l, -1);
            lua_setfield(l, LUA_REGISTRYINDEX, c"larp.modules".as_ptr());
        }
        // [modules]
        match lua_getfield(l, 1, cname.as_ptr()) {
            LUA_TNIL => lua_settop(l, 1),
            LUA_TBOOLEAN if lua_toboolean(l, -1) == 0 => return fail(l, &format!("require() loop at '{name}'")),
            _ => {
                lua_pushboolean(l, 1);
                lua_insert(l, -2);
                return 2;
            }
        }
        let file = s.lib.join(format!("{}.luau", name.replace('/', "\\")));
        let source = match std::fs::read(&file) {
            Ok(b) if b.len() <= 4 * 1024 * 1024 => String::from_utf8_lossy(&b).into_owned(),
            Ok(_) => return fail(l, "require() module exceeds source size limit"),
            Err(_) if name == "menu_bridge" => MENU_BRIDGE.to_owned(),
            Err(_) => return fail(l, &format!("require() could not open module '{name}'")),
        };
        let code = compile(&source);
        let chunk = CString::new(format!("=lib/{name}")).unwrap_or_default();
        if luau_load(l, chunk.as_ptr(), code.as_ptr().cast(), code.len(), 0) != LUA_OK {
            // [modules, message]
            lua_pushboolean(l, 0);
            lua_insert(l, -2);
            return 2;
        }
        lua_pushboolean(l, 0);
        lua_setfield(l, 1, cname.as_ptr());
        // [modules, chunk]
        if lua_pcall(l, 0, 1, 0) != LUA_OK {
            lua_pushnil(l);
            lua_setfield(l, 1, cname.as_ptr());
            lua_pushboolean(l, 0);
            lua_insert(l, -2);
            return 2;
        }
        if lua_type(l, -1) == LUA_TNIL {
            lua_settop(l, -2);
            lua_pushboolean(l, 1);
        }
        lua_pushvalue(l, -1);
        lua_setfield(l, 1, cname.as_ptr());
        lua_pushboolean(l, 1);
        lua_insert(l, -2);
        2
    }
}

unsafe extern "C-unwind" fn h_now(l: *mut lua_State) -> c_int {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    // SAFETY: the script's state.
    unsafe { lua_pushnumber(l, t.floor()) };
    1
}

unsafe extern "C-unwind" fn h_clock(l: *mut lua_State) -> c_int {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    // SAFETY: the script's state.
    unsafe { lua_pushnumber(l, START.get_or_init(Instant::now).elapsed().as_secs_f64()) };
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_vise_s() {
        assert_eq!(joaat(b"PM_INDX_SET", true), 0x2226_FB22);
        assert_eq!(joaat(b"pm_indx_set", true), joaat(b"PM_INDX_SET", true));
        assert_ne!(joaat(b"PM_INDX_SET", false), joaat(b"pm_indx_set", false));
        assert_eq!(mm3_64(b"W_PI_KLOSE_01"), mm3_64(b"w_pi_klose_01"));
        assert_eq!(hex64(0xAB), "0x00000000000000AB");
    }

    #[test]
    fn signatures_as_vise_parses_them() {
        let s = parse_sig("h,v3,b->v3").unwrap();
        assert_eq!(s.args, vec![Ty::Handle, Ty::Vec3, Ty::Bool]);
        assert_eq!(s.lua_args(), 5);
        assert_eq!(s.rets, vec![Ty::Vec3]);
        assert_eq!(parse_sig("->").unwrap(), Sig { args: vec![], rets: vec![] });
        assert!(parse_sig("h").is_err());
        assert!(parse_sig("h->buf").is_err());
        assert!(parse_sig("h,,b->").is_err());
        assert!(parse_sig("->h,h,h").is_err());
        assert_eq!(parse_u64("0x10"), Some(16));
        assert_eq!(parse_u64("42"), Some(42));
        assert_eq!(parse_i64("-5"), Some(-5));
        assert_eq!(parse_u64("x"), None);
    }

    #[test]
    fn menu_pages_from_the_bridge_s_json() {
        let json = r#"{"menus":[{"id":"glock17","title":"Glock 17","description":"Give the gun","items":[{"id":"give","label":"Give me the Glock 17","description":"Adds it.","type":"action"},{"id":"t","label":"T","description":"","type":"toggle","value":true}]}]}"#;
        let p = pages_of(json).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].items.len(), 2);
        assert_eq!(p[0].items[0].toggle, None);
        assert_eq!(p[0].items[1].toggle, Some(true));
        assert!(pages_of("{").is_none());
    }

    #[test]
    fn storage_survives_its_file() {
        let dir = std::env::temp_dir().join(format!("larp-luau-{}", std::process::id()));
        let file = dir.join("t.txt");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(&file, "a\\tb\tsx\\ny\nn\tn1.5\nf\tb1\nbad line\n").unwrap();
        let s = read_storage(&file);
        assert_eq!(s.get("a\tb"), Some(&Val::Str(b"x\ny".to_vec())));
        assert_eq!(s.get("n"), Some(&Val::Num(1.5)));
        assert_eq!(s.get("f"), Some(&Val::Bool(true)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plugins_events_come_as_their_values() {
        EVENTS.lock().unwrap().clear();
        from_plugin("e", r#""gun 00""#);
        from_plugin("e", "at raw text");
        from_plugin("e", "");
        let q: Vec<Val> = EVENTS.lock().unwrap().drain(..).map(|e| e.1).collect();
        assert_eq!(q, vec![Val::Str(b"gun 00".to_vec()), Val::Str(b"at raw text".to_vec()), Val::Nil]);
    }

    #[test]
    fn the_prelude_and_menu_bridge_compile() {
        let s = State::new().unwrap();
        s.load("p", PRELUDE).unwrap();
        s.load("m", MENU_BRIDGE).unwrap();
    }
}
