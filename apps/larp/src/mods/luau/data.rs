//! [nvfix] The values that cross from one script to another, to a plugin or to the disk: VISE's
//! `DataValue` (1.2.1 `plugins/luau`, MIT, letilav0). Nil, booleans, finite numbers, strings and
//! plain tables of them; functions, buffers, userdata and cycles are refused, as VISE refuses them.

use std::ffi::c_int;

use larp_luau::*;

/// How deep a table may nest, and how many values one may carry in all (VISE's limits).
pub(crate) const MOST_DEPTH: u32 = 32;
pub(crate) const MOST_VALUES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Val {
    Nil,
    Bool(bool),
    Num(f64),
    Str(Vec<u8>),
    /// Keys and values in the order Luau gave them; keys are numbers or strings.
    Table(Vec<(Val, Val)>),
}

impl Val {
    fn count(&self) -> usize {
        match self {
            Val::Table(t) => 1 + t.iter().map(|(k, v)| k.count() + v.count()).sum::<usize>(),
            _ => 1,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&[u8]> {
        if let Val::Str(s) = self { Some(s) } else { None }
    }
}

/// The value at `i` of `l`. `Err` says why it cannot be carried.
///
/// # Safety
/// `l` is a live state and `i` a valid index.
pub(crate) unsafe fn read(l: *mut lua_State, i: c_int) -> Result<Val, &'static str> {
    let mut budget = MOST_VALUES;
    // SAFETY: as the caller promises.
    unsafe { read_at(l, i, 0, &mut budget) }
}

unsafe fn read_at(l: *mut lua_State, i: c_int, depth: u32, budget: &mut usize) -> Result<Val, &'static str> {
    if *budget == 0 {
        return Err("value has too many entries");
    }
    *budget -= 1;
    // SAFETY: the caller's state and index.
    unsafe {
        let i = if i < 0 && i > LUA_REGISTRYINDEX { lua_gettop(l) + i + 1 } else { i };
        Ok(match lua_type(l, i) {
            LUA_TNIL | -1 => Val::Nil,
            LUA_TBOOLEAN => Val::Bool(lua_toboolean(l, i) != 0),
            LUA_TNUMBER => {
                let n = lua_tonumberx(l, i, std::ptr::null_mut());
                if !n.is_finite() {
                    return Err("numbers must be finite");
                }
                Val::Num(n)
            }
            LUA_TSTRING => Val::Str(to_bytes(l, i).unwrap_or_default().to_vec()),
            LUA_TTABLE => {
                if depth >= MOST_DEPTH {
                    return Err("table nests too deep (or refers to itself)");
                }
                if lua_checkstack(l, 4) == 0 {
                    return Err("out of stack");
                }
                let mut out = Vec::new();
                lua_pushnil(l);
                while lua_next(l, i) != 0 {
                    let key = match lua_type(l, -2) {
                        LUA_TNUMBER | LUA_TSTRING => read_at(l, -2, depth + 1, budget),
                        _ => Err("table keys must be numbers or strings"),
                    };
                    let val = key.and_then(|k| read_at(l, -1, depth + 1, budget).map(|v| (k, v)));
                    match val {
                        Ok(kv) => out.push(kv),
                        Err(e) => {
                            lua_settop(l, -3);
                            return Err(e);
                        }
                    }
                    lua_settop(l, -2);
                }
                Val::Table(out)
            }
            _ => return Err("only nil, booleans, numbers, strings and tables can be carried"),
        })
    }
}

/// Pushes `v` onto `l` (a table comes as a new table).
///
/// # Safety
/// `l` is a live state.
pub(crate) unsafe fn push(l: *mut lua_State, v: &Val) {
    // SAFETY: the caller's state.
    unsafe {
        lua_checkstack(l, 4);
        match v {
            Val::Nil => lua_pushnil(l),
            Val::Bool(b) => lua_pushboolean(l, c_int::from(*b)),
            Val::Num(n) => lua_pushnumber(l, *n),
            Val::Str(s) => lua_pushlstring(l, s.as_ptr().cast(), s.len()),
            Val::Table(t) => {
                lua_createtable(l, 0, t.len().min(1 << 16) as c_int);
                for (k, v) in t {
                    push(l, k);
                    push(l, v);
                    lua_rawset(l, -3);
                }
            }
        }
    }
}

/// Whether `v` stays within the limits (a value made on the Rust side, from JSON).
pub(crate) fn fits(v: &Val) -> bool {
    v.count() <= MOST_VALUES
}

/// JSON, as VISE's bus and storage carry it. A table whose keys are 1..n is an array; any other
/// table an object (number keys written as their text).
pub(crate) fn to_json(v: &Val) -> serde_json::Value {
    use serde_json::Value as J;
    match v {
        Val::Nil => J::Null,
        Val::Bool(b) => J::Bool(*b),
        Val::Num(n) => {
            if n.fract() == 0.0 && n.abs() < 9.0e15 {
                J::from(*n as i64)
            } else {
                serde_json::Number::from_f64(*n).map_or(J::Null, J::Number)
            }
        }
        Val::Str(s) => J::String(String::from_utf8_lossy(s).into_owned()),
        Val::Table(t) => {
            let mut idx: Vec<(usize, &Val)> = Vec::with_capacity(t.len());
            let array = t.iter().all(|(k, v)| match k {
                Val::Num(n) if n.fract() == 0.0 && *n >= 1.0 && *n <= t.len() as f64 => {
                    idx.push((*n as usize, v));
                    true
                }
                _ => false,
            });
            if array && !t.is_empty() {
                idx.sort_by_key(|e| e.0);
                if idx.iter().enumerate().all(|(i, e)| e.0 == i + 1) {
                    return J::Array(idx.into_iter().map(|e| to_json(e.1)).collect());
                }
            }
            let mut m = serde_json::Map::new();
            for (k, v) in t {
                let key = match k {
                    Val::Str(s) => String::from_utf8_lossy(s).into_owned(),
                    Val::Num(n) => to_json(&Val::Num(*n)).to_string(),
                    _ => continue,
                };
                m.insert(key, to_json(v));
            }
            J::Object(m)
        }
    }
}

pub(crate) fn from_json(j: &serde_json::Value) -> Val {
    use serde_json::Value as J;
    match j {
        J::Null => Val::Nil,
        J::Bool(b) => Val::Bool(*b),
        J::Number(n) => n.as_f64().filter(|f| f.is_finite()).map_or(Val::Nil, Val::Num),
        J::String(s) => Val::Str(s.clone().into_bytes()),
        J::Array(a) => Val::Table(a.iter().enumerate().map(|(i, v)| (Val::Num((i + 1) as f64), from_json(v))).collect()),
        J::Object(o) => Val::Table(o.iter().map(|(k, v)| (Val::Str(k.clone().into_bytes()), from_json(v))).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_round_trip_through_json() {
        let v = Val::Table(vec![
            (Val::Str(b"owned".to_vec()), Val::Table(vec![(Val::Num(1.0), Val::Str(b"stock".to_vec())), (Val::Num(2.0), Val::Str(b"s23".to_vec()))])),
            (Val::Str(b"price".to_vec()), Val::Num(1199.0)),
            (Val::Str(b"on".to_vec()), Val::Bool(true)),
        ]);
        let j = to_json(&v);
        assert_eq!(j["owned"][1], "s23");
        assert_eq!(j["price"], 1199);
        let back = from_json(&j);
        assert_eq!(to_json(&back), j);
        assert!(fits(&back));
    }

    #[test]
    fn a_sparse_table_is_an_object() {
        let v = Val::Table(vec![(Val::Num(2.0), Val::Bool(true))]);
        assert!(to_json(&v).is_object());
        assert_eq!(to_json(&Val::Table(vec![])), serde_json::json!({}));
    }

    #[test]
    fn values_cross_a_state() {
        let s = State::new().unwrap();
        let l = s.raw();
        s.load("t", "return { a = { 1, 2, { deep = 'x' } }, b = 0.5 }").unwrap();
        s.call(0, 1).unwrap();
        // SAFETY: our state, the table on top.
        let v = unsafe { read(l, -1) }.unwrap();
        let j = to_json(&v);
        assert_eq!(j["a"][2]["deep"], "x");
        assert_eq!(j["b"], 0.5);
        // SAFETY: our state.
        unsafe {
            push(l, &v);
            assert_eq!(lua_type(l, -1), LUA_TTABLE);
        }
        s.load("f", "return function() end").unwrap();
        s.call(0, 1).unwrap();
        // SAFETY: our state, a function on top.
        assert!(unsafe { read(l, -1) }.is_err());
    }
}
