//! [nvfix] VISE's own natives, which plugins call by name (`VISE::_SHOW_OBJECTIVE` and the like)
//! and which the title does not have: the runner answers them as VISE 1.2.1 does (MIT, letilav0),
//! after its `core/src/objective_text.cpp`, `interaction_text.cpp`, `model_outfits.cpp` and
//! `story_flow.cpp`. The title's functions they call are found by the bytes VISE's
//! `profiles/1.0.2.1.json` gives (`hooks.objective_text`, `.interaction_text`, `.model_outfits`),
//! each step checked as VISE's locator checks it, and only called inside a tick of ours on the
//! title's script thread ([`super::in_tick`]).
//!
//! The tracked spawns (`VISE::_CREATE_PED_TRACKED` and the like, with VISE's script task tokens
//! and task pins), the untracked `VISE::_CREATE_OBJECT` and entity pool snapshots are in [`spawn`];
//! the money natives (`VISE::_ADD_CASH` and the bank's) are in [`cash`].

mod cash;
mod spawn;

pub use spawn::{rich_recent, tick_here};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

/// `VISE::_SHOW_OBJECTIVE` (text, ms -> id).
pub const SHOW_OBJECTIVE: u64 = 0x5649_5345_4F42_4A31;
/// `VISE::_CLEAR_OBJECTIVE` (id -> cleared).
pub const CLEAR_OBJECTIVE: u64 = 0x5649_5345_4F42_4A30;
/// `VISE::_SET_INTERACTION_PROMPT_TEXT` (interaction, text).
pub const INTERACTION_TEXT: u64 = 0x5649_5345_4950_5431;
/// `VISE::_REQUEST_MODEL_OUTFIT` (model, outfit -> request).
pub const MODEL_OUTFIT: u64 = 0x5649_5345_4D4F_5231;
/// `VISE::_IS_MISSION_ACTIVE` (-> bool).
pub const MISSION_ACTIVE: u64 = 0x5649_5345_5354_4F02;

/// `VISE::_TEXT_SET` (text hash, words -> set): the title's text lookup answers `words` for the
/// hash (VISE `native_items.cpp` `text_set_native`), through the runner's [`crate::labels`].
pub const TEXT_SET: u64 = 0x5649_5345_5458_5354;

/// `VISE::_SET_TEXT_LABEL` (label hash, words -> set): as [`TEXT_SET`] (VISE `text_labels.hpp`).
pub const SET_TEXT_LABEL: u64 = 0x5649_5345_5458_4C31;
/// `VISE::_CLEAR_TEXT_LABEL` (label hash -> had words): the title's own words again.
pub const CLEAR_TEXT_LABEL: u64 = 0x5649_5345_5458_4C30;

/// The names plugins resolve, and their hashes (VISE's).
pub const NATIVES: [(&str, u64); 8] = [
    ("VISE::_TEXT_SET", TEXT_SET),
    ("VISE::_SET_TEXT_LABEL", SET_TEXT_LABEL),
    ("VISE::_CLEAR_TEXT_LABEL", CLEAR_TEXT_LABEL),
    ("VISE::_SHOW_OBJECTIVE", SHOW_OBJECTIVE),
    ("VISE::_CLEAR_OBJECTIVE", CLEAR_OBJECTIVE),
    ("VISE::_SET_INTERACTION_PROMPT_TEXT", INTERACTION_TEXT),
    ("VISE::_REQUEST_MODEL_OUTFIT", MODEL_OUTFIT),
    ("VISE::_IS_MISSION_ACTIVE", MISSION_ACTIVE),
];

/// A native of these by its name, as plugins write it.
pub fn hash_of(name: &str) -> Option<u64> {
    NATIVES.iter().chain(&spawn::NATIVES).chain(&cash::NATIVES).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|n| n.1)
}

/// The name of one of these, by its hash.
pub fn name_of(hash: u64) -> Option<&'static str> {
    NATIVES.iter().chain(&spawn::NATIVES).chain(&cash::NATIVES).find(|n| n.1 == hash).map(|n| n.0)
}

/// Whether `hash` is one of these.
pub fn known(hash: u64) -> bool {
    NATIVES.iter().chain(&spawn::NATIVES).chain(&cash::NATIVES).any(|n| n.1 == hash)
}

/// Why a call was not answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The arguments are not what the native takes.
    InvalidArg,
    /// Not now: outside a tick, the title's functions not found (yet), or turned off.
    Unavailable,
}

// --- Where the title's functions are -----------------------------------------------------------

/// The title's objective text (the mission objective line), VISE's `ObjectiveTextGame`.
#[derive(Debug, Clone, Copy)]
struct Objective {
    native_lock: usize,
    lock: usize,
    unlock: usize,
    manager: usize,
    set_text: usize,
    print: usize,
    clear: usize,
}

/// An interaction's prompt words, VISE's `InteractionTextGame`.
#[derive(Debug, Clone, Copy)]
struct Prompt {
    native_lock: usize,
    lock: usize,
    unlock: usize,
    set_text: usize,
}

/// A ped model's own outfits, VISE's `ModelOutfitsGame`.
#[derive(Debug, Clone, Copy)]
struct Outfits {
    outfits: usize,
    outfit_id: usize,
    request: usize,
}

#[derive(Debug, Default)]
struct Game {
    objective: Option<Objective>,
    prompt: Option<Prompt>,
    outfits: Option<Outfits>,
    /// The byte the title sets while a story mission runs.
    mission_flag: Option<usize>,
    /// The title's prompt manager words, for the game UI table's prompts.
    hud_prompt: Option<HudPrompt>,
}

static GAME: OnceLock<Game> = OnceLock::new();

/// The title's code: its base and executable sections (rva, length).
struct Code {
    base: usize,
    sections: Vec<(usize, usize)>,
}

impl Code {
    fn bytes(&self, rva: usize, len: usize) -> Option<&[u8]> {
        self.sections.iter().find(|(s, n)| rva >= *s && rva + len <= s + n)?;
        // SAFETY: inside an executable section of the mapped image.
        Some(unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) })
    }

    fn matches(&self, rva: usize, pattern: &[Option<u8>]) -> bool {
        self.bytes(rva, pattern.len())
            .is_some_and(|b| pattern.iter().zip(b).all(|(p, b)| p.is_none_or(|p| p == *b)))
    }

    /// Every place matching `pattern`, as rvas.
    fn scan(&self, pattern: &str) -> Vec<usize> {
        let p = super::parse_pattern(pattern);
        let Some(first) = p.first().copied().flatten() else { return Vec::new() };
        let mut found = Vec::new();
        for &(rva, len) in &self.sections {
            // SAFETY: an executable section of the mapped image.
            let hay = unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) };
            let mut i = 0;
            while i + p.len() <= hay.len() {
                if hay[i] == first && p.iter().enumerate().all(|(k, b)| b.is_none_or(|b| hay[i + k] == b)) {
                    found.push(rva + i);
                }
                i += 1;
            }
        }
        found
    }

    /// The target of the rel32 at `rva + at` (a call, jump or rip-relative operand ending there).
    fn rel(&self, rva: usize, at: usize) -> Option<usize> {
        let b = self.bytes(rva + at, 4)?;
        let d = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        (rva + at + 4).checked_add_signed(d as isize)
    }

    /// VISE's `scan` step: the one place matching `pattern` whose rel32s at the `refs` offsets
    /// point at the rvas given.
    fn find(&self, pattern: &str, refs: &[(usize, usize)]) -> Option<usize> {
        let hits: Vec<usize> =
            self.scan(pattern).into_iter().filter(|&c| refs.iter().all(|&(at, to)| self.rel(c, at) == Some(to))).collect();
        (hits.len() == 1).then(|| hits[0])
    }

    /// VISE's `from` step: the target of the rel32 at `from + at`, checked against `expect`.
    fn follow(&self, from: usize, at: usize, expect: Option<&str>) -> Option<usize> {
        let to = self.rel(from, at)?;
        match expect {
            Some(e) => self.matches(to, &super::parse_pattern(e)).then_some(to),
            None => Some(to),
        }
    }
}

const LOCK_EXPECT: &str = "41 57 41 56 56 57 55 53 48 83 EC 28 8B 69 1C 48";
const UNLOCK_EXPECT: &str = "48 8B 01 FF 49 10 75 ?? 49 B8 00 00 00 00 FF FF";

fn objective(c: &Code) -> Option<Objective> {
    let set_hash = c.find("48 8B 06 48 B9 1E 2E 4A F3 5A 27 8C BB 48 89 08 E9 ?? ?? ?? ??", &[])?;
    let set_body = c.follow(set_hash, 0x11, Some("48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B 06 48 8B 08 48 8B 05 ?? ?? ?? ?? 48 8D 90 FF FF 1F 00 48 39 C8 48 89 4C 24 28 0F 96 C0 48 39 CA 0F 93 C2 20 C2 80 FA 01 75 32 48 8D 44 24 28 48 2B 05 ?? ?? ?? ?? 0F 92 C2 48 3D 00 00 00 01 41 0F 93 C0 41 08 D0 75 14 48 8B 0D ?? ?? ?? ?? 48 C1 E8 09 C6 04 01 01 48 8B 4C 24 28 E8 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 90 48 83 C4 30 5E C3"))?;
    let native_lock = c.rel(set_body, 0x03)?;
    let lock = c.follow(set_body, 0x08, Some(LOCK_EXPECT))?;
    let unlock = c.follow(set_body, 0x77, Some(UNLOCK_EXPECT))?;
    let set_wrapper = c.follow(set_body, 0x6B, Some("56 48 83 EC 20 E8 ?? ?? ?? ?? 48 89 C6 E8 ?? ?? ?? ?? 48 89 C1 48 89 F2 48 83 C4 20 5E E9"))?;
    let manager = c.follow(set_wrapper, 0x0E, Some("48 8B 05 ?? ?? ?? ?? C3"))?;
    let set_text = c.follow(set_wrapper, 0x1E, Some("56 57 48 83 EC 28 48 8D 44 24 20 48 8D B9 30 01 00 00 48 89 CE 41 B8 00 02 00 00 48 89 10 48 89 F9 48 89 C2 E8 ?? ?? ?? ?? 48 89 F9 E8 ?? ?? ?? ?? 48 8B 0D ?? ?? ?? ?? 48 89 FA E8 ?? ?? ?? ?? 80 BE 35 05 00 00 01 75 ?? 48 89 F1 BA 4C 1D 00 00 48 83 C4 28 5F 5E E9"))?;
    let print = c.follow(set_text, 0x58, Some("56 57 48 83 EC 28 48 89 CE 8A 89 30 01 00 00 89 D7 E8 ?? ?? ?? ?? 84 C0 74 ?? 89 BE 30 05 00 00 80 BE 35 05 00 00 00 74 ?? 48 83 C4 28 5F 5E C3"))?;
    let clear_handler = c.find(
        "56 48 83 EC 20 83 79 10 00 78 ?? 48 8D 35 ?? ?? ?? ?? 48 89 F1 E8 ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 89 F1 48 83 C4 20 5E E9 ?? ?? ?? ?? 48 8B 01 48 B9 E8 2B 0F 20 07 BE 84 D8 48 89 08 EB",
        &[(0x0E, native_lock), (0x16, lock)],
    )?;
    let clear_wrapper = c.follow(clear_handler, 0x1B, Some("48 83 EC 28 E8 ?? ?? ?? ?? 48 89 C1 48 83 C4 28 E9"))?;
    let clear = c.follow(clear_wrapper, 0x11, Some("56 48 83 EC 20 80 B9 30 01 00 00 00 74 ?? 48 8D 81 30 01 00 00 48 89 CE 48 89 C1 C6 00 00 E8 ?? ?? ?? ?? 48 89 F1 48 83 C4 20 5E E9"))?;
    let b = c.base;
    Some(Objective {
        native_lock: b + native_lock,
        lock: b + lock,
        unlock: b + unlock,
        manager: b + manager,
        set_text: b + set_text,
        print: b + print,
        clear: b + clear,
    })
}

fn prompt(c: &Code) -> Option<Prompt> {
    let set_text = c.find("41 56 56 57 53 48 83 EC 38 48 89 D3 E8 ?? ?? ?? ?? 48 85 DB 0F 84 ?? ?? ?? ?? 48 89 C6 48 85 C0 0F 84 ?? ?? ?? ??", &[])?;
    let imp = c.find("56 48 83 EC 20 89 CE 48 89 D1 E8 ?? ?? ?? ?? 89 F1 48 89 C2 48 83 C4 20 5E E9 ?? ?? ?? ??", &[(0x1A, set_text)])?;
    let handler = c.find(
        "56 48 83 EC 30 83 79 10 00 48 89 CE 0F 88 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B 06 48 8B 0D ?? ?? ?? ?? 48 8B 50 08",
        &[(0x88, imp)],
    )?;
    let native_lock = c.rel(handler, 0x15)?;
    let lock = c.follow(handler, 0x1A, Some(LOCK_EXPECT))?;
    let unlock = c.follow(handler, 0x94, Some(UNLOCK_EXPECT))?;
    let b = c.base;
    Some(Prompt { native_lock: b + native_lock, lock: b + lock, unlock: b + unlock, set_text: b + set_text })
}

fn outfits(c: &Code) -> Option<Outfits> {
    let from_model = c.find("41 57 41 56 56 57 53 48 83 EC 40 44 89 CE 4C 89 C7 89 D3 49 89 CE E8 ?? ?? ?? ?? 48 85 C0 74 ?? 8B 48 04 48 85 C9 74 ?? 48 8B 40 08 48 C1 E1 05 31 D2 39 1C 10 74 ?? 48 83 C2 20 48 39 D1 75 ?? 89 F1 48 83 C4 40 5B 5F 5E 41 5E 41 5F E9 ?? ?? ?? ?? 4C 8D 7C 24 34 4C 89 F2 41 89 D8 4C 89 F9 E8 ?? ?? ?? ?? 41 8B 57 08 49 8B 07 48 8D 4C 24 28 41 89 F0 89 51 08 48 89 FA 48 89 01 E8 ?? ?? ?? ??", &[])?;
    let outfits = c.follow(from_model, 0x17, Some("56 57 53 48 83 EC 20 48 8B 3D ?? ?? ?? ?? 48 85 FF 0F 94 C0 48 85 C9 0F 94 C2 08 C2"))?;
    let outfit_id = c.follow(from_model, 0x61, Some("56 48 83 EC 20 48 89 CE 48 B8 00 00 00 00 00 00 03 FF 44 89 01 48 89 41 04 45 85 C0 74 ??"))?;
    let task = c.follow(from_model, 0x7E, Some("41 57 41 56 41 55 41 54 56 57 53 48 81 EC 10 01 00 00"))?;
    let request = c.follow(task, 0x158, Some("56 57 48 83 EC 78 4C 89 C8 4C 8B 8C 24 B8 00 00 00 48 89 CF 48 8B 8C 24 B0 00 00 00 48 89 D6"))?;
    let b = c.base;
    Some(Outfits { outfits: b + outfits, outfit_id: b + outfit_id, request: b + request })
}

/// VISE's `story_flow_layout`: the mission flag's setter in 1.0.2.1, `cmp [flag], cl; je; mov [flag], cl; ret`.
const MISSION_SETTER: usize = 0x03E9_5DE0;

fn mission_flag(c: &Code) -> Option<usize> {
    let b = c.bytes(MISSION_SETTER, 15)?;
    let shape = b[0] == 0x38 && b[1] == 0x0D && b[6] == 0x74 && b[7] == 0x06 && b[8] == 0x88 && b[9] == 0x0D && b[14] == 0xC3;
    let flag = c.rel(MISSION_SETTER, 2)?;
    (shape && Some(flag) == c.rel(MISSION_SETTER, 10)).then(|| c.base + flag)
}

/// Finds the title's functions in the image at `base`, on a thread of its own (a few scans of
/// the code); the natives are unavailable until it is done.
///
/// # Safety
/// `base` is the mapped title image, its headers and code readable for the rest of the run.
pub unsafe fn locate(base: usize) {
    // SAFETY: the image's headers, by the caller.
    let sections = unsafe { super::code_sections(base) };
    // SAFETY: as above.
    let (size, _) = unsafe { super::image_identity(base) };
    let code = Code { base, sections };
    let _ = std::thread::Builder::new().name("larp: vise natives".into()).spawn(move || {
        let game = Game { objective: objective(&code), prompt: prompt(&code), outfits: outfits(&code), mission_flag: mission_flag(&code), hud_prompt: hud_prompt(&code) };
        tracing::info!(
            objective = game.objective.is_some(),
            prompt = game.prompt.is_some(),
            outfits = game.outfits.is_some(),
            mission = game.mission_flag.is_some(),
            hud_prompt = game.hud_prompt.is_some(),
            "script: VISE's own natives found in the title (false: that one is refused)"
        );
        let _ = GAME.set(game);
        spawn::locate(&code, size);
        cash::locate(&code, size);
        if let Some(rva) = code.find(GET_WORDS, &[]) {
            GET_WORDS_AT.store(base + rva, Ordering::Relaxed);
        }
    });
}

// --- The natives -------------------------------------------------------------------------------

/// The title's "words of a plain text entry" method (VISE's `hooks.text_labels` `get_words`): a
/// text entry whose second method is this one holds its words at +8.
const GET_WORDS: &str = "48 8B 41 08 C5 F8 57 C0 49 89 40 18 C4 C1 78 11 00 66 41 C7 40 10 00 00 48 83 79 08 00 0F 95 C0 C3";
static GET_WORDS_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The words of a text entry the title's lookup returned, where it is a plain one (its second
/// method [`GET_WORDS`]); `None` for another kind or before the title is searched.
///
/// # Safety
/// `entry` is null or an entry the title's text lookup just returned.
pub unsafe fn words_of(entry: *const usize) -> Option<&'static std::ffi::CStr> {
    let get = GET_WORDS_AT.load(Ordering::Relaxed);
    if get == 0 || entry.is_null() {
        return None;
    }
    // SAFETY: a title text entry: its vtable, then (plain ones) its words.
    unsafe {
        let vtable = entry.read() as *const usize;
        if vtable.is_null() || vtable.add(1).read() != get {
            return None;
        }
        let words = entry.add(1).read() as *const std::ffi::c_char;
        (!words.is_null()).then(|| std::ffi::CStr::from_ptr(words))
    }
}

/// Set after a call found the title not as expected: these natives are refused from then on.
static OFF: AtomicBool = AtomicBool::new(false);

/// Answers VISE native `hash` with `args`: its four result words. `None` for a native not of these.
pub fn call(hash: u64, args: &[u64]) -> Option<Result<[u64; 4], Refused>> {
    if !known(hash) {
        return None;
    }
    if let Some(r) = spawn::call(hash, args) {
        return Some(r);
    }
    if let Some(r) = cash::call(hash, args) {
        return Some(r);
    }
    if hash == TEXT_SET || hash == SET_TEXT_LABEL {
        return Some(text_set(args));
    }
    if hash == CLEAR_TEXT_LABEL {
        if args.len() != 1 || args[0] as u32 == 0 {
            return Some(Err(Refused::InvalidArg));
        }
        return Some(Ok([crate::labels::clear(args[0] as u32) as u64, 0, 0, 0]));
    }
    let Some(game) = GAME.get() else { return Some(Err(Refused::Unavailable)) };
    if OFF.load(Ordering::Relaxed) {
        return Some(Err(Refused::Unavailable));
    }
    Some(match hash {
        MISSION_ACTIVE => mission_active(game, args),
        _ if !super::in_tick() => Err(Refused::Unavailable),
        SHOW_OBJECTIVE => game.objective.ok_or(Refused::Unavailable).and_then(|o| show_objective(&o, args)),
        CLEAR_OBJECTIVE => game.objective.ok_or(Refused::Unavailable).and_then(|o| clear_objective(&o, args)),
        INTERACTION_TEXT => game.prompt.ok_or(Refused::Unavailable).and_then(|p| interaction_text(&p, args)),
        MODEL_OUTFIT => game.outfits.ok_or(Refused::Unavailable).and_then(|o| model_outfit(&o, args)),
        _ => Err(Refused::Unavailable),
    })
}

/// `VISE::_TEXT_SET`: 1 to 255 bytes, NUL-terminated, no control characters (VISE `read_words_arg`).
fn text_set(args: &[u64]) -> Result<[u64; 4], Refused> {
    if args.len() != 2 || args[0] as u32 == 0 {
        return Err(Refused::InvalidArg);
    }
    let mut words = read_text(args[1], 255).ok_or(Refused::InvalidArg)?;
    words.pop();
    if words.is_empty() || words.iter().any(|&b| b < 0x20 || b == 0x7F) {
        return Err(Refused::InvalidArg);
    }
    let text = String::from_utf8_lossy(&words).into_owned();
    let set = crate::labels::set(args[0] as u32, &text);
    tracing::info!(hash = format_args!("{:08X}", args[0] as u32), text = %text, set, "script: VISE::_TEXT_SET");
    Ok([set as u64, 0, 0, 0])
}

fn mission_active(game: &Game, args: &[u64]) -> Result<[u64; 4], Refused> {
    if !args.is_empty() {
        return Err(Refused::InvalidArg);
    }
    let flag = game.mission_flag.ok_or(Refused::Unavailable)?;
    // SAFETY: a byte of the title's data, by the setter's checked bytes.
    let on = unsafe { (flag as *const u8).read_volatile() } != 0;
    Ok([on as u64, 0, 0, 0])
}

/// The NUL-terminated text at `at` of at most `max` bytes (NUL not counted), with its NUL.
fn read_text(at: u64, max: usize) -> Option<Vec<u8>> {
    if at < 0x10000 {
        return None;
    }
    let mut out = Vec::with_capacity(64);
    for i in 0..=max {
        // SAFETY: the plugin's text, NUL-terminated as VISE's natives require.
        let b = unsafe { ((at as usize + i) as *const u8).read() };
        out.push(b);
        if b == 0 {
            return Some(out);
        }
    }
    None
}

/// Calls the title's `lock` on `native_lock`, then `f`, then `unlock`.
fn locked<T>(native_lock: usize, lock: usize, unlock: usize, f: impl FnOnce() -> T) -> T {
    // SAFETY: the title's lock functions, found by their checked bytes, on its script thread.
    unsafe {
        let lock: extern "C" fn(usize) = std::mem::transmute(lock);
        let unlock: extern "C" fn(usize) = std::mem::transmute(unlock);
        lock(native_lock);
        let r = f();
        unlock(native_lock);
        r
    }
}

/// Objective words: printable ASCII as VISE takes them (no control characters), at most 255.
fn objective_words(at: u64) -> Option<Vec<u8>> {
    let words = read_text(at, 255)?;
    let body = &words[..words.len() - 1];
    (!body.is_empty() && body.iter().all(|&c| c >= 0x20 && c != 0x7F)).then_some(words)
}

/// The text slot of the objective manager (`+0x130`, 0x200 bytes) holds `words` (C strings).
fn slot_holds(manager: usize, words: &[u8]) -> bool {
    const SLOT: usize = 0x130;
    const SIZE: usize = 0x200;
    for i in 0..SIZE {
        // SAFETY: the title's objective manager, its text slot.
        let s = unsafe { ((manager + SLOT + i) as *const u8).read() };
        let w = words.get(i).copied().unwrap_or(0);
        if s != w {
            return false;
        }
        if s == 0 {
            return true;
        }
    }
    true
}

/// The objective this runner showed last: its id and words (VISE's `shown`, `words`).
struct Shown {
    id: u32,
    last_id: u32,
    words: Vec<u8>,
}

fn shown() -> &'static Mutex<Shown> {
    static S: OnceLock<Mutex<Shown>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shown { id: 0, last_id: 0, words: Vec::new() }))
}

fn show_objective(o: &Objective, args: &[u64]) -> Result<[u64; 4], Refused> {
    if args.len() != 2 {
        return Err(Refused::InvalidArg);
    }
    let words = objective_words(args[0]).ok_or(Refused::InvalidArg)?;
    let ms = args[1] as u32 as i32;
    if !(0..=60_000).contains(&ms) {
        return Err(Refused::InvalidArg);
    }
    let mut s = shown().lock().unwrap_or_else(PoisonError::into_inner);
    let ours = (s.id != 0).then(|| s.words.clone());
    let done = locked(o.native_lock, o.lock, o.unlock, || {
        // SAFETY: the title's objective functions, found by their checked bytes, on its script thread.
        unsafe {
            let manager: extern "C" fn() -> usize = std::mem::transmute(o.manager);
            let m = manager();
            // Only over an empty line or our own: the title's own objective stays.
            if m == 0 || !(slot_holds(m, b"\0") || ours.as_deref().is_some_and(|w| slot_holds(m, w))) {
                return false;
            }
            let set_text: extern "C" fn(usize, *const u8) = std::mem::transmute(o.set_text);
            let print: extern "C" fn(usize, i32) = std::mem::transmute(o.print);
            set_text(m, words.as_ptr());
            print(m, ms);
            true
        }
    });
    if !done {
        s.id = 0;
        return Ok([0; 4]);
    }
    s.words = words;
    s.last_id = if s.last_id == u32::MAX { 1 } else { s.last_id + 1 };
    s.id = s.last_id;
    Ok([u64::from(s.id), 0, 0, 0])
}

fn clear_objective(o: &Objective, args: &[u64]) -> Result<[u64; 4], Refused> {
    if args.len() != 1 {
        return Err(Refused::InvalidArg);
    }
    let mut s = shown().lock().unwrap_or_else(PoisonError::into_inner);
    if args[0] == 0 || args[0] != u64::from(s.id) {
        return Ok([0; 4]);
    }
    let words = std::mem::take(&mut s.words);
    s.id = 0;
    let cleared = locked(o.native_lock, o.lock, o.unlock, || {
        // SAFETY: as in `show_objective`.
        unsafe {
            let manager: extern "C" fn() -> usize = std::mem::transmute(o.manager);
            let m = manager();
            if m == 0 || !slot_holds(m, &words) {
                return false;
            }
            let clear: extern "C" fn(usize) = std::mem::transmute(o.clear);
            clear(m);
            true
        }
    });
    Ok([cleared as u64, 0, 0, 0])
}

/// Prompt words: UTF-8 with no control character (C0, DEL, C1), at most 255 bytes.
fn prompt_words(at: u64) -> Option<Vec<u8>> {
    let words = read_text(at, 255)?;
    let text = std::str::from_utf8(&words[..words.len() - 1]).ok()?;
    (!text.chars().any(char::is_control)).then_some(words)
}

fn interaction_text(p: &Prompt, args: &[u64]) -> Result<[u64; 4], Refused> {
    if args.len() != 2 {
        return Err(Refused::InvalidArg);
    }
    let id = args[0] as u32 as i32;
    let words = prompt_words(args[1]).ok_or(Refused::InvalidArg)?;
    locked(p.native_lock, p.lock, p.unlock, || {
        // SAFETY: the title's prompt text function, found by its checked bytes, on its script
        // thread; it ignores an id that is no live interaction.
        unsafe {
            let set_text: extern "C" fn(i32, *const u8) = std::mem::transmute(p.set_text);
            set_text(id, words.as_ptr());
        }
    });
    Ok([0; 4])
}

/// Whom the request is for, as the title's own outfit requests say (VISE `model_outfit_request_owner`).
const OUTFIT_OWNER: u8 = 6;

#[repr(C, align(32))]
struct Block([u8; 32]);

fn model_outfit(o: &Outfits, args: &[u64]) -> Result<[u64; 4], Refused> {
    if args.len() != 2 {
        return Err(Refused::InvalidArg);
    }
    let (model, outfit) = (args[0], args[1] as u32);
    if model == 0 || outfit == 0 {
        return Ok([0; 4]);
    }
    // SAFETY: the title's outfit functions, found by their checked bytes, on its script thread;
    // the model's list read as the title's own native reads it.
    let taken = unsafe {
        let outfits: extern "C" fn(u64) -> *const u8 = std::mem::transmute(o.outfits);
        let list = outfits(model);
        if list.is_null() {
            return Ok([0; 4]);
        }
        let count = (list.add(4) as *const u32).read_unaligned();
        let entries = (list.add(8) as *const *const u8).read_unaligned();
        if count == 0 || count > 4096 || entries.is_null() {
            return Ok([0; 4]);
        }
        if !(0..count as usize).any(|i| (entries.add(i * 0x20) as *const u32).read_unaligned() == outfit) {
            return Ok([0; 4]);
        }
        let mut id = Block([0; 32]);
        let outfit_id: extern "C" fn(*mut u8, u64, u32) -> *mut u8 = std::mem::transmute(o.outfit_id);
        outfit_id(id.0.as_mut_ptr(), model, outfit);
        let (context, loaded, failed) = (Block([0; 32]), Block([0; 32]), Block([0; 32]));
        let mut out = Block([0; 32]);
        let request: extern "C" fn(*mut u8, *const u8, u8, *const u8, *const u8, *const u8) = std::mem::transmute(o.request);
        request(out.0.as_mut_ptr(), id.0.as_ptr(), OUTFIT_OWNER, context.0.as_ptr(), loaded.0.as_ptr(), failed.0.as_ptr());
        // Taken: the title hands back the id itself; refused: its empty request.
        let requested = u32::from_le_bytes([out.0[0], out.0[1], out.0[2], out.0[3]]);
        (requested == outfit && out.0[..12] == id.0[..12]).then(|| out.0)
    };
    Ok(match taken {
        Some(r) => [
            u64::from_le_bytes(r[..8].try_into().unwrap_or_default()),
            u64::from(u32::from_le_bytes([r[8], r[9], r[10], r[11]])),
            0,
            0,
        ],
        None => [0; 4],
    })
}

// --- The game UI table's prompts (VISE `game_ui.cpp`: prompt_show, _pressed, _hide, _show_for, _shown) ----

/// The prompt manager's words: VISE's `prompt_symbols` and its HUD lock, at their 1.0.2.1 addresses.
#[derive(Debug, Clone, Copy)]
struct HudPrompt {
    native_lock: usize,
    lock: usize,
    unlock: usize,
    lookup: usize,
    set_text: usize,
}

const HUD_LOCK_OBJECT: usize = 0x0AAD_44E0;
const HUD_LOCK: (usize, &str) = (0x4B40, "41 57 41 56 56 57 55 53 48 83 EC 28 8B 69 1C");
const HUD_UNLOCK: (usize, &str) = (0x04D9_DAB0, "48 8B 01 FF 49 10 75 2A 49 B8 00 00 00 00 FF FF");
const PROMPT_LOOKUP: (usize, &str) = (0x029E_8D30, "56 48 83 EC 20 E8");
const PROMPT_SET_TEXT: (usize, &str) = (0x0050_8D30, "48 85 C9 74 12 4D 85 C0 75 05 E9");

fn hud_prompt(c: &Code) -> Option<HudPrompt> {
    let at = |(rva, bytes): (usize, &str)| c.matches(rva, &super::parse_pattern(bytes)).then_some(c.base + rva);
    Some(HudPrompt {
        native_lock: c.base + HUD_LOCK_OBJECT,
        lock: at(HUD_LOCK)?,
        unlock: at(HUD_UNLOCK)?,
        lookup: at(PROMPT_LOOKUP)?,
        set_text: at(PROMPT_SET_TEXT)?,
    })
}

const PROMPT_REGISTER_BEGIN: u64 = 0xA5AE_6BE6_FB06_821B;
const PROMPT_SET_CONTROL_ACTION: u64 = 0x6B5F_7DA7_4ACA_D48B;
const PROMPT_SET_TYPE: u64 = 0x6406_DC4E_0B5A_3BAF;
const PROMPT_SET_STANDARD_MODE: u64 = 0x6688_8BE4_3399_A986;
const PROMPT_END_REGISTRATION: u64 = 0x5DD5_2746_0855_D969;
const PROMPT_IS_VALID: u64 = 0x22EA_7656_CB8B_9604;
const PROMPT_IS_JUST_PRESSED: u64 = 0xE2C0_533A_D878_339E;
const PROMPT_DELETE: u64 = 0xB2EC_30A6_FF12_1772;

/// The button VISE's `prompt_show` uses: INPUT_CONTEXT_A.
pub const PROMPT_CONTEXT_A: u32 = 0x5181_713D;

/// VISE's status codes, as the game UI table returns them.
pub mod status {
    pub const OK: i32 = 0;
    pub const INVALID_ARG: i32 = 1;
    pub const NOT_SUPPORTED: i32 = 3;
    pub const NOT_FOUND: i32 = 6;
    pub const UNAVAILABLE: i32 = 7;
    pub const INTERNAL: i32 = 8;
}

/// The prompts the table made (VISE tracks them so a plugin can only press or hide its own).
fn prompts() -> &'static Mutex<Vec<u32>> {
    static P: OnceLock<Mutex<Vec<u32>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Vec::new()))
}

/// The prompt words, ready to call: `NOT_SUPPORTED` when not found in the title, `UNAVAILABLE` outside a tick.
fn hud() -> Result<HudPrompt, i32> {
    let p = GAME.get().and_then(|g| g.hud_prompt).ok_or(status::NOT_SUPPORTED)?;
    if OFF.load(Ordering::Relaxed) || !super::in_tick() {
        return Err(status::UNAVAILABLE);
    }
    Ok(p)
}

fn native(hash: u64, args: &[u64]) -> Result<[u64; 4], i32> {
    super::call(hash, args).ok_or(status::INTERNAL)
}

/// `prompt_show` (`action` [`PROMPT_CONTEXT_A`]) and `prompt_show_for`: a prompt-manager prompt with
/// `text`, the way VISE's `prompt_create_impl` makes one. Its handle.
pub fn prompt_show(text: *const u8, action: u32) -> Result<u32, i32> {
    if text.is_null() || action == 0 {
        return Err(status::INVALID_ARG);
    }
    let words = prompt_words(text as u64).filter(|w| w.len() > 1).ok_or(status::INVALID_ARG)?;
    let h = hud()?;
    let handle = native(PROMPT_REGISTER_BEGIN, &[])?[0] as u32 as i32;
    if handle == 0 {
        return Err(status::INTERNAL);
    }
    let id = u64::from(handle as u32);
    let fail = |s: i32| {
        let _ = native(PROMPT_DELETE, &[id]);
        Err(s)
    };
    // Types 7 and 17: what the title's own "Leave" prompt uses (shows anywhere, no input test).
    for (hash, value) in [(PROMPT_SET_TYPE, 7u64), (PROMPT_SET_TYPE, 17), (PROMPT_SET_CONTROL_ACTION, u64::from(action)), (PROMPT_SET_STANDARD_MODE, 0)] {
        if native(hash, &[id, value]).is_err() {
            return fail(status::INTERNAL);
        }
    }
    let set = locked(h.native_lock, h.lock, h.unlock, || {
        // SAFETY: the title's prompt lookup and its plain-string label setter, their bytes checked,
        // on its script thread under the scripts' UI lock, as VISE calls them.
        unsafe {
            let lookup: extern "C" fn(i32) -> usize = std::mem::transmute(h.lookup);
            let set_text: extern "C" fn(usize, u32, *const u8) = std::mem::transmute(h.set_text);
            let prompt = lookup(handle);
            if prompt == 0 {
                return false;
            }
            set_text(prompt, 0, words.as_ptr());
            true
        }
    });
    if !set {
        return fail(status::INTERNAL);
    }
    if native(PROMPT_END_REGISTRATION, &[id]).is_err() {
        return fail(status::INTERNAL);
    }
    let mut p = prompts().lock().unwrap_or_else(PoisonError::into_inner);
    if p.len() >= 64 {
        p.remove(0);
    }
    p.push(handle as u32);
    Ok(handle as u32)
}

fn tracked(id: u32) -> bool {
    prompts().lock().unwrap_or_else(PoisonError::into_inner).contains(&id)
}

/// `prompt_pressed`: whether the prompt's button went down this frame.
pub fn prompt_pressed(id: u32) -> Result<bool, i32> {
    if id == 0 {
        return Err(status::INVALID_ARG);
    }
    hud()?;
    if !tracked(id) {
        return Err(status::NOT_FOUND);
    }
    Ok(native(PROMPT_IS_JUST_PRESSED, &[u64::from(id)])?[0] as u32 != 0)
}

/// `prompt_hide`: deletes a prompt the table made.
pub fn prompt_hide(id: u32) -> Result<(), i32> {
    if id == 0 {
        return Err(status::INVALID_ARG);
    }
    hud()?;
    if !tracked(id) {
        return Err(status::NOT_FOUND);
    }
    native(PROMPT_DELETE, &[u64::from(id)])?;
    prompts().lock().unwrap_or_else(PoisonError::into_inner).retain(|&p| p != id);
    Ok(())
}

/// `prompt_shown`: whether the prompt is still a live one.
pub fn prompt_shown(id: u32) -> Result<bool, i32> {
    if id == 0 {
        return Err(status::INVALID_ARG);
    }
    hud()?;
    Ok(native(PROMPT_IS_VALID, &[u64::from(id)])?[0] as u32 != 0)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_hashes_are_vise_s() {
        assert_eq!(hash_of("VISE::_SHOW_OBJECTIVE"), Some(0x564953454F424A31));
        assert_eq!(hash_of("vise::_is_mission_active"), Some(MISSION_ACTIVE));
        assert_eq!(hash_of("VISE::_CREATE_OBJECT"), Some(0x5649534543524F31));
        assert!(known(INTERACTION_TEXT) && !known(0x5649534543524F32), "no _CREATE_OBJECT_POLL");
        assert_eq!(hash_of("VISE::_CREATE_PED_TRACKED"), Some(0x5649534554525031));
        assert_eq!(hash_of("vise::_pool_snapshot_at"), Some(0x56495345504C5341));
        assert!(known(0x5649534554525231) && known(0x56495345504C534E));
        // "VISEOBJ1", "VISEIPT1", "VISEMOR1": VISE's hashes spell their names.
        assert_eq!(&SHOW_OBJECTIVE.to_be_bytes(), b"VISEOBJ1");
        assert_eq!(&INTERACTION_TEXT.to_be_bytes(), b"VISEIPT1");
        assert_eq!(&MODEL_OUTFIT.to_be_bytes(), b"VISEMOR1");
    }

    #[test]
    fn calls_before_the_title_is_found_are_refused_and_others_are_not_ours() {
        assert_eq!(call(0x1234, &[]), None);
        if GAME.get().is_none() {
            assert_eq!(call(MISSION_ACTIVE, &[]), Some(Err(Refused::Unavailable)));
        }
    }

    #[test]
    fn words_are_checked_as_vise_checks_them() {
        let ok = b"Go to the hospital\0";
        assert_eq!(objective_words(ok.as_ptr() as u64).as_deref(), Some(&ok[..]));
        assert!(objective_words(b"\0".as_ptr() as u64).is_none(), "empty");
        assert!(objective_words(b"a\tb\0".as_ptr() as u64).is_none(), "a tab");
        assert!(prompt_words("Faire le plein \u{e9}\0".as_ptr() as u64).is_some(), "UTF-8");
        assert!(prompt_words(b"\xC2\x85\0".as_ptr() as u64).is_none(), "C1 control");
        assert!(prompt_words(b"\xFF\0".as_ptr() as u64).is_none(), "not UTF-8");
        let long = [b'a'; 300];
        assert!(read_text(long.as_ptr() as u64, 255).is_none() || long.contains(&0));
    }

    #[test]
    fn steps_follow_rel32s_and_check_their_targets() {
        // A call at 0 to 0x20, where the expected bytes are.
        let mut img = vec![0u8; 0x40];
        img[0] = 0xE8;
        img[1..5].copy_from_slice(&(0x20i32 - 5).to_le_bytes());
        img[0x20..0x23].copy_from_slice(&[0x56, 0x48, 0x83]);
        let code = Code { base: img.as_ptr() as usize, sections: vec![(0, img.len())] };
        assert_eq!(code.follow(0, 1, Some("56 48 83")), Some(0x20));
        assert_eq!(code.follow(0, 1, Some("56 48 84")), None);
        assert_eq!(code.find("E8 ?? ?? ?? ??", &[(1, 0x20)]), Some(0));
        assert_eq!(code.find("E8 ?? ?? ?? ??", &[(1, 0x21)]), None);
    }
}
