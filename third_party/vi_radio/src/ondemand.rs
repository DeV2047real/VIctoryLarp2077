//! Research (read-only): the radio's ON DEMAND tab. `dump_on_demand = true` in vi_radio.toml turns it on; off by
//! default. On 1.0.2.1 the tab plays through station 140 of the radio object's station list (spotify-radio-kerosene's
//! note, MIT). At start-up this logs every station past the wheel, then station 140, its asset record and what its
//! pointers point at, one level deep. Then a thread of ours compares station 140 and the radio object 4 times a second
//! and logs each field that changed, so browsing shows and episodes, playing, pausing and scrubbing (L2/R2) show
//! which fields hold the show, the episode and the play position. Nothing here writes game memory.
use crate::game::*;
use crate::log;
use crate::probe::{dump, readable};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

pub const ON_DEMAND_INDEX: usize = 140;
const ST_WATCH: usize = 0x670;  // the station struct (setup::ST_SIZE)
const R_WATCH: usize = 0x1100;  // the radio object, past O_ON
const NOISY_AFTER: u32 = 20;    // a field that changed this often is a clock or counter: logged no more
const LINES_PER_TICK: usize = 60;

fn enabled() -> bool {
    let toml = std::fs::read_to_string(crate::our_dir().join("vi_radio.toml")).unwrap_or_default();
    crate::link::toml_bool(&toml, "dump_on_demand").unwrap_or(false)
}

pub fn start(image: usize, r: usize) {
    let _ = std::thread::Builder::new().name("odexp".into()).spawn(crate::odnames::experiment);
    let _ = std::thread::Builder::new().name("odcat2".into()).spawn(crate::odnames::catalog);
    if !enabled() { return; }
    unsafe { survey(image, r); }
    let _ = std::thread::Builder::new().name("ondemand".into()).spawn(move || unsafe { watch(image, r) });
}

unsafe fn survey(image: usize, r: usize) {
    let count = station_count(r) as usize;
    let wheel = wheel_count(r) as usize;
    log(&format!("ondemand: stations {count}, wheel {wheel}; the ones past the wheel:"));
    for i in wheel..count {
        let st = station_at(r, i);
        if st == 0 || !readable(st, ST_WATCH) { log(&format!("  [{i}] {st:#x} (not readable)")); continue; }
        log(&format!("  [{i}] {st:#x} hash {:#010x} streams {}", station_hash(st), rd(st + 0x14)));
    }
    let st = on_demand_station(r);
    if st == 0 || !readable(st, ST_WATCH) { log("ondemand: station 140 not readable"); return; }
    dump(image, st, ST_WATCH, "ondemand: station 140");
    let asset = rq(st + ST_ASSET);
    if readable(asset, 0x400) { dump(image, asset, 0x400, "ondemand: station 140 asset"); }
    // one level deep: every heap pointer inside the station
    let mut seen = HashSet::new();
    for off in (0..ST_WATCH).step_by(8) {
        let p = rq(st + off);
        let inside = p >= st && p < st + ST_WATCH;
        let in_image = p >= image && p < image + 0x10000000;
        if p < 0x10000 || inside || in_image || p & 7 != 0 || !seen.insert(p) { continue; }
        if readable(p, 0x100) { dump(image, p, 0x100, &format!("ondemand: station 140 +{off:#x} ->")); }
    }
}

struct Watched { name: &'static str, base: usize, len: usize, last: Vec<u8>, changes: HashMap<usize, u32> }

impl Watched {
    unsafe fn new(name: &'static str, base: usize, len: usize) -> Self {
        Watched { name, base, len, last: snapshot(base, len), changes: HashMap::new() }
    }
    unsafe fn diff(&mut self, lines: &mut Vec<String>) {
        if !readable(self.base, self.len) { return; }
        let now = snapshot(self.base, self.len);
        for off in (0..self.len).step_by(4) {
            let (old, new) = (&self.last[off..off + 4], &now[off..off + 4]);
            if old == new { continue; }
            let n = self.changes.entry(off).or_insert(0);
            *n += 1;
            if *n == NOISY_AFTER { lines.push(format!("{} +{off:#x}: changes all the time (a clock?), not logged any more", self.name)); }
            if *n >= NOISY_AFTER || lines.len() >= LINES_PER_TICK { continue; }
            let o = u32::from_le_bytes(old.try_into().unwrap());
            let v = u32::from_le_bytes(new.try_into().unwrap());
            let mut s = format!("{} +{off:#x}: {o:#010x} -> {v:#010x}", self.name);
            let f = f32::from_bits(v);
            if f.is_finite() && f.abs() > 0.001 && f.abs() < 1.0e7 { let _ = write!(s, " (f32 {f})"); }
            lines.push(s);
        }
        self.last = now;
    }
}

unsafe fn snapshot(base: usize, len: usize) -> Vec<u8> { std::slice::from_raw_parts(base as *const u8, len).to_vec() }

/// The ON DEMAND station's name hash (seen 2026-12-15; its list index moves when the Bluetooth station goes in).
pub const ON_DEMAND_HASH: u32 = 0x48548c26;
/// Pointer fields of the station that filled in when an episode played (first log, 2026-12-15): what they point at is
/// dumped each time they change.
const POINTERS: [usize; 6] = [0x1a8, 0x370, 0x378, 0x5f8, 0x3b8, 0x3d0];

fn on_demand_station(r: usize) -> usize {
    (0..station_count(r) as usize).map(|i| station_at(r, i)).find(|&s| s != 0 && station_hash(s) == ON_DEMAND_HASH)
        .unwrap_or_else(|| station_at(r, ON_DEMAND_INDEX))
}

/// The fields that change all the time, once a second while the ON DEMAND station is current: which is the episode's
/// play position (it should jump on L2/R2 and stand still while paused)?
unsafe fn position_line(st: usize, t: f32) -> String {
    let f64at = |o: usize| f64::from_bits(core::ptr::read_unaligned((st + o) as *const u64));
    let f32at = |o: usize| f32::from_bits(rd(st + o));
    format!("ondemand: {t:.1} s: pos f64 +390 {:.3} +398 {:.3} +3a0 {:.3} | u32 +600 {} +604 {} +60c {} +610 {} +61c {} | \
             f32 +3ac {:.3} +624 {:.3} +634 {:.3} +640 {:.3} | streams {}",
            f64at(0x390), f64at(0x398), f64at(0x3a0), rd(st + 0x600), rd(st + 0x604), rd(st + 0x60c), rd(st + 0x610),
            rd(st + 0x61c), f32at(0x3ac), f32at(0x624), f32at(0x634), f32at(0x640), rd(st + 0x14))
}

unsafe fn watch(image: usize, r: usize) {
    let st = on_demand_station(r);
    if st == 0 || !readable(st, ST_WATCH) || !readable(r, R_WATCH) { return; }
    let mut station = Watched::new("ondemand: station 140", st, ST_WATCH);
    let mut radio = Watched::new("ondemand: radio", r, R_WATCH);
    let mut last_cur = usize::MAX;
    let started = Instant::now();
    let mut pointers = [0usize; POINTERS.len()];
    let mut streams = [0usize; 32];
    let mut ticks = 0u32;
    let mut names_at: Option<f32> = None;
    let mut names_done = false;
    log(&format!("ondemand: watching the ON DEMAND station {st:#x} and the radio object (open ON DEMAND, browse shows and episodes, play, scrub)"));
    while !crate::QUIT.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(250));
        ticks += 1;
        let t = started.elapsed().as_secs_f32();
        for (k, &off) in POINTERS.iter().enumerate() {
            let p = rq(st + off);
            if p == pointers[k] { continue; }
            pointers[k] = p;
            if readable(p, 0x100) { dump(image, p, 0x100, &format!("ondemand: {t:.1} s: +{off:#x} now ->")); }
            else { log(&format!("ondemand: {t:.1} s: +{off:#x} now {p:#x}")); }
        }
        // the stream list (+0x20, 8 bytes each, count at +0x14): each new stream object once
        let n = (rd(st + 0x14) as usize).min(streams.len());
        for i in 0..streams.len() {
            let p = if i < n { rq(st + 0x20 + 8 * i) } else { 0 };
            if p == streams[i] { continue; }
            streams[i] = p;
            if readable(p, 0x200) { dump(image, p, 0x200, &format!("ondemand: {t:.1} s: stream {i} ->")); }
        }
        let cur = current_station(r);
        if cur == st && ticks % 4 == 0 { log(&position_line(st, t)); }
        // the names search, once, 15 s after ON DEMAND first plays (its menu and lists are loaded by then)
        if cur == st && names_at.is_none() { names_at = Some(t + 15.0); }
        if names_at.is_some_and(|at| t >= at) && !names_done {
            names_done = true;
        }
        if cur != last_cur {
            let idx = (0..station_count(r) as usize).find(|&i| station_at(r, i) == cur);
            log(&format!("ondemand: {:.1} s: current station {cur:#x} (index {idx:?}), radio on {}",
                         started.elapsed().as_secs_f32(), radio_on(r)));
            last_cur = cur;
        }
        let mut lines = Vec::new();
        station.diff(&mut lines);
        radio.diff(&mut lines);
        if lines.is_empty() { continue; }
        log(&format!("ondemand: {:.1} s:", started.elapsed().as_secs_f32()));
        for l in lines { log(&format!("  {l}")); }
    }
}
