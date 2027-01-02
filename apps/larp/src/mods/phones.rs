//! [nvfix] The player's phones, each with its own model and pictures, changed while the game runs.
//!
//! - **The model.** The title makes the phone in a ped's hand through one function (title
//!   +0x4C221A0, behind the natives `_CREATE_MOBILE_PHONE_FOR_PED` and `…_WITH_PARAMS`), whose
//!   parameters carry the model's 64-bit hash at +0x10 (0: the ped's own phone). A script names
//!   the model for the player's ped ([`set_model`], Luau `vise.larp_phone_model`), and each phone
//!   the title makes for that ped from then on is of that model: the game's own screen is on it,
//!   as on the phone it would have made. Nothing is streamed in or out for it, so the phone can
//!   change at any time and the next one taken out is the new one.
//! - **The pictures.** Texture changes (`.dgtex`) in a folder named `phone-<id>` (or
//!   `phone-<id>+<id>+…`) are the pictures of those phones only ([`profile_of`]): they go in as
//!   textures of their own (`super::textures`), and while a phone is named ([`set_profile`], Luau
//!   `vise.larp_phone_profile`) the title's texture each stands for shows it instead
//!   (`larp_gpu::alternates`). Naming another phone, or none, gives the title's pictures back.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// The title's "make the phone for a ped" (1.0.2.1).
const CREATE: usize = 0x04C2_21A0;
/// Its first bytes: pushes of r15, r14, r13, r12, rsi, rdi, rbp, rbx, then `sub rsp, 0x158`.
const CREATE_ENTRY: [u8; 19] =
    [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x58, 0x01, 0x00, 0x00];
/// Where the model's hash is in the parameters.
const MODEL_AT: usize = 0x10;

type CreateFn = extern "C" fn(*const [u64; 2], *mut u8);

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The model named for the player's phone (0: the game's own).
static MODEL: AtomicU64 = AtomicU64::new(0);
/// The player's ped, as the script gave it.
static PED: Mutex<[u64; 2]> = Mutex::new([0; 2]);
static PROFILE: Mutex<Option<String>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The phone a file is for: its nearest folder named `phone-<id>` (lower case), if any.
pub fn profile_of(path: &Path) -> Option<String> {
    path.ancestors()
        .filter_map(|p| p.file_name()?.to_str())
        .find_map(|n| n.get(..6).filter(|h| h.eq_ignore_ascii_case("phone-")).map(|_| n[6..].to_ascii_lowercase()))
        .filter(|id| !id.is_empty())
}

/// Whether the phones of a folder (`id+id+…`) include `id`.
pub fn for_phone(profile: &str, id: &str) -> bool {
    profile.split('+').any(|p| p == id)
}

/// The phone the player has now (None: the game's own), for its pictures.
pub fn set_profile(id: Option<&str>) {
    let id = id.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    let mut now = lock(&PROFILE);
    if *now == id {
        return;
    }
    tracing::info!(phone = id.as_deref().unwrap_or("none"), "phones: the player's phone");
    larp_hle::alternates::select(id.as_deref());
    *now = id;
}

/// The model of the phones the title makes for `ped` from now on (0: the game's own).
pub fn set_model(ped: [u64; 2], model: u64) {
    *lock(&PED) = ped;
    if MODEL.swap(model, Ordering::AcqRel) != model {
        tracing::info!(model = format!("{model:#018x}"), "phones: the model of the player's phone");
    }
}

/// The detour of the title's "make the phone for `ped`".
extern "C" fn create(ped: *const [u64; 2], params: *mut u8) {
    let model = MODEL.load(Ordering::Acquire);
    if model != 0 && !ped.is_null() && !params.is_null() {
        // SAFETY: the title's 16-byte handle and its parameters, for this call.
        unsafe {
            if ped.read_unaligned() == *lock(&PED) {
                let at = params.add(MODEL_AT).cast::<u64>();
                let asked = at.read_unaligned();
                if asked != model {
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| tracing::info!(asked = format!("{asked:#018x}"), "phones: the player's phone made as the model named"));
                    at.write_unaligned(model);
                }
            }
        }
    }
    let at = ORIGINAL.load(Ordering::Acquire);
    // SAFETY: the relay to the function as it was, stored before the hook went in.
    let original = unsafe { std::mem::transmute::<usize, CreateFn>(at) };
    original(ped, params)
}

/// Hooks the title's phone making (1.0.2.1), before the title runs.
pub fn install(base: usize) {
    // SAFETY: the mapped image's code.
    let entry = unsafe { std::slice::from_raw_parts((base + CREATE) as *const u8, CREATE_ENTRY.len()) };
    if entry != CREATE_ENTRY {
        tracing::warn!("phones: the title's phone making is not as expected; every phone is the game's own model");
        return;
    }
    // SAFETY: the function's entry, its bytes checked above; three whole push instructions.
    match unsafe { larp_loader::detour(base + CREATE, &CREATE_ENTRY[..6], &[], create as *const () as usize, &ORIGINAL) } {
        Ok(()) => tracing::info!("phones: the player's phone model can be named"),
        Err(e) => tracing::warn!(error = %e, "phones: the title's phone making not hooked; every phone is the game's own model"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_folders_name_their_phones() {
        assert_eq!(profile_of(Path::new(r"C:\m\textures\phone-iPhone_18_Pro\icons\a.dgtex")).as_deref(), Some("iphone_18_pro"));
        assert_eq!(profile_of(Path::new(r"C:\m\textures\real-apps\a.dgtex")), None);
        assert_eq!(profile_of(Path::new(r"C:\m\textures\phone-\a.dgtex")), None);
        assert!(for_phone("iphone_7_plus+s23_ultra", "s23_ultra"));
        assert!(!for_phone("iphone_7_plus+s23_ultra", "s23"));
    }
}
