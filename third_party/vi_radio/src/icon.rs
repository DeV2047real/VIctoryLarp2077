//! Step 3: a custom wheel icon. The wheel resolves a row's 64-bit icon key through the asset registry to a texture
//! slot index (`g_tex_mip_slots`, 16-byte entries {texture, refs, flags}) and draws that texture's view (+0x28).
//! The open wheel can retain that texture/view, so they stay stable; covers change the view's descriptor pointer
//! (+0x18), never the descriptor records or resources a submitted draw might still use.
//! We create our own texture with the title's creation thunk (larp's `tex_create_thunk(owner, desc, 1, 2, placement,
//! bind, 0, clear, 0, 0)`), placed over a buffer of ours holding 256x256 RGBA8 pixels in row-major layout (bind bit 5
//! -> D3D layout word 1 = linear, which larp uploads without detiling), then swap The Vault's slot (an off-wheel
//! station's icon) to it and give our row The Vault's icon key. Function addresses are larp's table for this build.
use crate::game::*;
use crate::{log, probe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Memory::{VirtualAlloc, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};

pub const FN_TLS_INIT: usize = 0x55db994;   // sub_1455DB994(): the calling thread's static TLS block
pub const G_TLS_INDEX: usize = 0x6e08b2c;   // u32: the title's static TLS slot
pub const FN_D3D_DESC: usize = 0xc4b010;    // tex_desc_to_d3d_desc_thunk(out[64], desc, bind, 1): writes 64 bytes, see SPARE
pub const FN_CREATE: usize = 0x5204e60;     // tex_create_thunk(owner, desc, cpu, mapping, placement, bind, gpu, clear, packed, existing) -> texture
pub const G_SLOTS: usize = 0x9c3e108;       // g_tex_mip_slots: pointer to the 16-byte slots
pub const VAULT_ICON_KEY: u64 = 0x718dc4e912037335;
pub const W: usize = 256; pub const H: usize = 256; pub const PIXELS: usize = W * H * 4;

/// Desired content: the base Spotify texture or a cover. The slot itself always holds ICON_TEX.
pub static TEX: AtomicUsize = AtomicUsize::new(0);
pub static ICON_TEX: AtomicUsize = AtomicUsize::new(0);
// Original descriptor record of the stable view, restored when a song has no artwork.
static ICON_RECORD: AtomicUsize = AtomicUsize::new(0);
// Keep the base pixels alive, but create their texture only once the wheel's donor slot is loaded.
static ICON_BUF: AtomicUsize = AtomicUsize::new(0);
pub static SLOT_ENTRY: AtomicUsize = AtomicUsize::new(0);
pub static OLD_TEX: AtomicUsize = AtomicUsize::new(0);
pub static OLD_ROW_ICON: AtomicUsize = AtomicUsize::new(0);
/// Every texture we made: never taken for the game's own when keep() swaps (OLD_TEX).
static OURS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Covers (art.rs): each its own pixel buffer and texture, kept for when the cover comes back (the next song of the
/// album). larp reads a texture's pixels when a view is made over them, at the next frame's submission at the latest;
/// once MAX_COVERS are kept, the one shown longest ago gets the new cover's pixels and a new texture over them (its
/// pixels were read MAX_COVERS covers ago, a minute or more). The buffer written is never the one on the wheel.
struct Cover { hash: u64, buf: usize, tex: usize, used: u64 }
struct Art {
    want: Option<Option<(u64, Vec<u8>)>>, // asked for, not shown yet: Some(None) = the Spotify icon
    shown: Option<u64>,                    // the cover on the wheel (None: the Spotify icon)
    covers: Vec<Cover>,
    uses: u64,
    at: Option<Instant>,
}
static ART: Mutex<Art> = Mutex::new(Art { want: None, shown: None, covers: Vec::new(), uses: 0, at: None });
const MAX_COVERS: usize = 32; // 8 MB of pixels
/// Covers go up at most this often.
const ART_EVERY: Duration = Duration::from_millis(250);

#[inline] unsafe fn wq(a: usize, v: usize) { core::ptr::write_unaligned(a as *mut usize, v) }

/// Read-only readiness check (start-up from Larp\mods\): the texture slot table exists.
pub unsafe fn ready(image: usize) -> bool { rq(image + G_SLOTS) != 0 }

/// larp's `tls_ready`: the title's TLS block for this thread, made if its byte +8 is still 0.
unsafe fn tls_ready(image: usize) {
    // once per thread: the check below does not always see the block init made, and init must not run on every keep()
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if DONE.with(|d| d.replace(true)) { return; }
    let array: usize;
    std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags));
    let block = rq(array + 8 * rd(image + G_TLS_INDEX) as usize);
    if block == 0 || rb(block + 8) == 0 {
        let init: unsafe extern "system" fn() -> usize = std::mem::transmute(image + FN_TLS_INIT);
        let b = init(); log(&format!("icon: tls_init -> {b:#x} (block was {block:#x})"));
    }
}

unsafe fn our_row(r: usize) -> Option<usize> {
    let tab = rq(r + crate::setup::O_TAB); let n = (rd(r + crate::setup::O_TAB_CNT) & 0xffff) as usize;
    (0..n).map(|i| tab + i * 0x18).find(|&e| rd(e) == crate::setup::RC_HASH)
}

/// Slot index for an icon key: the registry's packed value, high 16 bits.
unsafe fn slot_index(image: usize, key: u64) -> Option<usize> {
    let lookup: unsafe extern "system" fn(u64) -> usize = std::mem::transmute(image + probe::FN_LOOKUP);
    let slot = lookup(key); if slot == 0 { return None; }
    let v = rq(slot); Some(v >> 48)
}

/// The Vault icon's slot entry, once the game has given that icon a slot holding a texture. The game streams the icon
/// in when a wheel row with its key is first shown (our row, after install): until then the key's slot index is 0.
unsafe fn vault_entry(image: usize) -> Option<usize> {
    let idx = slot_index(image, VAULT_ICON_KEY)?;
    let slots = rq(image + G_SLOTS);
    if idx == 0 || slots == 0 { return None; }
    let e = slots + 16 * idx;
    if rq(e) == 0 { None } else { Some(e) }
}

/// rage_tex_desc: The Vault icon's class description with the format changed to R8G8B8A8_UNORM (0x1c) and the swizzle
/// byte (+8) zeroed: tex_desc_to_d3d_desc then writes layout word 0x100 (swizzle 0), larp's linear layout (rows aligned
/// to 256 bytes: our 1024-byte rows as they are). A nonzero swizzle gives 0x100|swizzle, tiled.
const DESC: [u8; 16] = [0x00, 0x01, 0x00, 0x01, 0x01, 0x00, 0x01, 0x1c, 0x00, 0x00, 0x01, 0x00, 0x40, 0x00, 0x00, 0x00];
const BIND: u64 = 8; // shader resource, as the mip sites pass it

/// Every buffer handed to title code is this big and zeroed past what it is known to use, so a title function that
/// reads or writes further than that stays inside it. tex_desc_to_d3d_desc writes 64 bytes (its last store is a zero
/// qword at +0x38), not the 56 this DLL gave it up to v0.3.0: the 8 bytes past the end zeroed whatever the compiler
/// put next on the stack. The rustc 1.93 builds put nothing that mattered there; the rustc 1.100 release build put our
/// wheel row there, and read address 0x8 a few lines later (the v0.3.0 crash as the game world loads, issue #1).
const SPARE: usize = 256;

/// The title wrote into the spare part of a buffer (past `used` bytes, all zeros before): logged once per call site.
fn spare_used(what: &str, buf: &[u8], used: usize) {
    if let Some(i) = buf[used..].iter().position(|&b| b != 0) {
        log(&format!("icon: {what} has bytes written past its first {used} (at +{:#x}); kept inside the spare room", used + i));
    }
}

/// A texture of ours over `buf` (PIXELS bytes, filled before: the view's creation is when larp reads them). 0 = failed.
unsafe fn create_over(image: usize, buf: usize) -> usize {
    let mut desc = [0u8; SPARE];
    desc[..DESC.len()].copy_from_slice(&DESC);
    let mut placement = [0u8; SPARE];
    placement[0x10..0x18].copy_from_slice(&(buf as u64).to_le_bytes());
    placement[0x18..0x20].copy_from_slice(&(PIXELS as u64).to_le_bytes());
    let mut clear = [0u8; SPARE];
    let create: unsafe extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64 = std::mem::transmute(image + FN_CREATE);
    let t = create(VAULT_ICON_KEY, desc.as_mut_ptr() as u64, 1, 2, placement.as_mut_ptr() as u64, BIND, 0,
                   clear.as_mut_ptr() as u64, 0, 0) as usize;
    // once: what the title does with them is the same for every texture
    static CHECKED: std::sync::Once = std::sync::Once::new();
    CHECKED.call_once(|| { spare_used("desc", &desc, DESC.len()); spare_used("placement", &placement, 48); spare_used("clear", &clear, 16); });
    if t != 0 { if let Ok(mut o) = OURS.lock() { o.push(t); } }
    t
}

fn ours(t: usize) -> bool { OURS.lock().map(|o| o.contains(&t)).unwrap_or(false) }

/// The game's draw path (image+0x3a0c3) reads texture+0x28 -> view+0x18 -> descriptor record.
unsafe fn view_record(texture: usize) -> usize {
    if texture == 0 { return 0; }
    let view = rq(texture + 0x28);
    if view == 0 { 0 } else { rq(view + 0x18) }
}

/// One aligned pointer swap. Cached texture/view pointers remain valid; old descriptor records stay untouched.
unsafe fn retarget_view(view: usize, record: usize) -> bool {
    if view == 0 || record == 0 || rq(view + 0x18) == record { return false; }
    wq(view + 0x18, record);
    true
}

/// art.rs: show this cover (`hash` of its pixels; 256x256 RGBA8, PIXELS bytes) on the wheel, or the Spotify icon again
/// (None). keep() does it.
pub fn show_art(cover: Option<(u64, Vec<u8>)>) {
    if cover.as_ref().is_some_and(|(_, p)| p.len() != PIXELS) { return; }
    if let Ok(mut a) = ART.lock() { a.want = Some(cover); }
}

/// What the wheel shows or is about to: the hash of a cover, or None for the Spotify icon. A cover that could not be
/// made is not shown, so art.rs asks for it again at its next read.
pub fn art_target() -> Option<u64> {
    let Ok(a) = ART.lock() else { return None };
    match &a.want { Some(w) => w.as_ref().map(|(h, _)| *h), None => a.shown }
}

/// The cover art.rs asked for, made into a texture keep() then puts in the slot (on keep()'s thread, as the install).
unsafe fn art(image: usize) {
    let icon = ICON_TEX.load(Ordering::SeqCst); if icon == 0 { return; }
    let Ok(mut a) = ART.lock() else { return };
    if a.at.is_some_and(|t| t.elapsed() < ART_EVERY) { return; }
    let Some(want) = a.want.take() else { return };
    a.at = Some(Instant::now());
    let Some((hash, px)) = want else {
        a.shown = None;
        if TEX.swap(icon, Ordering::SeqCst) != icon { log("icon: no cover: the Spotify icon again"); }
        return;
    };
    a.uses += 1;
    let now = a.uses;
    // a cover kept from before: its texture as it is
    if let Some(c) = a.covers.iter_mut().find(|c| c.tex != 0 && c.hash == hash) {
        c.used = now;
        let t = c.tex;
        a.shown = Some(hash);
        TEX.store(t, Ordering::SeqCst);
        log(&format!("icon: cover -> texture {t:#x} (kept)"));
        return;
    }
    let shown = TEX.load(Ordering::SeqCst);
    let slot = if a.covers.len() < MAX_COVERS {
        let buf = VirtualAlloc(std::ptr::null(), 0x40000, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize;
        if buf == 0 { log("icon: no memory for a cover"); return; }
        a.covers.push(Cover { hash: 0, buf, tex: 0, used: 0 });
        a.covers.len() - 1
    } else {
        // the one shown longest ago, never the one on the wheel
        match a.covers.iter().enumerate().filter(|(_, c)| c.tex != shown).min_by_key(|(_, c)| c.used) {
            Some((i, _)) => i,
            None => return,
        }
    };
    let c = &mut a.covers[slot];
    // the slot's old cover goes (a failed creation below leaves the slot empty, never with pixels it does not show)
    c.hash = 0; c.tex = 0;
    std::ptr::copy_nonoverlapping(px.as_ptr(), c.buf as *mut u8, PIXELS);
    let t = create_over(image, c.buf);
    if t == 0 || view_record(t) == 0 { log("icon: cover texture/view not ready; not cached, the wheel keeps what it shows"); return; }
    *c = Cover { hash, buf: c.buf, tex: t, used: now };
    a.shown = Some(hash);
    TEX.store(t, Ordering::SeqCst);
    log(&format!("icon: cover -> texture {t:#x} (buffer {slot})"));
}

/// Keep our texture in The Vault's slot (lib.rs calls this a few times a second): swap it in once the game has
/// streamed the icon in, again if the game reloads it or gives it another slot; forget the slot if it is released.
pub unsafe fn keep(image: usize) {
    keep_logos(image);
    if ICON_BUF.load(Ordering::SeqCst) == 0 { return; }
    tls_ready(image);
    if ICON_TEX.load(Ordering::SeqCst) == 0 {
        // A non-null texture from startup need not be usable when the wheel starts streaming. Create it at the
        // same point we can actually publish it, after the game's original slot has finished loading.
        if vault_entry(image).is_none() { return; }
        let buf = ICON_BUF.load(Ordering::SeqCst);
        let t = create_over(image, buf);
        if t == 0 { log("icon: texture creation failed after the wheel loaded; disabling icon"); ICON_BUF.store(0, Ordering::SeqCst); return; }
        let record = view_record(t);
        if record == 0 { log("icon: base texture view not ready; disabling icon"); ICON_BUF.store(0, Ordering::SeqCst); return; }
        ICON_RECORD.store(record, Ordering::SeqCst);
        ICON_TEX.store(t, Ordering::SeqCst);
        TEX.store(t, Ordering::SeqCst);
        // Publish the base by itself first. A cover already queued during startup must not be created and cached
        // in the same tick as the initial texture/slot setup (the first cover could otherwise stay blank forever).
        if let Ok(mut a) = ART.lock() { a.at = Some(Instant::now()); }
        log(&format!("icon: wheel loaded; texture {t:#x} created over pixels {buf:#x}"));
        probe::dump(image, t, 0x70, "icon: texture");
    }
    art(image);
    let content = TEX.load(Ordering::SeqCst);
    let t = ICON_TEX.load(Ordering::SeqCst); // stable texture, including while the menu remains open
    let record = if content == t { ICON_RECORD.load(Ordering::SeqCst) } else { view_record(content) };
    if retarget_view(rq(t + 0x28), record) {
        log(&format!("icon: live view -> descriptor {record:#x} (content {content:#x})"));
    }
    let e = SLOT_ENTRY.load(Ordering::SeqCst);
    match vault_entry(image) {
        Some(ne) => {
            let cur = rq(ne);
            if ne != e || cur != t {
                // the game's own texture (put back on unload); not one of ours (the icon or an earlier cover)
                if cur != t && !ours(cur) { OLD_TEX.store(cur, Ordering::SeqCst); }
                SLOT_ENTRY.store(ne, Ordering::SeqCst);
                wq(ne, t);
                let why = if e == 0 { "" } else if ne != e { " (slot moved)" } else if ours(cur) { "" } else { " (game reloaded it)" };
                log(&format!("icon: slot entry {ne:#x}: texture {cur:#x} -> ours {t:#x}{why}"));
            }
        }
        None => if e != 0 { SLOT_ENTRY.store(0, Ordering::SeqCst); log("icon: The Vault's slot was released; waiting for it again"); }
    }
}

/// A valid legacy/custom RGBA file wins; missing or broken overrides use the embedded PNG.
fn load_pixels(path: &std::path::Path) -> Result<Vec<u8>, String> {
    match std::fs::read(path) {
        Ok(data) if data.len() == PIXELS => return Ok(data),
        Ok(data) => log(&format!("icon: {} has {} bytes, want {PIXELS}; using built-in icon", path.display(), data.len())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
        Err(e) => log(&format!("icon: {}: {e}; using built-in icon", path.display())),
    }
    crate::art::decode_icon(include_bytes!("../assets/icon.png"))
        .map_err(|e| format!("built-in icon: {e}"))?
        .ok_or_else(|| "built-in icon: no usable picture".to_string())
}

/// Prepare the pixels and point our row at The Vault's icon key; keep() creates the texture once its slot is loaded.
#[no_mangle]
pub unsafe extern "system" fn vi_icon_install(_: *const u64) -> u32 {
    if !crate::build_ok() { return 1; }
    let image = match crate::find_image() { Some((b, _)) => b, None => return 1 };
    let r = radio_object(image); if r == 0 { return 2; }
    if ICON_BUF.load(Ordering::SeqCst) != 0 { log("icon: already installed or waiting for the wheel"); return 0; }
    let path = crate::our_dir().join("icon_rgba.bin");
    let data = match load_pixels(&path) { Ok(data) => data, Err(e) => { log(&format!("icon: {e}")); return 3; } };
    use sha2::{Digest, Sha256};
    log(&format!("icon: {} pixels SHA-256 {:x}", if path.is_file() { "override/fallback" } else { "built-in" }, Sha256::digest(&data)));
    // the title's thread-local block, as larp makes it before calling title code from its own threads
    tls_ready(image);
    // our row must exist before anything is made, so a failed try leaves nothing behind (lib.rs retries 8)
    let row = match our_row(r) { Some(x) => x, None => { log("icon: our UI row not found"); return 8; } };
    let buf = VirtualAlloc(std::ptr::null(), 0x40000, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize;
    if buf == 0 { return 4; }
    std::ptr::copy_nonoverlapping(data.as_ptr(), buf as *mut u8, PIXELS);
    // the D3D description the title derives: word 11 is the layout; 0x100 = swizzle 0 = larp's linear rows
    let mut d3d = [0u32; SPARE / 4]; // the title writes 64 bytes (16 words); see SPARE
    let mut desc = [0u8; SPARE];
    desc[..DESC.len()].copy_from_slice(&DESC);
    let to_d3d: unsafe extern "system" fn(u64, u64, u64, u64) -> u64 = std::mem::transmute(image + FN_D3D_DESC);
    to_d3d(d3d.as_mut_ptr() as u64, desc.as_mut_ptr() as u64, BIND, 1);
    log(&format!("icon: d3d desc {:x?}", &d3d[..16]));
    if let Some(i) = d3d[16..].iter().position(|&w| w != 0) {
        log(&format!("icon: d3d desc has words written past its first 16 (word {}); kept inside the spare room", 16 + i));
    }
    spare_used("desc (d3d)", &desc, DESC.len());
    if d3d[11] != 0x100 { log("icon: layout word is not 0x100 (linear); not creating"); return 9; }
    ICON_BUF.store(buf, Ordering::SeqCst);
    // our wheel row: The Vault's icon key (showing the row is what makes the game stream that icon in)
    if rq(row + 8) != VAULT_ICON_KEY as usize { OLD_ROW_ICON.store(rq(row + 8), Ordering::SeqCst); }
    wq(row + 8, VAULT_ICON_KEY as usize); set_changed(r);
    log(&format!("icon: row {row:#x} icon key -> {VAULT_ICON_KEY:#x}"));
    // the slot: now if The Vault's icon is already loaded (a reload mid-game), else as soon as it is
    keep(image);
    if SLOT_ENTRY.load(Ordering::SeqCst) == 0 { log("icon: The Vault's icon not loaded yet; creating and swapping in ours once the wheel shows it"); }
    0
}

// ---- ON DEMAND show logos (odplay.rs): the same swap for donor icon keys our shows carry ----

struct Logo { key: u64, buf: usize, tex: usize, entry: usize, slot: usize, pinned: usize, last: [usize; 9] }
static LOGOS: Mutex<Vec<Logo>> = Mutex::new(Vec::new());

// The game unloads a picture with image+0x516b5d0(registry value*, slot entry*): it takes the slot's texture, frees
// that texture's memory (texture+0x18, for ours: our pixel buffer) and returns it to be destroyed. Test 49 crashed the
// second time On Demand opened: our texture had been unloaded. A detour puts the game's own texture back in the slot
// first, so the game frees its own; ours stays whole for the next load.
const FN_UNLOAD: usize = 0x516b5d0;
/// (registry value*, amount): a user lets go of a picture (unloaded when the count reaches 0)
const FN_RELEASE: usize = 0x108700;
const PRO_UNLOAD: [u8; 5] = [0x41, 0x57, 0x41, 0x56, 0x56]; // push r15; push r14; push rsi
const MAX_SWAPS: usize = 16;
/// the game's texture whose view shows our logo, per logo; the detour reads them without a lock
static SWAP_GAME: [AtomicUsize; MAX_SWAPS] = [const { AtomicUsize::new(0) }; MAX_SWAPS];
static ORIG_UNLOAD: AtomicUsize = AtomicUsize::new(0);
static UNLOADS: AtomicUsize = AtomicUsize::new(0);
static UNLOAD_PATCH: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());

/// Test 52: the carousel keeps the game's texture once its picture has loaded, so a slot swap is not seen. Instead the
/// game texture's view points at our texture's descriptor record (as covers do on the wheel); before the game unloads
/// that texture its view gets its own record back, so the game releases its own.
static SWAP_REC: [AtomicUsize; MAX_SWAPS] = [const { AtomicUsize::new(0) }; MAX_SWAPS];

/// our texture in the picture's slot (test 56), per logo
static SWAP_OURS: [AtomicUsize; MAX_SWAPS] = [const { AtomicUsize::new(0) }; MAX_SWAPS];

unsafe extern "system" fn unload_hook(value: usize, holder: usize) -> usize {
    if holder != 0 {
        let t = rq(holder);
        if t != 0 {
            for i in 0..MAX_SWAPS {
                let ours = SWAP_OURS[i].load(Ordering::SeqCst);
                let game = SWAP_GAME[i].load(Ordering::SeqCst);
                if game == 0 || (t != ours && t != game) { continue; }
                // the game's texture back in the slot, with its own record, so the game releases only what is its own
                let rec = SWAP_REC[i].swap(0, Ordering::SeqCst);
                SWAP_GAME[i].store(0, Ordering::SeqCst);
                SWAP_OURS[i].store(0, Ordering::SeqCst);
                let v = rq(game + 0x28);
                if v != 0 && rec != 0 { wq(v + 0x18, rec); }
                if t == ours { wq(holder, game); }
                PINNED[i].store(0, Ordering::SeqCst);
                UNLOADS.fetch_add(1, Ordering::Relaxed);
                break;
            }
        }
    }
    let f: unsafe extern "system" fn(usize, usize) -> usize = std::mem::transmute(ORIG_UNLOAD.load(Ordering::SeqCst));
    UNLOADING.fetch_add(1, Ordering::SeqCst);
    let r = f(value, holder);
    UNLOADING.fetch_sub(1, Ordering::SeqCst);
    r
}

pub fn logo_unloads() -> usize { UNLOADS.load(Ordering::Relaxed) }

/// Slot index the registry gives an icon key (None: not registered; Some(0): registered, not loaded).
pub unsafe fn slot_of(image: usize, key: u64) -> Option<usize> { slot_index(image, key) }

/// Show `px` (256x256 RGBA8) wherever the game draws picture `key` (a donor).
pub fn add_logo(key: u64, px: &[u8]) -> bool {
    if px.len() != PIXELS { return false; }
    let mut logos = LOGOS.lock().unwrap();
    if logos.len() >= MAX_SWAPS { return false; }
    unsafe {
        if ORIG_UNLOAD.load(Ordering::SeqCst) == 0 {
            let image = crate::image_base();
            let Some(page) = crate::hook::near_page(image) else { log("icon: no free page near the image"); return false };
            let mut at = page;
            if let Err(e) = crate::hook::detour(&mut at, image + FN_UNLOAD, &PRO_UNLOAD, unload_hook as *const () as usize, false, &ORIG_UNLOAD, &UNLOAD_PATCH) {
                log(&format!("icon: no unload detour: {e}")); ORIG_UNLOAD.store(0, Ordering::SeqCst); return false;
            }
        }
    }
    let buf = unsafe { VirtualAlloc(std::ptr::null(), 0x40000, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as usize;
    if buf == 0 { return false; }
    unsafe { std::ptr::copy_nonoverlapping(px.as_ptr(), buf as *mut u8, PIXELS); }
    let slot = logos.len();
    logos.push(Logo { key, buf, tex: 0, entry: 0, slot, pinned: 0, last: [0; 9] });
    true
}

/// keep(): makes our texture once the game is up (title calls need its thread state, so not on the guard thread);
/// the guard thread below puts it in the picture's slot the moment the game gives the picture one.
unsafe fn keep_logos(image: usize) {
    let Ok(mut logos) = LOGOS.try_lock() else { return };
    if logos.is_empty() { return; }
    let slots = rq(image + G_SLOTS);
    if slots == 0 { return; }
    let lookup: unsafe extern "system" fn(u64) -> usize = std::mem::transmute(image + probe::FN_LOOKUP);
    for l in logos.iter_mut() {
        if l.tex == 0 {
            tls_ready(image);
            let t = create_over(image, l.buf);
            if t == 0 || view_record(t) == 0 { log(&format!("icon: show logo {:#x}: texture not made", l.key)); continue; }
            l.tex = t;
            snap_logo(t, l.slot);
            EARLY_TEX[l.slot].store(t, Ordering::SeqCst);
            EARLY_KEY[l.slot].store(l.key as usize, Ordering::SeqCst);
            log(&format!("icon: show logo {:#x}: texture {t:#x} ready; it goes in the slot as soon as the game loads the picture", l.key));
        }
        l.pinned = PINNED[l.slot].load(Ordering::SeqCst);
        let v = lookup(l.key);
        let idx = if v == 0 { 0 } else { rq(v) >> 48 };
        if idx != 0 { watch_logo(image, l, idx, slots + 16 * idx); }
    }
}

// test 60: the swap happens on the guard thread (every millisecond), so the game's picture is never drawn first.
// Test 59 swapped from keep() at 10 Hz after waiting for the picture to load: the clock showed for a moment.
static EARLY_TEX: [AtomicUsize; MAX_SWAPS] = [const { AtomicUsize::new(0) }; MAX_SWAPS];
static EARLY_KEY: [AtomicUsize; MAX_SWAPS] = [const { AtomicUsize::new(0) }; MAX_SWAPS];
/// the slot index we hold a user count on, per logo
static PINNED: [AtomicUsize; MAX_SWAPS] = [const { AtomicUsize::new(0) }; MAX_SWAPS];
/// >0 while the game's unload runs: the guard must not put ours back into a slot being unloaded
static UNLOADING: AtomicUsize = AtomicUsize::new(0);
static SWAPS_LOGGED: AtomicUsize = AtomicUsize::new(0);

// test 61: tests 59/60 kept our texture in the slot and put back what the game's stream-in wrote into it. That left
// the game's streamed memory with nothing to free it (a leak per visit), and on leaving the game freed our buffer as if
// it were its own memory (risky over a long session). Now the game's own texture stays in the slot and keeps all of
// its memory; we only rewrite its 32-byte descriptor record (what the GPU reads: address, size, format, layout) with
// ours, within a millisecond of each stream-in. The game frees exactly what it made.
static GAME_REC: [AtomicUsize; MAX_SWAPS] = [const { AtomicUsize::new(0) }; MAX_SWAPS];
static GAME_REC_BYTES: Mutex<[[usize; 4]; MAX_SWAPS]> = Mutex::new([[0; 4]; MAX_SWAPS]);
static REC_LOGGED: AtomicUsize = AtomicUsize::new(0);

unsafe fn guard_records() {
    if UNLOADING.load(Ordering::SeqCst) != 0 { return; }
    let Ok(snaps) = SNAPS.try_lock() else { return };
    let image = crate::image_base();
    let slots = rq(image + G_SLOTS);
    if slots == 0 { return; }
    let lookup: unsafe extern "system" fn(u64) -> usize = std::mem::transmute(image + probe::FN_LOOKUP);
    for i in 0..MAX_SWAPS {
        let t = EARLY_TEX[i].load(Ordering::SeqCst);
        if t == 0 { continue; }
        let Some(sn) = snaps.iter().find(|x| x.tex == t) else { continue };
        let v = lookup(EARLY_KEY[i].load(Ordering::SeqCst) as u64);
        if v == 0 { continue; }
        let idx = rq(v) >> 48;
        if idx == 0 { continue; }
        let e = slots + 16 * idx;
        let cur = rq(e);
        if cur == 0 || ours(cur) { continue; }
        // not streamed in yet: the game shows its empty tile, as for its own shows
        if rq(cur + 0x18) == 0 { continue; }
        let rec = view_record(cur);
        if rec == 0 { continue; }
        let mut now = [0usize; 4];
        for (k, x) in now.iter_mut().enumerate() { *x = rq(rec + 8 * k); }
        if now == sn.rec_bytes { continue; }
        if UNLOADING.load(Ordering::SeqCst) != 0 { return; }
        // the game's bytes, to give back on unload of the mod
        GAME_REC[i].store(rec, Ordering::SeqCst);
        if let Ok(mut g) = GAME_REC_BYTES.lock() { g[i] = now; }
        for k in 0..4 { wq(rec + 8 * k, sn.rec_bytes[k]); }
        if PINNED[i].load(Ordering::SeqCst) != idx {
            (*((e + 8) as *const std::sync::atomic::AtomicU16)).fetch_add(1, Ordering::SeqCst);
            PINNED[i].store(idx, Ordering::SeqCst);
        }
        if REC_LOGGED.fetch_add(1, Ordering::Relaxed) < 200 {
            log(&format!("icon: show logo {:#x}: slot {idx} game texture {cur:#x} record {rec:#x}: game's descriptor -> ours (unloads so far {})",
                EARLY_KEY[i].load(Ordering::SeqCst), logo_unloads()));
        }
    }
}

#[allow(dead_code)]
unsafe fn guard_swaps() {
    if UNLOADING.load(Ordering::SeqCst) != 0 { return; }
    let image = crate::image_base();
    let slots = rq(image + G_SLOTS);
    if slots == 0 { return; }
    let lookup: unsafe extern "system" fn(u64) -> usize = std::mem::transmute(image + probe::FN_LOOKUP);
    for i in 0..MAX_SWAPS {
        let t = EARLY_TEX[i].load(Ordering::SeqCst);
        if t == 0 { continue; }
        let v = lookup(EARLY_KEY[i].load(Ordering::SeqCst) as u64);
        if v == 0 { continue; }
        let idx = rq(v) >> 48;
        if idx == 0 { continue; }
        let e = slots + 16 * idx;
        let cur = rq(e);
        if cur == 0 || cur == t || ours(cur) { continue; }
        if UNLOADING.load(Ordering::SeqCst) != 0 { return; }
        SWAP_REC[i].store(0, Ordering::SeqCst);
        SWAP_GAME[i].store(cur, Ordering::SeqCst);
        SWAP_OURS[i].store(t, Ordering::SeqCst);
        wq(e, t);
        // a user count, so the game does not unload the picture between visits
        if PINNED[i].load(Ordering::SeqCst) != idx {
            (*((e + 8) as *const std::sync::atomic::AtomicU16)).fetch_add(1, Ordering::SeqCst);
            PINNED[i].store(idx, Ordering::SeqCst);
        }
        if SWAPS_LOGGED.fetch_add(1, Ordering::Relaxed) < 20 {
            log(&format!("icon: show logo {:#x}: slot {idx} texture {cur:#x} (game{}) -> ours {t:#x} (unloads so far {})",
                EARLY_KEY[i].load(Ordering::SeqCst), if rq(cur + 0x18) == 0 { ", not loaded yet" } else { ", already loaded" }, logo_unloads()));
        }
    }
}

static WATCHES: AtomicUsize = AtomicUsize::new(0);

// test 58: every On Demand visit the game streams the picture in again INTO the slot's texture (ours): it writes its
// memory at +0x18 (and drops it on leaving), whatever the counts say. Putting +0x18 back 10 times a second was not
// enough (blank). The guard below keeps a copy of our texture's fields and its descriptor record as made, and puts
// back whatever the game changed within a millisecond, before a frame is drawn with it.
struct Snap { tex: usize, fields: [usize; 7], rec: usize, rec_bytes: [usize; 4] }
static SNAPS: Mutex<Vec<Snap>> = Mutex::new(Vec::new());
static GUARD: std::sync::Once = std::sync::Once::new();
static GUARD_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static GUARD_FIXES: AtomicUsize = AtomicUsize::new(0);
/// texture fields +0x18..+0x50; the ones put back (memory, size/format/layout); +0x20/+0x28/+0x30 only logged
const SNAP_RESTORE: [bool; 7] = [true, false, false, false, true, true, true];

unsafe fn snap_logo(t: usize, slot: usize) {
    let mut f = [0usize; 7];
    for (i, v) in f.iter_mut().enumerate() { *v = rq(t + 0x18 + 8 * i); }
    let rec = view_record(t);
    let mut rb4 = [0usize; 4];
    if rec != 0 { for (i, v) in rb4.iter_mut().enumerate() { *v = rq(rec + 8 * i); } }
    if let Ok(mut s) = SNAPS.lock() {
        s.retain(|x| x.tex != t);
        let _ = slot;
        s.push(Snap { tex: t, fields: f, rec, rec_bytes: rb4 });
    }
    GUARD_ON.store(true, Ordering::SeqCst);
    GUARD.call_once(|| { let _ = std::thread::Builder::new().name("vi_logo_guard".into()).spawn(|| loop {
        std::thread::sleep(Duration::from_millis(1));
        if !GUARD_ON.load(Ordering::SeqCst) { continue; }
        unsafe { guard_records(); }
    }); });
}

#[allow(dead_code)]
unsafe fn guard_logos() {
    let Ok(snaps) = SNAPS.try_lock() else { return };
    let slots = rq(crate::image_base() + G_SLOTS);
    for sn in snaps.iter() {
        // only while our texture is the one in a slot (the unload detour may have put the game's back)
        let mut in_slot = false;
        for i in 0..MAX_SWAPS { if SWAP_OURS[i].load(Ordering::SeqCst) == sn.tex { in_slot = true; } }
        if !in_slot || slots == 0 { continue; }
        let mut changed = Vec::new();
        for i in 0..7 {
            let a = sn.tex + 0x18 + 8 * i;
            let now = rq(a);
            if now != sn.fields[i] { changed.push(format!("+{:#x} {:#x}->{:#x}", 0x18 + 8 * i, sn.fields[i], now)); if SNAP_RESTORE[i] { wq(a, sn.fields[i]); } }
        }
        let rec = view_record(sn.tex);
        if rec != sn.rec { changed.push(format!("record {:#x}->{rec:#x}", sn.rec)); }
        if sn.rec != 0 {
            for i in 0..4 {
                let now = rq(sn.rec + 8 * i);
                if now != sn.rec_bytes[i] { changed.push(format!("rec+{:#x} {:#x}->{now:#x}", 8 * i, sn.rec_bytes[i])); wq(sn.rec + 8 * i, sn.rec_bytes[i]); }
            }
        }
        if !changed.is_empty() && GUARD_FIXES.fetch_add(1, Ordering::Relaxed) < 60 {
            log(&format!("icon: logo guard {:#x}: game changed {}; ours again", sn.tex, changed.join(", ")));
        }
    }
}

/// test 57 (diagnostic): every change in what the game holds for a logo's picture, to see what later On Demand visits
/// use: registry value, slot texture, slot count/level, each texture's memory and view record, the game view's record.
unsafe fn watch_logo(image: usize, l: &mut Logo, idx: usize, e: usize) {
    let lookup: unsafe extern "system" fn(u64) -> usize = std::mem::transmute(image + probe::FN_LOOKUP);
    let v = lookup(l.key);
    let cur = rq(e);
    let game = SWAP_GAME[l.slot].load(Ordering::SeqCst);
    let now = [if v == 0 { 0 } else { rq(v) }, idx, cur, (rd(e + 8) & 0xffff) as usize, rb(e + 0xc) as usize,
               if game != 0 { rq(game + 0x18) } else { 0 }, view_record(game), view_record(l.tex),
               if cur != 0 && probe::readable(cur, 0x80) { rq(cur + 0x18) } else { 0 }];
    if now == l.last { return; }
    l.last = now;
    if WATCHES.fetch_add(1, Ordering::Relaxed) >= 300 { return; }
    log(&format!("icon: watch {:#x}: value {:#x} slot {} tex {:#x}{} count {:#x} level {} | game tex mem {:#x} rec {:#x} | ours rec {:#x} | slot tex mem {:#x}",
        l.key, now[0], now[1], now[2], if ours(cur) { " (ours)" } else { "" }, now[3], now[4], now[5], now[6], now[7], now[8]));
}

// The art registry's tables (image+0x4f66960's second search): a u32 count at G_ART_TABLES - 8, then pointers to
// tables {+0 values (u64 each), +0x10 keys (sorted u64), +0x20 u32 count, +0x30 u8 1 = in use}.
const G_ART_TABLES: usize = 0x929cf20;

/// The registry's value for an art key (0: unknown).
pub unsafe fn art_value(image: usize, key: u64) -> u64 {
    let lookup: unsafe extern "system" fn(u64) -> usize = std::mem::transmute(image + probe::FN_LOOKUP);
    let e = lookup(key);
    if e == 0 { 0 } else { rq(e) as u64 }
}

/// Every art key whose value has picture type `ty` (low 12 bits), with its slot (0: not loaded).
pub unsafe fn art_keys_of_type(image: usize, ty: u64) -> Vec<(u64, usize)> {
    let mut out = Vec::new();
    let n = rd(image + G_ART_TABLES - 8) as usize;
    if n == 0 || n > 4096 { log(&format!("icon: art tables: count {n}?")); return out; }
    for t in 0..n {
        let tab = rq(image + G_ART_TABLES + 8 * t);
        if tab == 0 || !probe::readable(tab, 0x38) || rb(tab + 0x30) != 1 { continue; }
        let (vals, keys, cnt) = (rq(tab), rq(tab + 0x10), rd(tab + 0x20) as usize);
        if vals == 0 || keys == 0 || cnt == 0 || cnt > 1 << 22 || !probe::readable(keys, cnt * 8) || !probe::readable(vals, cnt * 8) { continue; }
        for i in 0..cnt {
            let v = rq(vals + 8 * i) as u64;
            if v & 0xfff == ty { out.push((rq(keys + 8 * i) as u64, (v >> 48) as usize)); }
        }
    }
    out
}

unsafe fn remove_logos() {
    GUARD_ON.store(false, Ordering::SeqCst);
    for i in 0..MAX_SWAPS { EARLY_TEX[i].store(0, Ordering::SeqCst); }
    std::thread::sleep(Duration::from_millis(5));
    if let Ok(g) = GAME_REC_BYTES.lock() {
        let snaps = SNAPS.lock();
        for i in 0..MAX_SWAPS {
            let rec = GAME_REC[i].swap(0, Ordering::SeqCst);
            if rec == 0 { continue; }
            // only if it still holds ours (a stream-in since may have written the game's own again)
            let ours_bytes = snaps.as_ref().ok().and_then(|s| s.iter().find(|x| x.rec != 0 && (0..4).all(|k| rq(rec + 8 * k) == x.rec_bytes[k])).map(|_| ()));
            if ours_bytes.is_some() { for k in 0..4 { wq(rec + 8 * k, g[i][k]); } }
        }
    }
    if let Ok(mut s) = SNAPS.lock() { s.clear(); }
    if let Ok(mut logos) = LOGOS.lock() {
        for l in logos.iter_mut() {
            l.pinned = PINNED[l.slot].swap(0, Ordering::SeqCst);
            let rec = SWAP_REC[l.slot].swap(0, Ordering::SeqCst);
            let game = SWAP_GAME[l.slot].swap(0, Ordering::SeqCst);
            let ours = SWAP_OURS[l.slot].swap(0, Ordering::SeqCst);
            if l.entry != 0 && rec != 0 && l.tex != 0 && rq(l.entry + 0x18) == view_record(l.tex) { wq(l.entry + 0x18, rec); }
            // the slot: the game's texture back where ours is
            if game != 0 && ours != 0 && l.pinned != 0 {
                let e = rq(crate::image_base() + G_SLOTS) + 16 * l.pinned;
                if rq(e) == ours { wq(e, game); }
            }
            if l.pinned != 0 {
                let image = crate::image_base();
                let lookup: unsafe extern "system" fn(u64) -> usize = std::mem::transmute(image + probe::FN_LOOKUP);
                let v = lookup(l.key);
                if v != 0 && (rq(v) >> 48) as usize == l.pinned {
                    let release: unsafe extern "system" fn(usize, u32) = std::mem::transmute(image + FN_RELEASE);
                    release(v, 1);
                }
            }
        }
        logos.clear();
    }
    if !UNLOAD_PATCH.lock().unwrap().is_empty() { crate::hook::undo_detours(&UNLOAD_PATCH); }
}

/// Undo the swap (the texture itself stays; nothing frees it).
#[no_mangle]
pub unsafe extern "system" fn vi_icon_remove(_: *const u64) -> u32 {
    remove_logos();
    // never installed (icon decoding failed, or start-up stopped early, e.g. on another game build): touch nothing
    if TEX.load(Ordering::SeqCst) == 0 && SLOT_ENTRY.load(Ordering::SeqCst) == 0 && OLD_ROW_ICON.load(Ordering::SeqCst) == 0 { return 0; }
    let image = match crate::find_image() { Some((b, _)) => b, None => return 1 };
    let r = radio_object(image); if r == 0 { return 2; }
    let display = ICON_TEX.load(Ordering::SeqCst);
    if display != 0 { retarget_view(rq(display + 0x28), ICON_RECORD.load(Ordering::SeqCst)); }
    let e = SLOT_ENTRY.swap(0, Ordering::SeqCst);
    if e != 0 { wq(e, OLD_TEX.load(Ordering::SeqCst)); }
    if let Some(row) = our_row(r) { let old = OLD_ROW_ICON.load(Ordering::SeqCst); if old != 0 { wq(row + 8, old); set_changed(r); } }
    log("icon: removed (slot + row restored)");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_view_changes_content_without_replacing_its_identity() {
        // A draw already submitted with the old descriptor must still have its old content.
        let old_record = [11usize; 4];
        let new_record = [22usize; 4];
        let old = old_record.as_ptr() as usize;
        let new = new_record.as_ptr() as usize;
        let mut view = [0usize, 123, 456, old];
        let cached_view = view.as_mut_ptr() as usize;
        let queued_draw_record = view[3];
        unsafe {
            assert!(retarget_view(cached_view, new));
            assert_eq!(view, [0, 123, 456, new]);
            assert_eq!(*(queued_draw_record as *const usize), 11);
            assert_eq!(*(view[3] as *const usize), 22);
            assert!(!retarget_view(cached_view, new));
            assert!(!retarget_view(cached_view, 0));
            assert!(retarget_view(cached_view, old)); // no cover -> original Spotify descriptor
            assert_eq!(view[3], old);
        }
        assert_eq!(old_record, [11; 4]);
        assert_eq!(new_record, [22; 4]);
    }

    #[test]
    fn embedded_icon_and_optional_overrides() {
        let dir = std::env::temp_dir().join(format!("vi-radio-icon-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _cleanup = Cleanup(dir.clone());
        let path = dir.join("icon_rgba.bin");
        let built_in = load_pixels(&path).expect("missing override uses embedded PNG on a fresh thread");
        assert_eq!(built_in.len(), PIXELS);
        // [VIctoryLarp2077] the Bluetooth tile: no clear pixel, its ground to the corners, the white sign in the middle.
        assert!(built_in.iter().skip(3).step_by(4).all(|&a| a == 255), "a full tile, as the wheel's others");
        assert!(built_in[..3].iter().all(|&c| c < 60), "dark corners");
        let middle = (H / 2 * W + W / 2) * 4;
        assert!(built_in[middle..middle + 3].iter().all(|&c| c > 230), "the sign");
        let custom = vec![37; PIXELS];
        std::fs::write(&path, &custom).unwrap();
        assert_eq!(load_pixels(&path).unwrap(), custom, "valid custom icon wins unchanged");
        std::fs::write(&path, [1, 2, 3]).unwrap();
        assert_eq!(load_pixels(&path).unwrap(), built_in, "invalid size falls back");
        assert_eq!(load_pixels(&dir).unwrap(), built_in, "unreadable override falls back");
    }
}
