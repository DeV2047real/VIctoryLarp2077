//! [nvfix] `vise.audio`, after VISE 1.2.1 (MIT, letilav0): `play` through Windows' `PlaySoundW`
//! (one sound at a time, a new one replaces it), and `play_at` sounds placed in the world, each
//! a `waveOut` stream of its own whose left and right volumes follow where it is from the
//! script's listener: full within `near`, silent from `far`, quieter behind. 32 at once over
//! every script. WAV files (PCM 8/16/24/32-bit or float); Opus is not read here.

use std::ffi::c_void;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

#[link(name = "winmm", kind = "raw-dylib")]
unsafe extern "system" {
    fn PlaySoundW(sound: *const u16, module: *mut c_void, flags: u32) -> i32;
    fn waveOutOpen(out: *mut *mut c_void, device: u32, format: *const WaveFormat, callback: usize, instance: usize, flags: u32) -> u32;
    fn waveOutPrepareHeader(wave: *mut c_void, header: *mut WaveHeader, size: u32) -> u32;
    fn waveOutUnprepareHeader(wave: *mut c_void, header: *mut WaveHeader, size: u32) -> u32;
    fn waveOutWrite(wave: *mut c_void, header: *mut WaveHeader, size: u32) -> u32;
    fn waveOutReset(wave: *mut c_void) -> u32;
    fn waveOutClose(wave: *mut c_void) -> u32;
    fn waveOutSetVolume(wave: *mut c_void, volume: u32) -> u32;
}

const SND_ASYNC: u32 = 0x1;
const SND_NODEFAULT: u32 = 0x2;
const SND_FILENAME: u32 = 0x2_0000;
const WAVE_MAPPER: u32 = u32::MAX;
const WHDR_DONE: u32 = 1;

#[repr(C, packed(1))]
struct WaveFormat {
    tag: u16,
    channels: u16,
    rate: u32,
    bytes_per_sec: u32,
    block: u16,
    bits: u16,
    extra: u16,
}

#[repr(C)]
struct WaveHeader {
    data: *mut u8,
    length: u32,
    recorded: u32,
    user: usize,
    flags: u32,
    loops: u32,
    next: *mut WaveHeader,
    reserved: usize,
}

/// Sounds playing at once, over every script.
const MOST_VOICES: usize = 32;
/// The largest file read (VISE's 4 MiB for an Opus file; WAV a little more).
const MOST_BYTES: u64 = 16 * 1024 * 1024;

/// A WAV file as 16-bit stereo: its rate and samples (left, right).
#[derive(Debug, PartialEq)]
pub(crate) struct Pcm {
    pub(crate) rate: u32,
    pub(crate) frames: Vec<[i16; 2]>,
}

/// Reads a RIFF WAVE file's PCM or float samples.
pub(crate) fn read_wav(bytes: &[u8]) -> Option<Pcm> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let (mut fmt, mut data) = (None, None);
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = bytes.get(at + 8..(at + 8).checked_add(len)?.min(bytes.len()))?;
        match id {
            b"fmt " if body.len() >= 16 => fmt = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        at = at + 8 + len + (len & 1);
    }
    let (fmt, data) = (fmt?, data?);
    let mut tag = u16::from_le_bytes([fmt[0], fmt[1]]);
    let channels = u16::from_le_bytes([fmt[2], fmt[3]]) as usize;
    let rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
    // WAVE_FORMAT_EXTENSIBLE: the sub-format's first two bytes are the tag.
    if tag == 0xFFFE && fmt.len() >= 26 {
        tag = u16::from_le_bytes([fmt[24], fmt[25]]);
    }
    if channels == 0 || channels > 8 || !(8000..=192_000).contains(&rate) {
        return None;
    }
    let size = usize::from(bits / 8);
    let sample = |s: &[u8]| -> Option<f32> {
        Some(match (tag, bits) {
            (1, 8) => (f32::from(s[0]) - 128.0) / 128.0,
            (1, 16) => f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0,
            (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
            (1, 32) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
            (3, 32) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            _ => return None,
        })
    };
    let frame = size * channels;
    if frame == 0 {
        return None;
    }
    let to16 = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    let mut frames = Vec::with_capacity(data.len() / frame);
    for f in data.chunks_exact(frame) {
        let l = sample(&f[..size])?;
        let r = if channels >= 2 { sample(&f[size..2 * size])? } else { l };
        frames.push([to16(l), to16(r)]);
    }
    (!frames.is_empty()).then_some(Pcm { rate, frames })
}

/// `play`: a .wav through `PlaySoundW`, replacing the sound playing.
pub(crate) fn play(file: &Path) -> bool {
    if !file.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) || !file.is_file() {
        return false;
    }
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-terminated path; the sound plays from the file on Windows' own thread.
    unsafe { PlaySoundW(wide.as_ptr(), std::ptr::null_mut(), SND_FILENAME | SND_ASYNC | SND_NODEFAULT) != 0 }
}

/// Where a script hears from: x, y, z and heading (radians, 0 faces +Y, pi/2 faces -X).
pub(crate) type Listener = [f64; 4];

struct Voice {
    id: u64,
    owner: usize,
    wave: *mut c_void,
    header: Box<WaveHeader>,
    _samples: Vec<[i16; 2]>,
    at: [f64; 3],
    volume: f64,
    near: f64,
    far: f64,
}

// SAFETY: a voice's device and buffer are used under `VOICES`' lock only.
unsafe impl Send for Voice {}

impl Voice {
    fn done(&self) -> bool {
        // SAFETY: the header the device writes its flags to; read as a volatile cell.
        unsafe { std::ptr::read_volatile(&raw const self.header.flags) & WHDR_DONE != 0 }
    }

    fn close(mut self) {
        // SAFETY: our device and header; reset returns the buffer before it is let go.
        unsafe {
            waveOutReset(self.wave);
            waveOutUnprepareHeader(self.wave, &mut *self.header, size_of::<WaveHeader>() as u32);
            waveOutClose(self.wave);
        }
    }

    fn place(&self, listener: Option<Listener>) {
        let (l, r) = gains(self.at, self.volume, self.near, self.far, listener);
        let word = |g: f64| (g.clamp(0.0, 1.0) * 65535.0).round() as u32;
        // SAFETY: our device.
        unsafe { waveOutSetVolume(self.wave, word(l) | word(r) << 16) };
    }
}

static VOICES: Mutex<Vec<Voice>> = Mutex::new(Vec::new());
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Left and right gains of a sound at `at` heard from `listener` (centred at its volume without).
pub(crate) fn gains(at: [f64; 3], volume: f64, near: f64, far: f64, listener: Option<Listener>) -> (f64, f64) {
    let Some([lx, ly, lz, heading]) = listener else {
        let g = volume.min(1.0) * std::f64::consts::FRAC_1_SQRT_2;
        return (g, g);
    };
    let (dx, dy, dz) = (at[0] - lx, at[1] - ly, at[2] - lz);
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let fall = if dist <= near {
        1.0
    } else if dist >= far {
        0.0
    } else {
        let k = (dist - near) / (far - near);
        (1.0 - k) * (1.0 - k)
    };
    let flat = dx.hypot(dy);
    // Facing (-sin h, cos h); right of it (cos h, sin h).
    let (side, ahead) = if flat > 1.0e-6 {
        ((dx * heading.cos() + dy * heading.sin()) / flat, (-dx * heading.sin() + dy * heading.cos()) / flat)
    } else {
        (0.0, 1.0)
    };
    let behind = if ahead < 0.0 { 1.0 + 0.3 * ahead } else { 1.0 };
    let g = (volume * fall * behind).min(1.0);
    let angle = (side.clamp(-1.0, 1.0) + 1.0) * std::f64::consts::FRAC_PI_4;
    (g * angle.cos(), g * angle.sin())
}

/// `play_at`: the sound's id, or `None` (a bad file, no device, 32 playing).
pub(crate) fn play_at(owner: usize, file: &Path, at: [f64; 3], volume: f64, near: f64, far: f64, listener: Option<Listener>) -> Option<u64> {
    if !file.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
        return None;
    }
    let meta = std::fs::metadata(file).ok()?;
    if !meta.is_file() || meta.len() > MOST_BYTES {
        return None;
    }
    let pcm = read_wav(&std::fs::read(file).ok()?)?;
    let mut voices = VOICES.lock().unwrap_or_else(PoisonError::into_inner);
    sweep(&mut voices);
    if voices.len() >= MOST_VOICES {
        return None;
    }
    let format = WaveFormat { tag: 1, channels: 2, rate: pcm.rate, bytes_per_sec: pcm.rate * 4, block: 4, bits: 16, extra: 0 };
    let mut samples = pcm.frames;
    let mut header = Box::new(WaveHeader {
        data: samples.as_mut_ptr().cast(),
        length: (samples.len() * 4) as u32,
        recorded: 0,
        user: 0,
        flags: 0,
        loops: 0,
        next: std::ptr::null_mut(),
        reserved: 0,
    });
    let mut wave = std::ptr::null_mut();
    // SAFETY: our format, header and samples, which live in the voice until it is closed.
    unsafe {
        if waveOutOpen(&mut wave, WAVE_MAPPER, &format, 0, 0, 0) != 0 {
            return None;
        }
        if waveOutPrepareHeader(wave, &mut *header, size_of::<WaveHeader>() as u32) != 0 {
            waveOutClose(wave);
            return None;
        }
    }
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut voice = Voice { id, owner, wave, header, _samples: samples, at, volume: volume.clamp(0.0, 4.0), near, far };
    voice.place(listener);
    // SAFETY: the prepared header of our device.
    if unsafe { waveOutWrite(voice.wave, &mut *voice.header as *mut _, size_of::<WaveHeader>() as u32) } != 0 {
        voice.close();
        return None;
    }
    voices.push(voice);
    Some(id)
}

/// Closes the voices that have ended.
fn sweep(voices: &mut Vec<Voice>) {
    let mut i = 0;
    while i < voices.len() {
        if voices[i].done() {
            voices.swap_remove(i).close();
        } else {
            i += 1;
        }
    }
}

/// Once a tick: the ended voices go, the rest follow their owners' listeners.
pub(crate) fn tick(listener_of: impl Fn(usize) -> Option<Listener>) {
    let mut voices = VOICES.lock().unwrap_or_else(PoisonError::into_inner);
    if voices.is_empty() {
        return;
    }
    sweep(&mut voices);
    for v in voices.iter() {
        v.place(listener_of(v.owner));
    }
}

pub(crate) fn move_to(owner: usize, id: u64, at: [f64; 3], listener: Option<Listener>) -> bool {
    let mut voices = VOICES.lock().unwrap_or_else(PoisonError::into_inner);
    match voices.iter_mut().find(|v| v.id == id && v.owner == owner && !v.done()) {
        Some(v) => {
            v.at = at;
            v.place(listener);
            true
        }
        None => false,
    }
}

pub(crate) fn stop(owner: usize, id: u64) -> bool {
    let mut voices = VOICES.lock().unwrap_or_else(PoisonError::into_inner);
    match voices.iter().position(|v| v.id == id && v.owner == owner) {
        Some(i) => {
            let v = voices.swap_remove(i);
            let playing = !v.done();
            v.close();
            playing
        }
        None => false,
    }
}

pub(crate) fn playing(owner: usize, id: u64) -> bool {
    VOICES.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|v| v.id == id && v.owner == owner && !v.done())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(tag: u16, channels: u16, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut v = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        v.extend(16u32.to_le_bytes());
        v.extend(tag.to_le_bytes());
        v.extend(channels.to_le_bytes());
        v.extend(22050u32.to_le_bytes());
        v.extend((22050 * u32::from(channels) * u32::from(bits / 8)).to_le_bytes());
        v.extend((channels * bits / 8).to_le_bytes());
        v.extend(bits.to_le_bytes());
        v.extend(b"data");
        v.extend((data.len() as u32).to_le_bytes());
        v.extend(data);
        v
    }

    #[test]
    fn wav_files_become_16_bit_stereo() {
        let mono = read_wav(&wav(1, 1, 16, &[0x00, 0x40, 0x00, 0xC0])).unwrap();
        assert_eq!(mono.rate, 22050);
        assert_eq!(mono.frames, vec![[16384, 16384], [-16384, -16384]]);
        let stereo8 = read_wav(&wav(1, 2, 8, &[255, 0])).unwrap();
        assert_eq!(stereo8.frames[0][1], -32767);
        let float = read_wav(&wav(3, 1, 32, &0.5f32.to_le_bytes())).unwrap();
        assert_eq!(float.frames[0][0], 16384);
        assert!(read_wav(b"RIFF....WAVE").is_none());
        assert!(read_wav(&wav(2, 1, 4, &[0])).is_none(), "ADPCM is not read");
    }

    #[test]
    fn sounds_pan_to_their_side_and_fade_with_distance() {
        // Facing +Y: +X is to the right.
        let heard = Some([0.0, 0.0, 0.0, 0.0]);
        let (l, r) = gains([5.0, 0.0, 0.0], 1.0, 2.0, 40.0, heard);
        assert!(r > l * 5.0, "{l} {r}");
        let (l2, r2) = gains([-5.0, 0.0, 0.0], 1.0, 2.0, 40.0, heard);
        assert!(l2 > r2 * 5.0);
        let (ln, rn) = gains([0.0, 1.0, 0.0], 1.0, 2.0, 40.0, heard);
        assert!((ln - rn).abs() < 1.0e-9 && ln > 0.7);
        assert_eq!(gains([0.0, 50.0, 0.0], 1.0, 2.0, 40.0, heard), (0.0, 0.0));
        let (bl, _) = gains([0.0, -1.0, 0.0], 1.0, 2.0, 40.0, heard);
        assert!(bl < ln, "quieter behind");
        // Heading pi/2 faces -X: a sound at -X is ahead, centred.
        let (a, b) = gains([-5.0, 0.0, 0.0], 1.0, 2.0, 40.0, Some([0.0, 0.0, 0.0, std::f64::consts::FRAC_PI_2]));
        assert!((a - b).abs() < 1.0e-6);
    }
}
