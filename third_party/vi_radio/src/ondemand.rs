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
const NOISY_AFTER: u32 = 40;    // a field that changed this often is a clock or counter: logged no more
const LINES_PER_TICK: usize = 60;

fn enabled() -> bool {
    let toml = std::fs::read_to_string(crate::our_dir().join("vi_radio.toml")).unwrap_or_default();
    crate::link::toml_bool(&toml, "dump_on_demand").unwrap_or(false)
}

pub fn start(image: usize, r: usize) {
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
    let st = station_at(r, ON_DEMAND_INDEX);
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

unsafe fn watch(_image: usize, r: usize) {
    let st = station_at(r, ON_DEMAND_INDEX);
    if st == 0 || !readable(st, ST_WATCH) || !readable(r, R_WATCH) { return; }
    let mut station = Watched::new("ondemand: station 140", st, ST_WATCH);
    let mut radio = Watched::new("ondemand: radio", r, R_WATCH);
    let mut last_cur = usize::MAX;
    let started = Instant::now();
    log("ondemand: watching station 140 and the radio object (open ON DEMAND, browse shows and episodes, play, scrub)");
    while !crate::QUIT.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(250));
        let cur = current_station(r);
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
