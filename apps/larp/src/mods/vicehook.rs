//! [nvfix] The part of ViceHook's API a VISE plugin asks for (Refuel's fuel gauge): its overlay
//! drawing, `drawRect`, `drawText` and `getTextWidth`, after VISE 1.2.1's ViceHook compatibility
//! layer (`compat/vicehook`, MIT, letilav0; ViceHook's ABI: github.com/0x000NULL/vicehook). A
//! plugin finds them as it would ViceHook's: `GetModuleHandleW(L"ViceHook.dll")`, then
//! `GetProcAddress`. Where a real ViceHook is loaded, the plugin gets that one.
//!
//! What a plugin draws in one script tick is one frame of its drawing: the runner's own tick, put
//! after the plugin's by the plugin's first draw, hands it to the overlay
//! (`larp_gpu::overlay::moddraw`) when it differs from the last.
//!
//! A plugin that links ViceHook.dll itself (VIewpoint) needs a file of that name to load at all: the
//! runner then writes a small DLL of its own making (`stub`), whose exports jump into the runner
//! (`host`), and loads it before the mods. Scripts registered with `scriptRegister` run as fibers in
//! the runner's script tick, as ViceHook runs them.

use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use larp_gpu::overlay::moddraw::{self, Draw};

/// The module a plugin gets for `ViceHook.dll`: the stand-in of VISE's core
/// (`super::vise_gameui`), when no ViceHook of its own is loaded.
pub fn module(name: &[u8]) -> Option<usize> {
    if !name.eq_ignore_ascii_case(b"vicehook.dll") {
        return None;
    }
    // SAFETY: a NUL-terminated name.
    let real = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(c"ViceHook.dll".as_ptr().cast()) };
    if !real.is_null() {
        return None;
    }
    super::vise_gameui::core_module(b"vise_core.dll")
}

/// ViceHook's export `name`, when `module` is what [`module`] gave: ours, or none for one the
/// runner has not.
pub fn export(module: usize, name: &[u8]) -> Option<usize> {
    if module == 0 || Some(module) != super::vise_gameui::core_module(b"vise_core.dll") {
        return None;
    }
    let ours = match name {
        b"drawRect" => draw_rect as *const () as usize,
        b"drawText" => draw_text as *const () as usize,
        b"getTextWidth" => text_width as *const () as usize,
        _ => return None,
    };
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!("vicehook: a plugin draws over the game with ViceHook's drawRect and drawText (the runner's)");
    }
    Some(ours)
}

/// What plugins drew since the last of our ticks, and what is shown.
struct Frames {
    building: Vec<Draw>,
    shown: Vec<Draw>,
}

static FRAMES: Mutex<Frames> = Mutex::new(Frames { building: Vec::new(), shown: Vec::new() });

/// The most a frame keeps: a plugin that draws without end stays bounded.
const MOST: usize = 512;

/// Puts [`flush`] in the ticks, once.
fn flush_tick() {
    static TICK: AtomicBool = AtomicBool::new(false);
    if !TICK.swap(true, Ordering::AcqRel) {
        larp_hle::script::on_tick(Arc::new(|_| flush()));
    }
}

fn add(draw: Draw) {
    flush_tick();
    let mut f = FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if f.building.len() < MOST {
        f.building.push(draw);
    }
}

/// One frame of drawing done: shown if it changed (nothing drawn hides it).
fn flush() {
    let mut f = FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut frame = std::mem::take(&mut f.building);
    host::notes(&mut frame);
    if frame == f.shown {
        return;
    }
    f.shown = frame.clone();
    drop(f);
    moddraw::show(frame);
}

fn finite(v: &[f32]) -> bool {
    v.iter().all(|v| v.is_finite() && v.abs() < 16.0)
}

extern "C" fn draw_rect(x: f32, y: f32, w: f32, h: f32, rgba: u32) {
    if finite(&[x, y, w, h]) && w > 0.0 && h > 0.0 && rgba & 0xFF != 0 {
        add(Draw::Rect { x, y, w, h, rgba });
    }
}

/// The plugin's text, at most 255 bytes (as VISE's labels).
fn text(utf8: *const c_char) -> Option<String> {
    if utf8.is_null() {
        return None;
    }
    // SAFETY: the plugin's NUL-terminated text.
    let t = unsafe { CStr::from_ptr(utf8) }.to_string_lossy();
    (!t.is_empty() && t.len() <= 255).then(|| t.into_owned())
}

extern "C" fn draw_text(utf8: *const c_char, x: f32, y: f32, size: f32, rgba: u32, align: i32) {
    if let Some(text) = text(utf8)
        && finite(&[x, y, size])
        && size > 0.0
        && rgba & 0xFF != 0
    {
        add(Draw::Text { text, x, y, size, rgba, align });
    }
}

extern "C" fn text_width(utf8: *const c_char, size: f32) -> f32 {
    text(utf8).map_or(0.0, |t| moddraw::text_width(&t, size))
}

mod host;
pub use host::stub_for;
