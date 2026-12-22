//! The car radio's volume from the radio wheel: while the wheel is open (and the radio is not on ON DEMAND, whose
//! episodes the triggers seek in), the right / left trigger (R2 / L2; up / down
//! arrow on the keyboard) turn it up / down a step of 10 %, for every station (pad.rs reads the buttons). It is the game's own
//! radio volume, the one its settings have (0..10). The game takes that value when a station starts, not while it plays
//! (2026-12-21: turned 10 -> 0 on Spotify, nothing heard; turned to 0, every station tuned after was silent), so this mod's own audio is
//! scaled by it here (`gain`, inject.rs) against the value its station started with. The triggers stop at 10 %. It is not saved: the next start,
//! or a change of the game's audio settings, brings back the value set there. The wheel shows "Volume 60%" in the
//! song title's place for a moment. `volume_buttons = false` in vi_radio.toml turns it off.
//!
//! The idea and the two addresses are from SpurgtFuglen's Radio Volume Control and LoronsoDev's RadioVolume (both MIT).

use crate::game::{rb, rd};
use crate::log;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

const VOLUME: usize = 0x9f15e98; // i32, 0..=MAX
const WHEEL: usize = 0x9e2ff10;  // u8, 1 while the radio wheel is open
const MAX: u32 = 10;
/// The lowest the triggers turn it: L2 is the brake too, and a radio turned to 0 sounds broken (2026-12-21: turned
/// to 0 by holding L2 and left there). The game's settings can still set 0.
const MIN: u32 = 1;
/// How long the wheel shows the volume after a press.
const SHOW_MS: u64 = 1500;

pub static ON: AtomicBool = AtomicBool::new(true);
static SHOWN_KEY: AtomicU32 = AtomicU32::new(0);
/// The volume the game plays our station at: the value when our station last started (the game takes the value at a
/// station's start, not while it plays), or before that the value at the first press; u32::MAX before either.
static BASE: AtomicU32 = AtomicU32::new(u32::MAX);
/// What our own audio (Spotify, On Demand, local files) is multiplied by: the volume set here over [`BASE`] (f32 bits),
/// so a turn is heard at once and does not count twice after the station starts again.
static GAIN: AtomicU32 = AtomicU32::new(0x3F80_0000);
/// The most our audio is raised over the settings value.
const GAIN_MAX: f32 = 2.0;
static SHOWN_UNTIL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Turn { Up, Down }

fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The image, once it is known to be this build and set up.
fn image() -> Option<usize> {
    let image = crate::image_base();
    (image != 0 && crate::build_ok()).then_some(image)
}

/// The radio wheel is on screen.
pub fn wheel_open() -> bool { image().is_some_and(|i| unsafe { rb(i + WHEEL) } == 1) }

/// The radio plays ON DEMAND: there the triggers are the game's (they seek in the episode), not the volume's.
/// Plain reads only (the pad thread): the station the game reports for the player (R+0xF60, 0 for a passenger), else
/// whether the ON DEMAND menu last saw an episode playing.
fn on_demand() -> bool {
    let Some(image) = image() else { return false };
    let r = crate::game::radio_object(image);
    if r == 0 { return false; }
    let st = crate::game::current_station(r);
    if st != 0 { return crate::game::station_hash(st) == crate::odaudio::OD_STATION; }
    crate::odaudio::episode_playing()
}

/// The volume a press makes of `v`; None if `v` is no volume (then nothing is written).
fn turned(v: u32, t: Turn) -> Option<u32> {
    if v > MAX { return None; }
    Some(match t { Turn::Up => (v + 1).min(MAX), Turn::Down => v.saturating_sub(1).max(MIN.min(v)) })
}

fn text_key(v: u32) -> u32 { crate::songs::joaat(&format!("vi_radio_volume_{v}")) }

/// Our audio's level at volume `v` when the settings have `base`: in proportion, at most [`GAIN_MAX`].
fn gain_for(base: u32, v: u32) -> f32 {
    let base = if base == 0 || base > MAX { MAX } else { base };
    (v as f32 / base as f32).min(GAIN_MAX)
}

/// Our station starts playing (inject.rs, feeding on): the game takes the volume as it is now, so ours is 1 again.
pub fn station_started() {
    let Some(image) = image() else { return };
    let v = unsafe { rd(image + VOLUME) };
    if v > MAX { return; }
    BASE.store(v, Ordering::Relaxed);
    GAIN.store(1f32.to_bits(), Ordering::Relaxed);
}

/// What the radio mod's own audio is multiplied by (1.0 until the volume is turned here).
pub fn gain() -> f32 { f32::from_bits(GAIN.load(Ordering::Relaxed)) }

/// Turn the radio up or down a step (the pad thread; only with the wheel open).
pub fn turn(t: Turn) {
    static BAD: AtomicBool = AtomicBool::new(false);
    if !ON.load(Ordering::Relaxed) || !wheel_open() || on_demand() { return; }
    let Some(image) = image() else { return };
    let was = unsafe { rd(image + VOLUME) };
    let Some(v) = turned(was, t) else {
        if !BAD.swap(true, Ordering::Relaxed) { log(&format!("volume: the game's radio volume reads {was}, not 0..{MAX}; left alone")); }
        return;
    };
    if v != was { unsafe { std::ptr::write_volatile((image + VOLUME) as *mut u32, v) }; }
    let _ = BASE.compare_exchange(u32::MAX, was, Ordering::Relaxed, Ordering::Relaxed);
    let g = gain_for(BASE.load(Ordering::Relaxed), v);
    GAIN.store(g.to_bits(), Ordering::Relaxed);
    log(&format!("volume: {was} -> {v} (our audio x{g:.2})"));
    // the texts for the wheel, made at the first press (the text hooks are in by then, or it goes without)
    static TEXTS: OnceLock<()> = OnceLock::new();
    if TEXTS.get().is_none() && (0..=MAX).all(|n| crate::songs::add_text(text_key(n), &format!("Volume {}%", n * 100 / MAX))) { let _ = TEXTS.set(()); }
    if TEXTS.get().is_some() {
        SHOWN_KEY.store(text_key(v), Ordering::Relaxed);
        SHOWN_UNTIL.store(now() + SHOW_MS, Ordering::Release);
    }
}

/// The text key the wheel shows in the song title's place, for a moment after a press (songs.rs).
pub fn shown_key() -> Option<u32> { (now() < SHOWN_UNTIL.load(Ordering::Acquire)).then(|| SHOWN_KEY.load(Ordering::Relaxed)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_at_a_time_within_the_games_range() {
        assert_eq!(turned(5, Turn::Up), Some(6));
        assert_eq!(turned(5, Turn::Down), Some(4));
        assert_eq!(turned(MAX, Turn::Up), Some(MAX));
        assert_eq!(turned(0, Turn::Down), Some(0)); // set to 0 in the settings: left there
        assert_eq!(turned(1, Turn::Down), Some(MIN)); // the triggers stop at 10 %
        assert_eq!(turned(2, Turn::Down), Some(1));
        assert_eq!(turned(11, Turn::Down), None); // not a volume
    }

    #[test]
    fn our_audio_follows_the_volume_from_the_settings_value() {
        assert_eq!(gain_for(8, 8), 1.0);
        assert_eq!(gain_for(8, 4), 0.5);
        assert_eq!(gain_for(8, 0), 0.0);
        assert_eq!(gain_for(8, 10), 1.25);
        assert_eq!(gain_for(2, 10), GAIN_MAX);
        assert_eq!(gain_for(0, 5), 0.5);
        assert_eq!(gain(), 1.0);
    }

    #[test]
    fn nothing_without_the_game() {
        assert!(!wheel_open());
        turn(Turn::Up); // no image: no write
        assert_eq!(shown_key(), None);
    }
}
