//! [nvfix] `vise.ui`, after VISE 1.2.1 (MIT, letilav0): the scripts' `on_hud` callbacks run once
//! a script tick, their drawing is collected into one list ([`paint::Op`]) and a thread of its
//! own paints it into the mods' overlay layer (`moddraw::show_layer`) when it changed. Fonts are
//! TrueType files under `scripts\` (or Windows' own fonts); the default is Segoe UI at 17 px, as
//! VISE's overlay. Pictures are PNG, JPEG, BMP or GIF files under `scripts\`.
//!
//! The runner has no ImGui menu: `on_menu` callbacks never run, and the window widgets
//! (`window`, `text`, `button`...) draw nothing (a button is never clicked).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_int;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use larp_gpu::overlay::moddraw;
use larp_luau::*;

use super::paint::{Font, Image, Op, Rgba, Shared};
use super::{current, fail, number_at, text_at};

/// What the HUD callback that runs now drew.
#[derive(Default)]
struct Frame {
    ops: Vec<Op>,
    clips: Vec<[f32; 4]>,
    fonts: Vec<u32>,
}

thread_local! {
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
    /// The last list handed to the painter, and the output's size it was for.
    static LAST: RefCell<Option<(Vec<Op>, (u32, u32))>> = const { RefCell::new(None) };
}

/// Runs `f` (a HUD callback) collecting what it draws into `ops`.
pub(crate) fn collect(ops: &mut Vec<Op>, f: impl FnOnce()) {
    FRAME.with(|fr| *fr.borrow_mut() = Some(Frame { ops: std::mem::take(ops), ..Frame::default() }));
    f();
    let frame = FRAME.with(|fr| fr.borrow_mut().take()).unwrap_or_default();
    *ops = frame.ops;
    if !frame.clips.is_empty() {
        ops.push(Op::Clip(None));
    }
}

fn in_frame() -> bool {
    FRAME.with(|f| f.borrow().is_some())
}

fn push_op(op: Op) {
    FRAME.with(|f| {
        if let Some(frame) = f.borrow_mut().as_mut()
            && frame.ops.len() < 64 * 1024
        {
            frame.ops.push(op);
        }
    });
}

// ---------------------------------------------------------------- the painter

struct Job {
    ops: Vec<Op>,
    size: (u32, u32),
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();

/// Hands this tick's list to the painter, when it differs from the last.
pub(crate) fn submit(ops: Vec<Op>) {
    let size = moddraw::output_size();
    let same = LAST.with(|l| l.borrow().as_ref().is_some_and(|(o, s)| *s == size && *o == ops));
    if same {
        return;
    }
    LAST.with(|l| *l.borrow_mut() = Some((ops.clone(), size)));
    LAST_EMPTY.store(ops.is_empty(), std::sync::atomic::Ordering::Relaxed);
    if ops.is_empty() {
        *JOB.lock().unwrap_or_else(PoisonError::into_inner) = None;
        moddraw::show_layer(None);
        return;
    }
    if !painter_started() {
        return;
    }
    *JOB.lock().unwrap_or_else(PoisonError::into_inner) = Some(Job { ops, size });
    WAKE.notify_one();
}

fn painter_started() -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    *STARTED.get_or_init(|| {
        std::thread::Builder::new()
            .name("larp-luau-hud".into())
            .spawn(|| loop {
                let job = {
                    let mut g = JOB.lock().unwrap_or_else(PoisonError::into_inner);
                    loop {
                        if let Some(j) = g.take() {
                            break j;
                        }
                        g = WAKE.wait(g).unwrap_or_else(PoisonError::into_inner);
                    }
                };
                let painted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::paint::paint(&job.ops, job.size))).ok().flatten();
                // A newer list may have emptied the HUD meanwhile: it is not shown again then.
                let emptied = LAST_EMPTY.load(std::sync::atomic::Ordering::Relaxed);
                if !emptied {
                    moddraw::show_layer(painted.map(|p| moddraw::Layer { output: job.size, x: p.x, y: p.y, width: p.width, height: p.height, rgba: p.rgba }));
                }
            })
            .is_ok()
    })
}

/// The HUD is empty now (what the painter is still painting is not shown).
static LAST_EMPTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// ---------------------------------------------------------------- fonts and pictures

struct Fonts {
    /// (file, size) → handle - 1.
    list: Vec<(PathBuf, u32, Shared<Font>)>,
}

static FONTS: Mutex<Fonts> = Mutex::new(Fonts { list: Vec::new() });

/// Windows' fonts folder.
fn windows_fonts() -> PathBuf {
    let root = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    root.join("Fonts")
}

fn load_font_file(file: &Path, px: u32) -> Option<u32> {
    let mut fonts = FONTS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(i) = fonts.list.iter().position(|(f, s, _)| f == file && *s == px) {
        return Some(i as u32 + 1);
    }
    if fonts.list.len() >= 64 {
        return None;
    }
    let font = Font::from_file(file, px as f32)?;
    fonts.list.push((file.to_path_buf(), px, Shared(Arc::new(font))));
    Some(fonts.list.len() as u32)
}

fn font(handle: u32) -> Option<Shared<Font>> {
    let fonts = FONTS.lock().unwrap_or_else(PoisonError::into_inner);
    fonts.list.get((handle as usize).checked_sub(1)?).map(|e| e.2.clone())
}

/// The overlay's face at a weight (0 regular, 1 semibold, 2 bold) and size.
fn face(weight: u32, px: u32) -> Option<Shared<Font>> {
    let names: &[&str] = match weight {
        1 => &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"],
        2 => &["segoeuib.ttf", "arialbd.ttf"],
        _ => &["segoeui.ttf", "arial.ttf"],
    };
    let dir = windows_fonts();
    names.iter().find_map(|n| load_font_file(&dir.join(n), px)).and_then(font)
}

/// The font a draw uses: the one asked for, else the pushed one, else the default.
fn font_for(id: Option<u32>) -> Option<Shared<Font>> {
    let pushed = FRAME.with(|f| f.borrow().as_ref().and_then(|fr| fr.fonts.last().copied()));
    match id.filter(|&i| i != 0).or(pushed) {
        Some(i) => font(i).or_else(|| face(0, 17)),
        None => face(0, 17),
    }
}

/// A path a script gave for a file under its scripts folder (`ext` the kinds it may be).
fn script_file(dir: &Path, path: &[u8], ext: &[&str]) -> Option<PathBuf> {
    let text = std::str::from_utf8(path).ok()?.replace('\\', "/");
    if text.is_empty() || text.len() > 1024 || text.contains('\0') {
        return None;
    }
    let p = Path::new(&text);
    let ok_ext = p.extension().and_then(|e| e.to_str()).is_some_and(|e| ext.iter().any(|x| e.eq_ignore_ascii_case(x)));
    if !ok_ext {
        return None;
    }
    if p.is_absolute() || text.starts_with('/') || text.contains(':') {
        return None;
    }
    if p.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return None;
    }
    Some(dir.join(p))
}

/// A font path: under the scripts folder, or one of Windows' own fonts (`C:/Windows/Fonts/x.ttf`).
fn font_file(dir: &Path, path: &[u8]) -> Option<PathBuf> {
    if let Some(f) = script_file(dir, path, &["ttf", "otf"]) {
        return f.is_file().then_some(f);
    }
    let text = std::str::from_utf8(path).ok()?.replace('/', "\\");
    let p = Path::new(&text);
    let name = p.file_name()?;
    let parent = p.parent()?;
    let fonts = windows_fonts();
    let same_dir = parent.to_string_lossy().eq_ignore_ascii_case(&fonts.to_string_lossy());
    let ext_ok = p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"));
    let f = fonts.join(name);
    (same_dir && ext_ok && f.is_file()).then_some(f)
}

static IMAGES: Mutex<Option<HashMap<PathBuf, Option<Shared<Image>>>>> = Mutex::new(None);

fn image(file: &Path) -> Option<Shared<Image>> {
    let mut g = IMAGES.lock().unwrap_or_else(PoisonError::into_inner);
    let cache = g.get_or_insert_with(HashMap::new);
    if let Some(i) = cache.get(file) {
        return i.clone();
    }
    let img = crate::padpicture::read(file)
        .and_then(|(w, h, rgba)| Image::from_rgba(w, h, &rgba, w as usize * 4))
        .map(|i| Shared(Arc::new(i)));
    if img.is_none() {
        tracing::warn!(file = %file.display(), "luau: a picture a script draws was not read");
    }
    if cache.len() < 256 {
        cache.insert(file.to_path_buf(), img.clone());
    }
    img
}

/// Live canvases: id → (owner, width, height, picture).
static CANVASES: Mutex<Vec<(u32, usize, u32, u32, Option<Shared<Image>>)>> = Mutex::new(Vec::new());
static NEXT_CANVAS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// A script's canvases go when it does.
pub(crate) fn forget(owner: usize) {
    CANVASES.lock().unwrap_or_else(PoisonError::into_inner).retain(|c| c.1 != owner);
}

// ---------------------------------------------------------------- arguments

/// The numbers at `from..from + N`, finite.
unsafe fn floats<const N: usize>(l: *mut lua_State, from: c_int, what: &str) -> Result<[f32; N], String> {
    let mut out = [0f32; N];
    for (k, o) in out.iter_mut().enumerate() {
        let i = from + k as c_int;
        // SAFETY: the caller's state.
        match unsafe { number_at(l, i) } {
            Some(v) if v.is_finite() && (v as f32).is_finite() => *o = v as f32,
            _ => return Err(format!("{what}: bad argument #{i} (a finite number expected)")),
        }
    }
    Ok(out)
}

/// An optional number at `i`, `default` when absent.
unsafe fn opt_float(l: *mut lua_State, i: c_int, default: f32, what: &str) -> Result<f32, String> {
    // SAFETY: the caller's state.
    unsafe {
        match lua_type(l, i) {
            LUA_TNIL | -1 => Ok(default),
            _ => floats::<1>(l, i, what).map(|v| v[0]),
        }
    }
}

unsafe fn opt_id(l: *mut lua_State, i: c_int) -> Option<u32> {
    // SAFETY: the caller's state.
    unsafe { number_at(l, i).filter(|v| v.is_finite() && *v >= 0.0 && *v <= f64::from(u32::MAX)).map(|v| v as u32) }
}

fn rgba(v: &[f32]) -> Rgba {
    [v[0], v[1], v[2], v[3]].map(|c| c.clamp(0.0, 1.0))
}

/// `true` and nothing else, or `false, message`.
unsafe fn done(l: *mut lua_State, r: Result<(), String>) -> c_int {
    // SAFETY: the caller's state.
    unsafe {
        match r {
            Ok(()) => {
                lua_pushboolean(l, 1);
                1
            }
            Err(e) => fail(l, &e),
        }
    }
}

// ---------------------------------------------------------------- the host functions

pub(super) unsafe extern "C-unwind" fn h_on_hud(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        if lua_type(l, 1) != LUA_TFUNCTION {
            return fail(l, "expected a function");
        }
        if !s.loading {
            return fail(l, "register UI callbacks during initialization");
        }
        if s.huds.len() >= 16 {
            return fail(l, "Luau UI callback limit exceeded");
        }
        s.huds.push(lua_ref(l, 1));
        lua_pushboolean(l, 1);
    }
    1
}

pub(super) unsafe extern "C-unwind" fn h_on_menu(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        if lua_type(l, 1) != LUA_TFUNCTION {
            return fail(l, "expected a function");
        }
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::info!("luau: a script's on_menu window is not shown (the runner has no ImGui menu; its menu.sync pages are in F10's Mods tab)");
        }
        lua_pushboolean(l, 1);
    }
    1
}

pub(super) unsafe extern "C-unwind" fn h_draw_rect(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let r = floats::<8>(l, 1, "draw_rect").and_then(|v| {
            let round = opt_float(l, 9, 0.0, "draw_rect")?;
            push_op(Op::Rect { x: v[0], y: v[1], w: v[2], h: v[3], c: rgba(&v[4..]), round: round.max(0.0) });
            Ok(())
        });
        done(l, r)
    }
}

pub(super) unsafe extern "C-unwind" fn h_draw_outline(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let r = floats::<8>(l, 1, "draw_rect_outline").and_then(|v| {
            let round = opt_float(l, 9, 0.0, "draw_rect_outline")?;
            let thick = opt_float(l, 10, 1.0, "draw_rect_outline")?;
            push_op(Op::Outline { x: v[0], y: v[1], w: v[2], h: v[3], c: rgba(&v[4..]), round: round.max(0.0), thick: thick.clamp(0.0, 256.0) });
            Ok(())
        });
        done(l, r)
    }
}

pub(super) unsafe extern "C-unwind" fn h_draw_gradient(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let v = match floats::<12>(l, 1, "draw_rect_gradient") {
            Ok(v) => v,
            Err(e) => return fail(l, &e),
        };
        let vertical = number_at(l, 13).is_some_and(|d| d == 1.0);
        let drawn = in_frame();
        push_op(Op::Gradient { x: v[0], y: v[1], w: v[2], h: v[3], c0: rgba(&v[4..8]), c1: rgba(&v[8..12]), vertical });
        lua_pushboolean(l, 1);
        lua_pushboolean(l, c_int::from(drawn));
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_draw_line(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let r = floats::<8>(l, 1, "draw_line").and_then(|v| {
            let thick = opt_float(l, 9, 1.0, "draw_line")?;
            push_op(Op::Line { x1: v[0], y1: v[1], x2: v[2], y2: v[3], c: rgba(&v[4..]), thick: thick.clamp(0.0, 256.0) });
            Ok(())
        });
        done(l, r)
    }
}

pub(super) unsafe extern "C-unwind" fn h_draw_text(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let Some(text) = text_at(l, 3) else { return fail(l, "draw_text: bad argument #3 (string expected)") };
        let r = floats::<2>(l, 1, "draw_text").and_then(|xy| {
            let c = floats::<4>(l, 4, "draw_text")?;
            if in_frame()
                && let Some(font) = font_for(opt_id(l, 8))
            {
                let text = String::from_utf8_lossy(&text[..text.len().min(4096)]).into_owned();
                push_op(Op::Text { x: xy[0], y: xy[1], text, font, c: rgba(&c) });
            }
            Ok(())
        });
        done(l, r)
    }
}

/// `draw_text_px(x, y, text, size, r, g, b, a, weight, align)`.
pub(super) unsafe extern "C-unwind" fn h_draw_text_px(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let Some(text) = text_at(l, 3) else { return fail(l, "draw_text_px: bad argument #3 (string expected)") };
        let xy = match floats::<2>(l, 1, "draw_text_px") {
            Ok(v) => v,
            Err(e) => return fail(l, &e),
        };
        let v = match floats::<5>(l, 4, "draw_text_px") {
            Ok(v) => v,
            Err(e) => return fail(l, &e),
        };
        let weight = opt_id(l, 9).unwrap_or(0).min(2);
        let align = opt_id(l, 10).unwrap_or(0).min(2);
        let size = v[0];
        let drawn = in_frame() && size > 0.0 && size <= 256.0 && {
            match face(weight, size.round().max(1.0) as u32) {
                Some(font) => {
                    let text = String::from_utf8_lossy(&text[..text.len().min(4096)]).into_owned();
                    let w = font.0.measure(&text).0;
                    let x = xy[0] - match align {
                        1 => w / 2.0,
                        2 => w,
                        _ => 0.0,
                    };
                    push_op(Op::Text { x, y: xy[1], text, font, c: rgba(&v[1..]) });
                    true
                }
                None => false,
            }
        };
        lua_pushboolean(l, 1);
        lua_pushboolean(l, c_int::from(drawn));
    }
    2
}

unsafe fn push_size(l: *mut lua_State, (w, h): (f32, f32)) -> c_int {
    // SAFETY: the caller's state.
    unsafe {
        lua_pushboolean(l, 1);
        lua_pushnumber(l, f64::from(w));
        lua_pushnumber(l, f64::from(h));
    }
    3
}

pub(super) unsafe extern "C-unwind" fn h_measure_text(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let Some(text) = text_at(l, 1) else { return fail(l, "measure_text: bad argument #1 (string expected)") };
        let size = font_for(opt_id(l, 2)).map_or((0.0, 0.0), |f| f.0.measure(&String::from_utf8_lossy(&text)));
        push_size(l, size)
    }
}

pub(super) unsafe extern "C-unwind" fn h_measure_text_px(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let Some(text) = text_at(l, 1) else { return fail(l, "measure_text_px: bad argument #1 (string expected)") };
        let size = number_at(l, 2).filter(|v| v.is_finite() && *v > 0.0 && *v <= 256.0);
        let weight = opt_id(l, 3).unwrap_or(0).min(2);
        let m = size
            .and_then(|s| face(weight, s.round().max(1.0) as u32))
            .map_or((0.0, 0.0), |f| f.0.measure(&String::from_utf8_lossy(&text)));
        push_size(l, m)
    }
}

pub(super) unsafe extern "C-unwind" fn h_load_font(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        lua_pushboolean(l, 1);
        let size = number_at(l, 2).filter(|v| v.is_finite() && (6.0..=128.0).contains(v));
        let dir = s.lib.parent().map(Path::to_path_buf).unwrap_or_default();
        let handle = match (text_at(l, 1), size) {
            (Some(p), Some(px)) => font_file(&dir, &p).and_then(|f| load_font_file(&f, px.round() as u32)),
            _ => None,
        };
        match handle {
            Some(h) => lua_pushnumber(l, f64::from(h)),
            None => lua_pushnil(l),
        }
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_push_font(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let id = opt_id(l, 1).filter(|&i| font(i).is_some());
        let ok = match id {
            Some(i) => FRAME.with(|f| match f.borrow_mut().as_mut() {
                Some(frame) if frame.fonts.len() < 32 => {
                    frame.fonts.push(i);
                    true
                }
                _ => false,
            }),
            None => false,
        };
        lua_pushboolean(l, 1);
        lua_pushboolean(l, c_int::from(ok));
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_pop_font(l: *mut lua_State) -> c_int {
    FRAME.with(|f| {
        if let Some(frame) = f.borrow_mut().as_mut() {
            frame.fonts.pop();
        }
    });
    // SAFETY: the script's state.
    unsafe { lua_pushboolean(l, 1) };
    1
}

pub(super) unsafe extern "C-unwind" fn h_viewport(l: *mut lua_State) -> c_int {
    let (w, h) = moddraw::output_size();
    // SAFETY: the script's state.
    unsafe { push_size(l, (w as f32, h as f32)) }
}

pub(super) unsafe extern "C-unwind" fn h_push_clip(l: *mut lua_State) -> c_int {
    // SAFETY: the script's state.
    unsafe {
        let r = floats::<4>(l, 1, "push_clip_rect").map(|v| {
            FRAME.with(|f| {
                if let Some(frame) = f.borrow_mut().as_mut()
                    && frame.clips.len() < 64
                {
                    let mut c = [v[0], v[1], v[2].max(0.0), v[3].max(0.0)];
                    if let Some(p) = frame.clips.last() {
                        let (x0, y0) = (c[0].max(p[0]), c[1].max(p[1]));
                        let (x1, y1) = ((c[0] + c[2]).min(p[0] + p[2]), (c[1] + c[3]).min(p[1] + p[3]));
                        c = [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)];
                    }
                    frame.clips.push(c);
                    frame.ops.push(Op::Clip(Some(c)));
                }
            });
        });
        done(l, r)
    }
}

pub(super) unsafe extern "C-unwind" fn h_pop_clip(l: *mut lua_State) -> c_int {
    FRAME.with(|f| {
        if let Some(frame) = f.borrow_mut().as_mut()
            && frame.clips.pop().is_some()
        {
            let top = frame.clips.last().copied();
            frame.ops.push(Op::Clip(top));
        }
    });
    // SAFETY: the script's state.
    unsafe { lua_pushboolean(l, 1) };
    1
}

pub(super) unsafe extern "C-unwind" fn h_draw_image(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    // SAFETY: the script's state.
    unsafe {
        let Some(path) = text_at(l, 1) else { return fail(l, "draw_image: bad argument #1 (string expected)") };
        let v = match floats::<8>(l, 2, "draw_image") {
            Ok(v) => v,
            Err(e) => return fail(l, &e),
        };
        let dir = s.lib.parent().map(Path::to_path_buf).unwrap_or_default();
        let img = if in_frame() { script_file(&dir, &path, &["png", "jpg", "jpeg", "bmp", "gif"]).and_then(|f| image(&f)) } else { None };
        let drawn = img.is_some();
        if let Some(image) = img {
            push_op(Op::Image { x: v[0], y: v[1], w: v[2], h: v[3], image, c: rgba(&v[4..]), uv: [0.0, 0.0, 1.0, 1.0] });
        }
        lua_pushboolean(l, 1);
        lua_pushboolean(l, c_int::from(drawn));
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_canvas_create(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    let owner = std::ptr::from_mut(s) as usize;
    // SAFETY: the script's state.
    unsafe {
        lua_pushboolean(l, 1);
        let w = opt_id(l, 1).filter(|v| (1..=1024).contains(v));
        let h = opt_id(l, 2).filter(|v| (1..=1024).contains(v));
        let mut c = CANVASES.lock().unwrap_or_else(PoisonError::into_inner);
        match (w, h) {
            (Some(w), Some(h)) if c.len() < 16 => {
                let id = NEXT_CANVAS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                c.push((id, owner, w, h, None));
                lua_pushnumber(l, f64::from(id));
            }
            _ => lua_pushnil(l),
        }
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_canvas_update(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    let owner = std::ptr::from_mut(s) as usize;
    // SAFETY: the script's state; the buffer is read while it is on the stack.
    unsafe {
        let id = opt_id(l, 1);
        let ok = lua_type(l, 2) == LUA_TBUFFER && {
            let mut len = 0;
            let p = lua_tobuffer(l, 2, &mut len).cast::<u8>();
            let bytes = if p.is_null() { &[][..] } else { std::slice::from_raw_parts(p, len) };
            let mut c = CANVASES.lock().unwrap_or_else(PoisonError::into_inner);
            match c.iter_mut().find(|e| Some(e.0) == id && e.1 == owner) {
                Some(e) => {
                    let stride = opt_id(l, 3).map_or(e.2 as usize * 4, |v| v as usize);
                    match Image::from_rgba(e.2, e.3, bytes, stride) {
                        Some(img) => {
                            e.4 = Some(Shared(Arc::new(img)));
                            true
                        }
                        None => false,
                    }
                }
                None => false,
            }
        };
        lua_pushboolean(l, 1);
        lua_pushboolean(l, c_int::from(ok));
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_canvas_draw(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    let owner = std::ptr::from_mut(s) as usize;
    // SAFETY: the script's state.
    unsafe {
        let id = opt_id(l, 1);
        let v = match floats::<4>(l, 2, "canvas_draw") {
            Ok(v) => v,
            Err(e) => return fail(l, &e),
        };
        let mut tint = [1f32; 4];
        for (k, t) in tint.iter_mut().enumerate() {
            match opt_float(l, 6 + k as c_int, 1.0, "canvas_draw") {
                Ok(x) => *t = x.clamp(0.0, 1.0),
                Err(e) => return fail(l, &e),
            }
        }
        let img = CANVASES.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|e| Some(e.0) == id && e.1 == owner).and_then(|e| e.4.clone());
        let drawn = in_frame() && img.is_some();
        if let (true, Some(image)) = (drawn, img) {
            push_op(Op::Image { x: v[0], y: v[1], w: v[2], h: v[3], image, c: tint, uv: [0.0, 0.0, 1.0, 1.0] });
        }
        lua_pushboolean(l, 1);
        lua_pushboolean(l, c_int::from(drawn));
    }
    2
}

pub(super) unsafe extern "C-unwind" fn h_canvas_destroy(l: *mut lua_State) -> c_int {
    let Some(s) = current() else { return 0 };
    let owner = std::ptr::from_mut(s) as usize;
    // SAFETY: the script's state.
    unsafe {
        let id = opt_id(l, 1);
        let mut c = CANVASES.lock().unwrap_or_else(PoisonError::into_inner);
        let before = c.len();
        c.retain(|e| !(Some(e.0) == id && e.1 == owner));
        let gone = c.len() != before;
        lua_pushboolean(l, 1);
        lua_pushboolean(l, c_int::from(gone));
    }
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_files_stay_under_the_scripts_folder() {
        let dir = Path::new("C:\\mods\\scripts");
        assert_eq!(script_file(dir, b"media/a.png", &["png"]), Some(dir.join("media/a.png")));
        assert!(script_file(dir, b"../x.png", &["png"]).is_none());
        assert!(script_file(dir, b"C:/x.png", &["png"]).is_none());
        assert!(script_file(dir, b"/x.png", &["png"]).is_none());
        assert!(script_file(dir, b"a.exe", &["png"]).is_none());
        assert!(font_file(dir, b"C:/Windows/System32/x.ttf").is_none());
    }

    #[test]
    fn hud_callbacks_collect_their_drawing_and_close_their_clips() {
        let mut ops = Vec::new();
        collect(&mut ops, || {
            push_op(Op::Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0, c: [1.0; 4], round: 0.0 });
            FRAME.with(|f| f.borrow_mut().as_mut().unwrap().clips.push([0.0; 4]));
        });
        assert_eq!(ops.len(), 2);
        assert_eq!(ops[1], Op::Clip(None));
        push_op(Op::Clip(None));
        assert_eq!(ops.len(), 2, "outside a callback nothing is drawn");
    }
}
