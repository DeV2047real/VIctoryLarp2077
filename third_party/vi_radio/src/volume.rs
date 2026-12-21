//! The car radio's volume from the radio wheel: while the wheel is open, the right / left trigger (R2 / L2; up / down
//! arrow on the keyboard) turn it up / down a step of 10 %, for every station (pad.rs reads the buttons). It is the game's own
//! radio volume, the one its settings have (0..10); the game reads it all the time. It is not saved: the next start,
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
/// How long the wheel shows the volume after a press.
const SHOW_MS: u64 = 1500;

pub static ON: AtomicBool = AtomicBool::new(true);
static SHOWN_KEY: AtomicU32 = AtomicU32::new(0);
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

/// The volume a press makes of `v`; None if `v` is no volume (then nothing is written).
fn turned(v: u32, t: Turn) -> Option<u32> {
    if v > MAX { return None; }
    Some(match t { Turn::Up => (v + 1).min(MAX), Turn::Down => v.saturating_sub(1) })
}

fn text_key(v: u32) -> u32 { crate::songs::joaat(&format!("vi_radio_volume_{v}")) }

/// Turn the radio up or down a step (the pad thread; only with the wheel open).
pub fn turn(t: Turn) {
    static BAD: AtomicBool = AtomicBool::new(false);
    if !ON.load(Ordering::Relaxed) || !wheel_open() { return; }
    let Some(image) = image() else { return };
    let was = unsafe { rd(image + VOLUME) };
    let Some(v) = turned(was, t) else {
        if !BAD.swap(true, Ordering::Relaxed) { log(&format!("volume: the game's radio volume reads {was}, not 0..{MAX}; left alone")); }
        return;
    };
    if v != was { unsafe { std::ptr::write_volatile((image + VOLUME) as *mut u32, v) }; }
    log(&format!("volume: {was} -> {v}"));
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
        assert_eq!(turned(0, Turn::Down), Some(0));
        assert_eq!(turned(11, Turn::Down), None); // not a volume
    }

    #[test]
    fn nothing_without_the_game() {
        assert!(!wheel_open());
        turn(Turn::Up); // no image: no write
        assert_eq!(shown_key(), None);
    }
}
