//! Luau 0.748 (Roblox, MIT), built from `third-party/luau-0.748` (see `build.rs`): the C API the runner's
//! Luau host uses (`lua.h`, `lualib.h`, `luacode.h`), and [`State`], a sandboxed state that runs a script's
//! source and calls its functions under `lua_pcall`.
//!
//! Luau's errors are C++ exceptions (`LUA_USE_LONGJMP` 0), caught by `lua_pcall`. A host function never raises
//! one ([`State`]'s host functions report failures as values, and `prelude` turns them into errors in Luau), so
//! no exception has to cross a Rust frame; the functions are `C-unwind` all the same.

#![allow(non_camel_case_types)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};

#[repr(C)]
pub struct lua_State {
    _private: [u8; 0],
}

pub type lua_CFunction = unsafe extern "C-unwind" fn(*mut lua_State) -> c_int;
pub type lua_Continuation = Option<unsafe extern "C-unwind" fn(*mut lua_State, c_int) -> c_int>;

/// `lua_Callbacks`' first fields (lua.h): the rest are not touched.
#[repr(C)]
pub struct lua_Callbacks {
    pub userdata: *mut c_void,
    pub interrupt: Option<unsafe extern "C-unwind" fn(*mut lua_State, c_int)>,
    pub panic: Option<unsafe extern "C-unwind" fn(*mut lua_State, c_int)>,
}

pub const LUAI_MAXCSTACK: c_int = 8000;
pub const LUA_REGISTRYINDEX: c_int = -LUAI_MAXCSTACK - 2000;
pub const LUA_GLOBALSINDEX: c_int = -LUAI_MAXCSTACK - 2002;
pub const fn lua_upvalueindex(i: c_int) -> c_int {
    LUA_GLOBALSINDEX - i
}
pub const LUA_MULTRET: c_int = -1;
pub const LUA_OK: c_int = 0;

pub const LUA_TNIL: c_int = 0;
pub const LUA_TBOOLEAN: c_int = 1;
pub const LUA_TLIGHTUSERDATA: c_int = 2;
pub const LUA_TNUMBER: c_int = 3;
pub const LUA_TVECTOR: c_int = 4;
pub const LUA_TSTRING: c_int = 5;
pub const LUA_TTABLE: c_int = 6;
pub const LUA_TFUNCTION: c_int = 7;
pub const LUA_TUSERDATA: c_int = 8;
pub const LUA_TTHREAD: c_int = 9;
pub const LUA_TBUFFER: c_int = 10;

pub const LUA_GCCOLLECT: c_int = 2;
pub const LUA_GCCOUNT: c_int = 3;

unsafe extern "C-unwind" {
    pub fn lua_close(L: *mut lua_State);
    pub fn lua_gettop(L: *mut lua_State) -> c_int;
    pub fn lua_settop(L: *mut lua_State, idx: c_int);
    pub fn lua_pushvalue(L: *mut lua_State, idx: c_int);
    pub fn lua_remove(L: *mut lua_State, idx: c_int);
    pub fn lua_insert(L: *mut lua_State, idx: c_int);
    pub fn lua_type(L: *mut lua_State, idx: c_int) -> c_int;
    pub fn lua_typename(L: *mut lua_State, tp: c_int) -> *const c_char;
    pub fn lua_tonumberx(L: *mut lua_State, idx: c_int, isnum: *mut c_int) -> f64;
    pub fn lua_toboolean(L: *mut lua_State, idx: c_int) -> c_int;
    pub fn lua_tolstring(L: *mut lua_State, idx: c_int, len: *mut usize) -> *const c_char;
    pub fn lua_objlen(L: *mut lua_State, idx: c_int) -> c_int;
    pub fn lua_tobuffer(L: *mut lua_State, idx: c_int, len: *mut usize) -> *mut c_void;
    pub fn lua_pushnil(L: *mut lua_State);
    pub fn lua_pushnumber(L: *mut lua_State, n: f64);
    pub fn lua_pushlstring(L: *mut lua_State, s: *const c_char, l: usize);
    pub fn lua_pushcclosurek(L: *mut lua_State, f: lua_CFunction, debugname: *const c_char, nup: c_int, cont: lua_Continuation);
    pub fn lua_pushboolean(L: *mut lua_State, b: c_int);
    pub fn lua_newbuffer(L: *mut lua_State, sz: usize) -> *mut c_void;
    pub fn lua_getfield(L: *mut lua_State, idx: c_int, k: *const c_char) -> c_int;
    pub fn lua_rawget(L: *mut lua_State, idx: c_int) -> c_int;
    pub fn lua_rawgeti(L: *mut lua_State, idx: c_int, n: c_int) -> c_int;
    pub fn lua_createtable(L: *mut lua_State, narr: c_int, nrec: c_int);
    pub fn lua_setreadonly(L: *mut lua_State, idx: c_int, enabled: c_int);
    pub fn lua_setsafeenv(L: *mut lua_State, idx: c_int, enabled: c_int);
    pub fn lua_setfield(L: *mut lua_State, idx: c_int, k: *const c_char);
    pub fn lua_rawset(L: *mut lua_State, idx: c_int);
    pub fn lua_rawseti(L: *mut lua_State, idx: c_int, n: c_int);
    pub fn luau_load(L: *mut lua_State, chunkname: *const c_char, data: *const c_char, size: usize, env: c_int) -> c_int;
    pub fn lua_pcall(L: *mut lua_State, nargs: c_int, nresults: c_int, errfunc: c_int) -> c_int;
    pub fn lua_gc(L: *mut lua_State, what: c_int, data: c_int) -> c_int;
    pub fn lua_next(L: *mut lua_State, idx: c_int) -> c_int;
    pub fn lua_ref(L: *mut lua_State, idx: c_int) -> c_int;
    pub fn lua_unref(L: *mut lua_State, r: c_int) -> c_int;
    pub fn lua_callbacks(L: *mut lua_State) -> *mut lua_Callbacks;
    pub fn lua_checkstack(L: *mut lua_State, sz: c_int) -> c_int;
    /// Raises the error on top of the stack (a C++ exception, caught by the `lua_pcall` below).
    pub fn lua_error(L: *mut lua_State) -> !;
    pub fn luaL_newstate() -> *mut lua_State;
    pub fn luaL_openlibs(L: *mut lua_State);
    pub fn luaL_sandbox(L: *mut lua_State);
    pub fn luaL_sandboxthread(L: *mut lua_State);
    pub fn luau_compile(source: *const c_char, size: usize, options: *mut c_void, outsize: *mut usize) -> *mut c_char;
}

unsafe extern "C" {
    fn free(p: *mut c_void);
}

/// `lua_pushcfunction`.
///
/// # Safety
/// `l` is a live state.
pub unsafe fn push_function(l: *mut lua_State, f: lua_CFunction, name: &'static CStr) {
    // SAFETY: the caller's state; a static name.
    unsafe { lua_pushcclosurek(l, f, name.as_ptr(), 0, None) };
}

/// Pushes `s` (any bytes).
///
/// # Safety
/// `l` is a live state.
pub unsafe fn push_str(l: *mut lua_State, s: &str) {
    // SAFETY: the caller's state; `s`'s bytes.
    unsafe { lua_pushlstring(l, s.as_ptr().cast(), s.len()) };
}

/// The string at `idx` (numbers too, converted in place as Lua does), lossily as UTF-8.
///
/// # Safety
/// `l` is a live state.
pub unsafe fn to_string(l: *mut lua_State, idx: c_int) -> Option<String> {
    let mut len = 0;
    // SAFETY: the caller's state.
    let p = unsafe { lua_tolstring(l, idx, &mut len) };
    // SAFETY: Luau's string of `len` bytes, alive while it is on the stack.
    (!p.is_null()).then(|| String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) }).into_owned())
}

/// The bytes of the string at `idx` (no conversion of numbers).
///
/// # Safety
/// `l` is a live state; the slice lives while the value is on the stack.
pub unsafe fn to_bytes<'a>(l: *mut lua_State, idx: c_int) -> Option<&'a [u8]> {
    // SAFETY: the caller's state.
    if unsafe { lua_type(l, idx) } != LUA_TSTRING {
        return None;
    }
    let mut len = 0;
    // SAFETY: as above.
    let p = unsafe { lua_tolstring(l, idx, &mut len) };
    // SAFETY: Luau's string of `len` bytes.
    (!p.is_null()).then(|| unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) })
}

/// Compiles `source` to bytecode (on a syntax error, bytecode that fails to load with the message).
pub fn compile(source: &str) -> Vec<u8> {
    let mut size = 0;
    // SAFETY: the source's bytes; default options.
    let p = unsafe { luau_compile(source.as_ptr().cast(), source.len(), std::ptr::null_mut(), &mut size) };
    if p.is_null() {
        return Vec::new();
    }
    // SAFETY: `size` bytes Luau allocated with malloc.
    let out = unsafe { std::slice::from_raw_parts(p.cast::<u8>(), size) }.to_vec();
    // SAFETY: as above.
    unsafe { free(p.cast()) };
    out
}

/// A Luau state with the standard libraries, its globals sandboxed (read-only built-ins) after the host has
/// added its own.
pub struct State {
    l: *mut lua_State,
}

// SAFETY: a state is used by one thread at a time (the owner keeps it behind a lock).
unsafe impl Send for State {}

impl State {
    /// A new state with Luau's libraries.
    pub fn new() -> Option<Self> {
        // SAFETY: Luau's allocator-backed state.
        let l = unsafe { luaL_newstate() };
        if l.is_null() {
            return None;
        }
        // SAFETY: a new state.
        unsafe { luaL_openlibs(l) };
        Some(Self { l })
    }

    pub fn raw(&self) -> *mut lua_State {
        self.l
    }

    /// Makes the built-ins and globals read-only; scripts then run in threads of their own
    /// ([`Self::thread_for`]) whose globals see these.
    pub fn sandbox(&self) {
        // SAFETY: our state.
        unsafe { luaL_sandbox(self.l) };
    }

    /// Loads `source` as `name` and leaves its function on the stack, or returns the error.
    pub fn load(&self, name: &str, source: &str) -> Result<(), String> {
        let code = compile(source);
        let chunk = CString::new(format!("={name}")).unwrap_or_default();
        // SAFETY: our state; the bytecode's bytes.
        let r = unsafe { luau_load(self.l, chunk.as_ptr(), code.as_ptr().cast(), code.len(), 0) };
        if r == LUA_OK {
            Ok(())
        } else {
            // SAFETY: the message on the stack.
            let msg = unsafe { to_string(self.l, -1) }.unwrap_or_else(|| "load failed".into());
            // SAFETY: as above.
            unsafe { lua_settop(self.l, -2) };
            Err(msg)
        }
    }

    /// Calls the function under `nargs` arguments on the stack, protected; leaves `nresults` results.
    pub fn call(&self, nargs: c_int, nresults: c_int) -> Result<(), String> {
        // SAFETY: our state, the function and its arguments on top.
        let r = unsafe { lua_pcall(self.l, nargs, nresults, 0) };
        if r == LUA_OK {
            Ok(())
        } else {
            // SAFETY: the message on the stack.
            let msg = unsafe { to_string(self.l, -1) }.unwrap_or_else(|| "error".into());
            // SAFETY: as above.
            unsafe { lua_settop(self.l, -2) };
            Err(msg)
        }
    }

    /// Kilobytes the state holds.
    pub fn memory_kb(&self) -> i32 {
        // SAFETY: our state.
        unsafe { lua_gc(self.l, LUA_GCCOUNT, 0) }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // SAFETY: our state, no longer used.
        unsafe { lua_close(self.l) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_luau() {
        let s = State::new().unwrap();
        s.load("t", "local t = {} for i = 1, 10 do t[i] = i * i end return #t, t[10], string.format('%d', 7)").unwrap();
        s.call(0, 3).unwrap();
        // SAFETY: the three results.
        unsafe {
            assert_eq!(lua_tonumberx(s.raw(), -3, std::ptr::null_mut()), 10.0);
            assert_eq!(lua_tonumberx(s.raw(), -2, std::ptr::null_mut()), 100.0);
            assert_eq!(to_string(s.raw(), -1).as_deref(), Some("7"));
        }
    }

    #[test]
    fn reports_syntax_and_run_errors() {
        let s = State::new().unwrap();
        assert!(s.load("bad", "local = 1").unwrap_err().contains("bad"));
        s.load("err", "error('boom')").unwrap();
        assert!(s.call(0, 0).unwrap_err().contains("boom"));
    }
}
