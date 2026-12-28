//! The cars' photos 0.4.0 reads from the game's interface textures (`game\data\ttdb\ui`,
//! decoded by its "Homestead photos" thread into 512 x 256 pictures, 32-bit RGB), kept as it
//! hands them out (`hs040`'s hook of its photo request), each under the name of its car (the key
//! each car of the Vehicles page holds, else its record's names), for the Vehicles grid's cards.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A photo's size.
pub const WIDTH: usize = 512;
pub const HEIGHT: usize = 256;

#[derive(Default)]
struct Kept {
    /// Each photo by 0.4.0's key for it.
    by_key: HashMap<u64, Arc<Vec<u32>>>,
    /// The key of each car, by the names its record holds.
    keys: HashMap<String, u64>,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
/// How many photos and names were kept: drawn pages older than this are drawn again.
static GENERATION: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many photos and names were kept so far.
pub fn generation() -> usize {
    GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

fn kept<R>(f: impl FnOnce(&mut Kept) -> R) -> R {
    let mut g = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Kept::default))
}

/// Whether the photo for `key` is kept already.
pub fn has(key: u64) -> bool {
    kept(|k| k.by_key.contains_key(&key))
}

/// The photo for `key` (`WIDTH` x `HEIGHT` pixels), kept. 0.4.0's pixels are 32-bit RGB, their
/// top byte unused: they are kept opaque, to be drawn as ARGB.
pub fn put(key: u64, mut pixels: Vec<u32>) {
    if pixels.len() == WIDTH * HEIGHT {
        pixels.iter_mut().for_each(|p| *p |= 0xFF00_0000);
        kept(|k| k.by_key.insert(key, Arc::new(pixels)));
        GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The car of 0.4.0's `key` is called `name`.
pub fn name(key: u64, name: &str) {
    let name = name.trim();
    if !name.is_empty() {
        if kept(|k| k.keys.insert(name.to_string(), key)) != Some(key) {
            GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// The photo of the car called `name`, where 0.4.0 has read it.
pub fn get(name: &str) -> Option<Arc<Vec<u32>>> {
    kept(|k| k.keys.get(name.trim()).and_then(|key| k.by_key.get(key)).cloned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_photo_is_found_by_its_car_s_name() {
        super::put(0xABCD_0001, vec![7; super::WIDTH * super::HEIGHT]);
        assert!(super::get("Photo Test Car").is_none());
        super::name(0xABCD_0001, " Photo Test Car ");
        assert_eq!(super::get("Photo Test Car").map(|p| p[0]), Some(0xFF00_0007));
        // A picture of another size is not one.
        super::put(0xABCD_0002, vec![1; 10]);
        assert!(!super::has(0xABCD_0002));
    }
}
