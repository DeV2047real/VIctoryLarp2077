//! The menu's sounds: short tones made here (no recording of anyone's), played when a press of the
//! player's has done something on the page (`live`): a move along a list or column, a tab, a
//! choice, a step back, and a purchase. A press that changes nothing (the end of a list) is quiet.

use std::sync::OnceLock;

/// What a press did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// Along a list, a column or a row of buttons.
    Move,
    /// To another tab (L1, R1).
    Tab,
    /// Into a column or page, or a setting changed (A).
    Select,
    /// Back out (B).
    Back,
    /// A property bought ("The keys are yours.").
    Buy,
}

const RATE: u32 = 44_100;
/// How loud the tones are at most, of full scale.
const LOUD: f32 = 0.16;

/// One note: its pitch in Hz at its start and end, its length in ms, and its loudness (0..1).
struct Note(f32, f32, u32, f32);

fn notes(cue: Cue) -> &'static [Note] {
    match cue {
        Cue::Move => &[Note(1320.0, 1320.0, 22, 0.55)],
        Cue::Tab => &[Note(880.0, 1175.0, 48, 0.7)],
        Cue::Select => &[Note(1047.0, 1047.0, 34, 0.75), Note(1568.0, 1568.0, 56, 0.75)],
        Cue::Back => &[Note(988.0, 659.0, 60, 0.7)],
        Cue::Buy => &[Note(1047.0, 1047.0, 80, 0.8), Note(1319.0, 1319.0, 80, 0.8), Note(1568.0, 1568.0, 190, 0.9)],
    }
}

/// `cue` as a WAV file in memory: 16-bit mono, each note a sine with a soft start and a fading end.
pub fn wave(cue: Cue) -> Vec<u8> {
    let mut samples: Vec<i16> = Vec::new();
    for Note(from, to, ms, loud) in notes(cue) {
        let n = (RATE * ms / 1000) as usize;
        let mut phase = 0f32;
        for i in 0..n {
            let t = i as f32 / n as f32;
            let hz = from + (to - from) * t;
            phase += std::f32::consts::TAU * hz / RATE as f32;
            // 3 ms in, then down to nothing by the end.
            let attack = (i as f32 / (RATE as f32 * 0.003)).min(1.0);
            let fade = (1.0 - t).powi(2);
            let v = phase.sin() * attack * fade * loud * LOUD;
            samples.push((v * i16::MAX as f32) as i16);
        }
    }
    let data = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Each cue's WAV, made once and kept for the run (`PlaySoundW` plays it from memory as it is).
fn kept(cue: Cue) -> &'static [u8] {
    static WAVES: [OnceLock<Vec<u8>>; 5] = [const { OnceLock::new() }; 5];
    let i = match cue {
        Cue::Move => 0,
        Cue::Tab => 1,
        Cue::Select => 2,
        Cue::Back => 3,
        Cue::Buy => 4,
    };
    WAVES[i].get_or_init(|| wave(cue))
}

/// `cue` played, without waiting (a sound still playing is cut off for it).
#[cfg(windows)]
pub fn play(cue: Cue) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    let wav = kept(cue);
    // SAFETY: a whole WAV file in memory kept for the run, as SND_MEMORY with SND_ASYNC asks.
    unsafe { PlaySoundW(wav.as_ptr().cast(), std::ptr::null_mut(), SND_ASYNC | SND_MEMORY | SND_NODEFAULT) };
}

#[cfg(not(windows))]
pub fn play(_cue: Cue) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cue_is_a_short_quiet_wav() {
        for cue in [Cue::Move, Cue::Tab, Cue::Select, Cue::Back, Cue::Buy] {
            let w = wave(cue);
            assert_eq!(&w[..4], b"RIFF");
            assert_eq!(&w[8..12], b"WAVE");
            let data = u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize;
            assert_eq!(w.len(), 44 + data);
            let ms = data / 2 * 1000 / RATE as usize;
            assert!((15..=400).contains(&ms), "{cue:?} is {ms} ms");
            let peak = w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap();
            assert!(peak > 1000 && (peak as f32) < i16::MAX as f32 * LOUD, "{cue:?} peaks at {peak}");
            // It ends at nothing, so it does not click.
            let last = i16::from_le_bytes([w[w.len() - 2], w[w.len() - 1]]).unsigned_abs();
            assert!(last < 200, "{cue:?} ends at {last}");
        }
    }
}
