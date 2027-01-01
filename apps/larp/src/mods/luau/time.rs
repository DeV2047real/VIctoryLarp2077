//! [nvfix] `vise.time` and `vise.perf.now_ms`, after VISE 1.2.1 (MIT, letilav0): Unix seconds,
//! calendar fields, `strftime` dates through the C runtime (local time, or UTC after `!`), a
//! steady clock.

use std::ffi::{c_char, c_int};
use std::sync::OnceLock;
use std::time::Instant;

use super::data::Val;

/// The C runtime's `struct tm`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Tm {
    sec: c_int,
    min: c_int,
    hour: c_int,
    mday: c_int,
    mon: c_int,
    year: c_int,
    wday: c_int,
    yday: c_int,
    isdst: c_int,
}

unsafe extern "C" {
    fn _localtime64_s(tm: *mut Tm, time: *const i64) -> c_int;
    fn _gmtime64_s(tm: *mut Tm, time: *const i64) -> c_int;
    fn strftime(out: *mut c_char, size: usize, format: *const c_char, tm: *const Tm) -> usize;
}

/// The latest time the runtime shows in UTC (3000-12-31 23:59:59).
const LAST_UTC: i64 = 32_535_215_999;

pub(crate) fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0).floor()
}

/// Seconds on a steady clock since the scripts' start.
pub(crate) fn clock() -> f64 {
    start().elapsed().as_secs_f64()
}

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

pub(crate) fn now_ms() -> f64 {
    start().elapsed().as_secs_f64() * 1000.0
}

/// Days from 1970-01-01 to `y-m-d` (proleptic Gregorian; month and day may run over).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    // Months past 12 or before 1 carry into the year, as `mktime` does.
    let y = y + (m - 1).div_euclid(12);
    let m = (m - 1).rem_euclid(12) + 1;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `now(fields)`: the fields read as UTC (hour 12 when not given).
pub(crate) fn from_fields(f: &[(Val, Val)]) -> Result<f64, String> {
    let get = |k: &str, default: Option<f64>| -> Result<f64, String> {
        match f.iter().find(|(key, _)| key.as_str() == Some(k.as_bytes())).map(|e| &e.1) {
            Some(Val::Num(n)) if n.is_finite() && n.abs() <= 1.0e6 => Ok(n.trunc()),
            Some(Val::Num(_)) => Err(format!("date field '{k}' is out of range")),
            Some(Val::Nil) | None => default.ok_or_else(|| format!("date field '{k}' is missing")),
            Some(_) => Err(format!("date field '{k}' must be a number")),
        }
    };
    let (y, m, d) = (get("year", None)?, get("month", None)?, get("day", None)?);
    let (h, mi, s) = (get("hour", Some(12.0))?, get("min", Some(0.0))?, get("sec", Some(0.0))?);
    let t = days_from_civil(y as i64, m as i64, d as i64) * 86_400 + h as i64 * 3600 + mi as i64 * 60 + s as i64;
    if t < 0 {
        return Err("time before 1970 cannot be represented".into());
    }
    Ok(t as f64)
}

/// The conversions `strftime` is given (the C runtime stops the process on one it does not know).
fn format_ok(format: &str) -> bool {
    let b = format.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let mut k = i + 1;
            if b.get(k) == Some(&b'#') {
                k += 1;
            }
            match b.get(k) {
                Some(c) if b"aAbBcCdDeFgGhHIjmMnprRStTuUVwWxXyYzZ%".contains(c) => i = k + 1,
                _ => return false,
            }
        } else {
            i += 1;
        }
    }
    true
}

fn broken_down(t: f64, utc: bool) -> Result<Tm, String> {
    if !t.is_finite() || t < 0.0 || t.abs() > 1.0e15 {
        return Err("time cannot be represented".into());
    }
    let t = t.floor() as i64;
    if utc && t > LAST_UTC {
        return Err("time cannot be represented".into());
    }
    let mut tm = Tm::default();
    // SAFETY: our `tm` and time.
    let r = unsafe { if utc { _gmtime64_s(&mut tm, &t) } else { _localtime64_s(&mut tm, &t) } };
    if r != 0 {
        return Err("time cannot be represented".into());
    }
    Ok(tm)
}

/// `date(format, time)`: a string, or the fields for `*t` / `!*t`.
pub(crate) fn date(format: Option<&str>, t: Option<f64>) -> Result<Val, String> {
    let format = format.unwrap_or("%c");
    let (utc, format) = match format.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, format),
    };
    let tm = broken_down(t.unwrap_or_else(unix_now), utc)?;
    if format == "*t" {
        let n = |k: &str, v: c_int| (Val::Str(k.as_bytes().to_vec()), Val::Num(f64::from(v)));
        return Ok(Val::Table(vec![
            n("year", tm.year + 1900),
            n("month", tm.mon + 1),
            n("day", tm.mday),
            n("hour", tm.hour),
            n("min", tm.min),
            n("sec", tm.sec),
            n("wday", tm.wday + 1),
            n("yday", tm.yday + 1),
            (Val::Str(b"isdst".to_vec()), Val::Bool(tm.isdst > 0)),
        ]));
    }
    if format.len() > 256 || format.contains('\0') || !format_ok(format) {
        return Err("invalid date format".into());
    }
    if format.is_empty() {
        return Ok(Val::Str(Vec::new()));
    }
    let Ok(cformat) = std::ffi::CString::new(format) else { return Err("invalid date format".into()) };
    let mut buf = vec![0u8; 1024];
    // SAFETY: a checked format, our buffer and `tm`.
    let n = unsafe { strftime(buf.as_mut_ptr().cast(), buf.len(), cformat.as_ptr(), &tm) };
    buf.truncate(n);
    Ok(Val::Str(buf))
}

pub(crate) fn diff(a: f64, b: f64) -> Result<f64, String> {
    if !(a.is_finite() && b.is_finite() && a.abs() <= 1.0e15 && b.abs() <= 1.0e15) {
        return Err("times must be finite and within 10^15 seconds of 1970".into());
    }
    Ok(a - b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_read_as_utc() {
        let f = |y: f64, m: f64, d: f64| vec![
            (Val::Str(b"year".to_vec()), Val::Num(y)),
            (Val::Str(b"month".to_vec()), Val::Num(m)),
            (Val::Str(b"day".to_vec()), Val::Num(d)),
        ];
        assert_eq!(from_fields(&f(1970.0, 1.0, 1.0)), Ok(43_200.0));
        assert_eq!(from_fields(&f(2027.0, 1.0, 1.0)), Ok(1_798_761_600.0 + 43_200.0));
        assert_eq!(from_fields(&f(2026.0, 13.0, 1.0)), from_fields(&f(2027.0, 1.0, 1.0)));
        assert!(from_fields(&f(1969.0, 1.0, 1.0)).is_err());
    }

    #[test]
    fn dates_are_strftime_s() {
        assert_eq!(date(Some("!%Y-%m-%d %H:%M:%S"), Some(0.0)), Ok(Val::Str(b"1970-01-01 00:00:00".to_vec())));
        assert_eq!(date(Some("!%H"), Some(1_798_761_600.0 + 3600.0)), Ok(Val::Str(b"01".to_vec())));
        let Ok(Val::Table(t)) = date(Some("!*t"), Some(86_400.0)) else { panic!() };
        assert!(t.contains(&(Val::Str(b"day".to_vec()), Val::Num(2.0))));
        assert!(date(Some("%Q"), Some(0.0)).is_err(), "unknown conversions are refused");
        assert!(date(Some("!%Y"), Some(-1.0)).is_err());
        assert!(date(None, None).is_ok());
        assert_eq!(diff(5.5, 2.0), Ok(3.5));
        assert!(clock() >= 0.0 && now_ms() >= 0.0);
    }
}
