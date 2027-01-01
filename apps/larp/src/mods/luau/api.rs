//! [nvfix] The host functions of `vise.time`, `perf`, `timer`, `input`, `audio`, `memory`, `hot`
//! and `exports`, after VISE 1.2.1's `plugins/luau/src/plugin.cpp` (MIT, letilav0). Each answers
//! `true, ...` or `false, message` (the prelude raises the message).

use std::ffi::c_int;
use std::path::Path;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use larp_luau::*;

use super::data::{self, Val};
use super::{EXPORTS, MOST_EXPORTS, MOST_TIMERS, NEXT_TIMER, Script, Timer, audio, current, fail, input, number_at, text_at, time};

unsafe fn ok_num(l: *mut lua_State, v: f64) -> c_int {
    // SAFETY: the caller's state.
    unsafe {
        lua_pushboolean(l, 1);
        lua_pushnumber(l, v);
    }
    2
}

unsafe fn ok_bool(l: *mut lua_State, v: bool) -> c_int {
    // SAFETY: the caller's state.
    unsafe {
        lua_pushboolean(l, 1);
        lua_pushboolean(l, c_int::from(v));
    }
    2
}

unsafe fn ok_str(l: *mut lua_State, v: &str) -> c_int {
    // SAFETY: the caller's state.
    unsafe {
        lua_pushboolean(l, 1);
        push_str(l, v);
    }
    2
}

unsafe fn ok_val(l: *mut lua_State, v: &Val) -> c_int {
    // SAFETY: the caller's state.
    unsafe {
        lua_pushboolean(l, 1);
        data::push(l, v);
    }
    2
}

fn table(entries: Vec<(&str, Val)>) -> Val {
    Val::Table(entries.into_iter().map(|(k, v)| (Val::Str(k.as_bytes().to_vec()), v)).collect())
}

fn me(s: &Script) -> usize {
    std::ptr::from_ref(s) as usize
}

// ---------------------------------------------------------------- time, perf

pub(super) unsafe extern "C-unwind" fn h_t_now(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        match lua_type(l, 1) {
            LUA_TNIL | -1 => ok_num(l, time::unix_now()),
            LUA_TTABLE => match data::read(l, 1) {
                Ok(Val::Table(f)) => match time::from_fields(&f) {
                    Ok(t) => ok_num(l, t),
                    Err(e) => fail(l, &e),
                },
                Ok(_) => fail(l, "date fields must be a table"),
                Err(e) => fail(l, e),
            },
            _ => fail(l, "bad argument #1 to 'now' (table expected)"),
        }
    }
}

pub(super) unsafe extern "C-unwind" fn h_t_date(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let format = match lua_type(l, 1) {
            LUA_TNIL | -1 => None,
            LUA_TSTRING => text_at(l, 1).map(|b| String::from_utf8_lossy(&b).into_owned()),
            _ => return fail(l, "bad argument #1 to 'date' (string expected)"),
        };
        let t = match lua_type(l, 2) {
            LUA_TNIL | -1 => None,
            LUA_TNUMBER => number_at(l, 2),
            _ => return fail(l, "bad argument #2 to 'date' (number expected)"),
        };
        match time::date(format.as_deref(), t) {
            Ok(v) => ok_val(l, &v),
            Err(e) => fail(l, &e),
        }
    }
}

pub(super) unsafe extern "C-unwind" fn h_t_diff(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        match (number_at(l, 1), number_at(l, 2)) {
            (Some(a), Some(b)) => match time::diff(a, b) {
                Ok(d) => ok_num(l, d),
                Err(e) => fail(l, &e),
            },
            _ => fail(l, "diff expects two numbers"),
        }
    }
}

pub(super) unsafe extern "C-unwind" fn h_perf_now(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { lua_pushnumber(l, time::now_ms()) };
    1
}

pub(super) unsafe extern "C-unwind" fn h_perf_stats(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state; the host is locked by the tick that runs this script, and its
    // scripts are read through the pointers the tick holds.
    unsafe {
        let all = super::all_scripts();
        let mut rows: Vec<(String, super::Perf, i32, usize, usize)> =
            all.iter().map(|&p| { let s = &*p; (s.name.clone(), s.perf, s.state.memory_kb(), s.ticks.len() + s.huds.len(), s.timers.len()) }).collect();
        let avg = |p: &super::Perf| if p.ticks == 0 { 0.0 } else { p.total_ms / p.ticks as f64 };
        rows.sort_by(|a, b| avg(&b.1).total_cmp(&avg(&a.1)));
        let total_last: f64 = rows.iter().map(|r| r.1.last_ms).sum();
        let total_avg: f64 = rows.iter().map(|r| avg(&r.1)).sum();
        let total_max = rows.iter().map(|r| r.1.max_ms).fold(0.0, f64::max);
        let ticks = rows.iter().map(|r| r.1.ticks).max().unwrap_or(0);
        let scripts = Val::Table(
            rows.iter()
                .enumerate()
                .map(|(i, (name, p, kb, handlers, timers))| {
                    (Val::Num((i + 1) as f64), table(vec![
                        ("name", Val::Str(name.as_bytes().to_vec())),
                        ("ticks", Val::Num(p.ticks as f64)),
                        ("last_ms", Val::Num(p.last_ms)),
                        ("avg_ms", Val::Num(avg(p))),
                        ("max_ms", Val::Num(p.max_ms)),
                        ("total_ms", Val::Num(p.total_ms)),
                        ("memory_kb", Val::Num(f64::from(*kb))),
                        ("handlers", Val::Num(*handlers as f64)),
                        ("timers", Val::Num(*timers as f64)),
                    ]))
                })
                .collect(),
        );
        let v = table(vec![
            ("ticks", Val::Num(ticks as f64)),
            ("total_last_ms", Val::Num(total_last)),
            ("total_avg_ms", Val::Num(total_avg)),
            ("total_max_ms", Val::Num(total_max)),
            ("scripts", scripts),
        ]);
        ok_val(l, &v)
    }
}

pub(super) unsafe extern "C-unwind" fn h_perf_reset(_l: *mut lua_State) -> c_int {
    // SAFETY: as `h_perf_stats`.
    unsafe {
        for p in super::all_scripts() {
            (*p).perf = super::Perf::default();
        }
    }
    0
}

// ---------------------------------------------------------------- timers

unsafe fn add_timer(l: *mut lua_State, repeat: bool) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let Some(ms) = number_at(l, 1).filter(|v| v.is_finite() && *v >= 0.0) else {
            return fail(l, "timer delay must be a finite number of milliseconds >= 0");
        };
        if lua_type(l, 2) != LUA_TFUNCTION {
            return fail(l, "expected a function");
        }
        if s.timers.len() >= MOST_TIMERS {
            return fail(l, "Luau timer limit exceeded");
        }
        let wait = Duration::from_secs_f64(ms.min(1.0e9) / 1000.0);
        let every = repeat.then(|| wait.max(Duration::from_millis(1)));
        let id = NEXT_TIMER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let f = lua_ref(l, 2);
        s.timers.push(Timer { id, due: Instant::now() + every.unwrap_or(wait), every, f });
        ok_num(l, id as f64)
    }
}

pub(super) unsafe extern "C-unwind" fn h_tm_after(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { add_timer(l, false) }
}

pub(super) unsafe extern "C-unwind" fn h_tm_every(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { add_timer(l, true) }
}

pub(super) unsafe extern "C-unwind" fn h_tm_cancel(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let id = number_at(l, 1).unwrap_or(0.0) as u64;
        match s.timers.iter().position(|t| t.id == id) {
            Some(i) => {
                let t = s.timers.remove(i);
                lua_unref(l, t.f);
                ok_bool(l, true)
            }
            None => ok_bool(l, false),
        }
    }
}

pub(super) unsafe extern "C-unwind" fn h_tm_clear(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let n = s.timers.len();
        for t in s.timers.drain(..) {
            lua_unref(l, t.f);
        }
        ok_num(l, n as f64)
    }
}

// ---------------------------------------------------------------- input

/// A key from a VK number or a name; warns once per script of an unknown name.
unsafe fn key_arg(l: *mut lua_State, s: &mut Script) -> Option<u8> {
    // SAFETY: the script's state.
    unsafe {
        match lua_type(l, 1) {
            LUA_TNUMBER => number_at(l, 1).filter(|v| (0.0..=255.0).contains(v)).map(|v| v as u8),
            LUA_TSTRING => {
                let name = String::from_utf8_lossy(&text_at(l, 1).unwrap_or_default()).into_owned();
                let k = input::key_code(&name);
                if k.is_none() && s.edges.warned.len() < 64 && !s.edges.warned.contains(&name) {
                    tracing::warn!(script = %s.name, key = %name, "luau: unknown key name");
                    s.edges.warned.push(name);
                }
                k
            }
            _ => None,
        }
    }
}

pub(super) unsafe extern "C-unwind" fn h_in_key(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let vk = number_at(l, 1).filter(|v| (0.0..=255.0).contains(v)).map(|v| v as u8);
        ok_bool(l, vk.is_some_and(input::key_down))
    }
}

pub(super) unsafe extern "C-unwind" fn h_in_down(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let down = key_arg(l, s).is_some_and(input::key_down);
        ok_bool(l, down)
    }
}

pub(super) unsafe extern "C-unwind" fn h_in_pressed(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let pressed = match key_arg(l, s) {
            Some(vk) => s.edges.key_pressed(vk),
            None => false,
        };
        ok_bool(l, pressed)
    }
}

unsafe fn pad_arg(l: *mut lua_State, s: &mut Script) -> Option<input::PadButton> {
    // SAFETY: the script's state.
    unsafe {
        let name = String::from_utf8_lossy(&text_at(l, 1)?).into_owned();
        let b = input::pad_button(&name);
        if b.is_none() && s.edges.warned.len() < 64 && !s.edges.warned.contains(&name) {
            tracing::warn!(script = %s.name, button = %name, "luau: unknown pad button name");
            s.edges.warned.push(name);
        }
        b
    }
}

pub(super) unsafe extern "C-unwind" fn h_pad_connected(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { ok_bool(l, input::pad_connected()) }
}

pub(super) unsafe extern "C-unwind" fn h_pad_down(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let down = pad_arg(l, s).is_some_and(input::pad_down);
        ok_bool(l, down)
    }
}

pub(super) unsafe extern "C-unwind" fn h_pad_pressed(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let pressed = match pad_arg(l, s) {
            Some(b) => s.edges.pad_pressed(b),
            None => false,
        };
        ok_bool(l, pressed)
    }
}

pub(super) unsafe extern "C-unwind" fn h_pad_axis(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let name = text_at(l, 1).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        ok_num(l, input::pad_axis(&name).unwrap_or(0.0))
    }
}

pub(super) unsafe extern "C-unwind" fn h_pad_type(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { ok_str(l, input::pad_type()) }
}

pub(super) unsafe extern "C-unwind" fn h_pad_name(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        lua_pushboolean(l, 1);
        match input::pad_type() {
            "dualsense" => push_str(l, "DualSense Wireless Controller"),
            "xbox" => push_str(l, "Xbox Controller"),
            _ => lua_pushnil(l),
        }
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_pad_backend(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe { ok_str(l, if input::pad_connected() { "gameinput" } else { "none" }) }
}

// ---------------------------------------------------------------- audio

/// A sound file under the script's folder.
fn sound_file(s: &Script, path: &[u8]) -> Option<std::path::PathBuf> {
    let text = std::str::from_utf8(path).ok()?.replace('\\', "/");
    let p = Path::new(&text);
    if text.is_empty() || text.len() > 1024 || p.is_absolute() || text.contains(':') {
        return None;
    }
    if p.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return None;
    }
    Some(s.lib.parent()?.join(p))
}

pub(super) unsafe extern "C-unwind" fn h_au_play(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let ok = text_at(l, 1).and_then(|p| sound_file(s, &p)).is_some_and(|f| audio::play(&f));
        ok_bool(l, ok)
    }
}

unsafe fn xyz(l: *mut lua_State, from: c_int) -> Option<[f64; 3]> {
    // SAFETY: the caller's state.
    unsafe {
        let v = [number_at(l, from)?, number_at(l, from + 1)?, number_at(l, from + 2)?];
        v.iter().all(|x| x.is_finite()).then_some(v)
    }
}

/// `opts.<key>` of the table at `i`, a finite number.
unsafe fn opt_field(l: *mut lua_State, i: c_int, key: &std::ffi::CStr) -> Option<f64> {
    // SAFETY: the caller's state; the field read is popped.
    unsafe {
        if lua_type(l, i) != LUA_TTABLE {
            return None;
        }
        lua_getfield(l, i, key.as_ptr());
        let v = number_at(l, -1).filter(|v| v.is_finite());
        lua_settop(l, -2);
        v
    }
}

pub(super) unsafe extern "C-unwind" fn h_au_play_at(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let Some(at) = xyz(l, 2) else { return fail(l, "play_at expects x, y, z") };
        let volume = opt_field(l, 5, c"volume").unwrap_or(1.0).clamp(0.0, 4.0);
        let near = opt_field(l, 5, c"near").unwrap_or(2.0).max(0.0);
        let far = opt_field(l, 5, c"far").unwrap_or(40.0).max(near + 0.01);
        let id = text_at(l, 1).and_then(|p| sound_file(s, &p)).and_then(|f| audio::play_at(me(s), &f, at, volume, near, far, s.listener));
        lua_pushboolean(l, 1);
        match id {
            Some(id) => lua_pushnumber(l, id as f64),
            None => lua_pushnil(l),
        }
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_au_move(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let id = number_at(l, 1).unwrap_or(0.0) as u64;
        let ok = xyz(l, 2).is_some_and(|at| audio::move_to(me(s), id, at, s.listener));
        ok_bool(l, ok)
    }
}

pub(super) unsafe extern "C-unwind" fn h_au_stop(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let id = number_at(l, 1).unwrap_or(0.0) as u64;
        ok_bool(l, audio::stop(me(s), id))
    }
}

pub(super) unsafe extern "C-unwind" fn h_au_playing(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let id = number_at(l, 1).unwrap_or(0.0) as u64;
        ok_bool(l, audio::playing(me(s), id))
    }
}

pub(super) unsafe extern "C-unwind" fn h_au_listener(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        match (xyz(l, 1), number_at(l, 4).filter(|h| h.is_finite())) {
            (Some([x, y, z]), Some(h)) => {
                s.listener = Some([x, y, z, h]);
                lua_pushboolean(l, 1);
                1
            }
            _ => fail(l, "listener expects x, y, z, heading"),
        }
    }
}

// ---------------------------------------------------------------- memory

fn address(l: *mut lua_State, i: c_int) -> Option<u64> {
    // SAFETY: the script's state.
    unsafe {
        match lua_type(l, i) {
            LUA_TSTRING => super::parse_u64(&String::from_utf8_lossy(&text_at(l, i)?)),
            LUA_TNUMBER => number_at(l, i).filter(|v| v.is_finite() && *v >= 0.0 && *v < 1.8e19).map(|v| v as u64),
            _ => None,
        }
    }
}

/// Reads `n` bytes at `at` through the kernel (unreadable memory is `None`, never a crash).
fn read_bytes(at: u64, n: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if at < 0x10000 {
        return None;
    }
    let mut out = vec![0u8; n];
    let mut done = 0usize;
    // SAFETY: the kernel checks the source; the destination is ours.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as usize as *const _, out.as_mut_ptr().cast(), n, &mut done) };
    (ok != 0 && done == n).then_some(out)
}

pub(super) unsafe extern "C-unwind" fn h_mem_read(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let n = number_at(l, 2).filter(|v| (1.0..=4096.0).contains(v)).map(|v| v as usize);
        lua_pushboolean(l, 1);
        match address(l, 1).zip(n).and_then(|(at, n)| read_bytes(at, n)) {
            Some(b) => {
                let p = lua_newbuffer(l, b.len()).cast::<u8>();
                std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
            }
            None => lua_pushnil(l),
        }
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_mem_string(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        lua_pushboolean(l, 1);
        match address(l, 1).and_then(super::read_c_string) {
            Some(t) => lua_pushlstring(l, t.as_ptr().cast(), t.len()),
            None => lua_pushnil(l),
        }
    }
    2
}

// ---------------------------------------------------------------- hot, exports

pub(super) unsafe extern "C-unwind" fn h_hot_keep(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        if let Some(old) = s.hot.take() {
            lua_unref(l, old);
        }
        match lua_type(l, 1) {
            LUA_TFUNCTION => s.hot = Some(lua_ref(l, 1)),
            LUA_TNIL | -1 => {}
            _ => return fail(l, "keep expects a function or nil"),
        }
        lua_pushboolean(l, 1);
    }
    1
}

fn export_name(l: *mut lua_State) -> Option<String> {
    // SAFETY: the script's state.
    let n = unsafe { text_at(l, 1) }?;
    (!n.is_empty() && n.len() <= 128 && !n.contains(&0)).then(|| String::from_utf8_lossy(&n).into_owned())
}

pub(super) unsafe extern "C-unwind" fn h_ex_provide(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let Some(name) = export_name(l) else { return fail(l, "export name must be 1..128 bytes without NUL") };
        if lua_type(l, 2) != LUA_TFUNCTION {
            return fail(l, "expected a function");
        }
        let mut ex = EXPORTS.lock().unwrap_or_else(PoisonError::into_inner);
        match ex.iter().position(|e| e.0 == name) {
            Some(i) if ex[i].1 != me(s) => return fail(l, &format!("'{name}' is already provided by another script")),
            Some(i) => {
                lua_unref(l, ex[i].2);
                ex[i].2 = lua_ref(l, 2);
            }
            None if ex.len() >= MOST_EXPORTS => return fail(l, "export limit exceeded"),
            None => ex.push((name, me(s), lua_ref(l, 2))),
        }
        lua_pushboolean(l, 1);
    }
    1
}

pub(super) unsafe extern "C-unwind" fn h_ex_revoke(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let name = export_name(l).unwrap_or_default();
        let mut ex = EXPORTS.lock().unwrap_or_else(PoisonError::into_inner);
        match ex.iter().position(|e| e.0 == name && e.1 == me(s)) {
            Some(i) => {
                let (_, _, f) = ex.remove(i);
                lua_unref(l, f);
                ok_bool(l, true)
            }
            None => ok_bool(l, false),
        }
    }
}

pub(super) unsafe extern "C-unwind" fn h_ex_has(l: *mut lua_State) -> c_int {
    let name = export_name(l).unwrap_or_default();
    let has = EXPORTS.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|e| e.0 == name);
    // SAFETY: the script's state.
    unsafe { lua_pushboolean(l, c_int::from(has)) };
    1
}

pub(super) unsafe extern "C-unwind" fn h_ex_list(l: *mut lua_State) -> c_int {
    let mut names: Vec<String> = EXPORTS.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|e| e.0.clone()).collect();
    names.sort();
    // SAFETY: the script's state.
    unsafe {
        lua_createtable(l, names.len() as c_int, 0);
        for (i, n) in names.iter().enumerate() {
            push_str(l, n);
            lua_rawseti(l, -2, i as c_int + 1);
        }
    }
    1
}

/// Arguments and results an export carries: 16 of each, 1024 values in all.
const MOST_CARRIED: usize = 16;

/// `exports.call(name, ...)`: runs the provider's function in its own state, the arguments and
/// results copied across.
pub(super) unsafe extern "C-unwind" fn h_ex_call(l: *mut lua_State) -> c_int {
    let Some(caller) = current() else { return 0 };
    // SAFETY: the caller's state; the provider's is another script's (or the same), alive while
    // the host is (the tick holds it), used on this thread only.
    unsafe {
        let name = export_name(l).unwrap_or_default();
        let fail_with = |l, e: &str| fail(l, &format!("vise.exports.call('{name}') failed: {e}"));
        let found = EXPORTS.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|e| e.0 == name).map(|e| (e.1, e.2));
        let Some((provider, f)) = found else { return fail_with(l, "not provided") };
        let given = (lua_gettop(l) - 1).max(0) as usize;
        if given > MOST_CARRIED {
            return fail_with(l, "too many arguments");
        }
        let mut args = Vec::with_capacity(given);
        for i in 0..given {
            match data::read(l, i as c_int + 2) {
                Ok(v) => args.push(v),
                Err(e) => return fail_with(l, &format!("argument {}: {e}", i + 1)),
            }
        }
        if !data::fits(&Val::Table(args.iter().map(|a| (Val::Nil, a.clone())).collect())) {
            return fail_with(l, "arguments too large");
        }
        let target = provider as *mut Script;
        let pl = (*target).state.raw();
        let top = lua_gettop(pl);
        lua_checkstack(pl, MOST_CARRIED as c_int + 4);
        lua_rawgeti(pl, LUA_REGISTRYINDEX, f);
        for a in &args {
            data::push(pl, a);
        }
        let previous = super::CURRENT.with(|c| c.replace(target));
        let status = lua_pcall(pl, args.len() as c_int, LUA_MULTRET, 0);
        super::CURRENT.with(|c| c.set(previous));
        let _ = caller;
        if status != LUA_OK {
            let e = to_string(pl, -1).unwrap_or_else(|| "error".into());
            lua_settop(pl, top);
            return fail_with(l, &e);
        }
        let n = (lua_gettop(pl) - top).max(0) as usize;
        let mut results = Vec::with_capacity(n);
        let mut bad = None;
        for i in 0..n.min(MOST_CARRIED) {
            match data::read(pl, top + 1 + i as c_int) {
                Ok(v) => results.push(v),
                Err(e) => {
                    bad = Some(format!("result {}: {e}", i + 1));
                    break;
                }
            }
        }
        lua_settop(pl, top);
        if n > MOST_CARRIED {
            return fail_with(l, "too many results");
        }
        if let Some(e) = bad {
            return fail_with(l, &e);
        }
        lua_checkstack(l, results.len() as c_int + 2);
        lua_pushboolean(l, 1);
        for r in &results {
            data::push(l, r);
        }
        results.len() as c_int + 1
    }
}
