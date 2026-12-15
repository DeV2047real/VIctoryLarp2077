//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. Drawn by `larp_gpu::overlay`.

use std::time::{Duration, Instant};

use larp_game::settings::{Page, Target, When};
use larp_gpu::overlay::{self, Band, Panel, Row, Span, Tone};

use super::{Pick, QUEUED, State, file, save_choice, state, write_file};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
/// Not the menu's: F7 switches the `first_person` option, menu open or not.
pub const FIRST_PERSON: u32 = 0x200;
/// [nvfix] The row picked back to its default in the new look (X on a pad, Space).
pub const RESET: u32 = 0x10000;
/// [nvfix] Every option of the new look's tab back to its default, asked first (Y on a pad, F).
pub const RESET_ALL: u32 = 0x20000;
/// Keep each host slot and the selected HID input distinct from Escape
/// until we compute navigation edges. Only the closing sources get a hold.
pub(crate) const PAD_BACK: u32 = 0x400;
pub(crate) const BACK_PADS: usize = 5;
pub(crate) const SCRIPT_BACK: u32 = PAD_BACK << BACK_PADS;
const BACK_SOURCES: u32 = BACK | SCRIPT_BACK | (((1 << BACK_PADS) - 1) * PAD_BACK);
const _: () = assert!(SCRIPT_BACK < RESET, "the back sources stay below the new look's reset bits");

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BackPads {
    pub held: u32,
    pub ids: [u64; BACK_PADS],
}

/// [nvfix] Whether the last press came from a pad (the new look shows its buttons), and whether
/// that pad is a PlayStation one (its shapes, not Xbox letters).
pub fn from_pad(pad: bool, playstation: bool) {
    if let Some(s) = state().as_mut() {
        s.menu.look.pad = pad;
        if pad {
            s.menu.look.ps = playstation;
        }
    }
}

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);
/// Bound the wait for neutral input after closing (VODKA #1078, #1118).
const SWALLOW_MAX: Duration = Duration::from_secs(2);

/// What the title is kept from after the menu closed: only closing buttons held continuously
/// since the close can outlast the deadline.
struct CloseHold {
    sources: u32,
    deadline: Instant,
}

const COLUMNS: u16 = 76;
/// Options shown at once; the list scrolls past them.
const VISIBLE: usize = 14;
const LABEL_AT: u16 = 2;
const VALUE_AT: u16 = 34;
const WHEN_AT: u16 = 60;
/// Rows of the selected option's description.
const ABOUT_ROWS: usize = 2;
/// Rows of when its change takes effect.
const EFFECT_ROWS: usize = 2;

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    page: usize,
    /// Per tab: the option the cursor is on and the first one shown.
    cursor: [usize; TABS.len()],
    top: [usize; TABS.len()],
    /// While a value is being chosen: its index in the option's picks
    /// (0 the default).
    edit: Option<usize>,
    /// What was held at the last poll.
    held: u32,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// The connections of the pads whose B is a back source, at the last poll.
    back_ids: [u64; BACK_PADS],
    /// Closed, and the title gets nothing until the closing press is let go (or briefly).
    swallow: Option<CloseHold>,
    /// A line for the next panel (a refused change).
    pub(super) note: Option<String>,
    /// [nvfix] The Exit game row was confirmed once: the next confirm ends the game.
    exit_armed: bool,
    /// [nvfix] The menu's own file (`menu_style.ini`: style, see-through, text size), as key
    /// and value; `None` until read.
    values: Option<std::collections::BTreeMap<String, String>>,
    /// [nvfix] Where the cursor is in the new look.
    pub(super) look: super::look::Place,
}

/// [nvfix] The menu's own file as it stands: read once, then as changed.
fn values(s: &State) -> std::collections::BTreeMap<String, String> {
    s.menu.values.clone().unwrap_or_else(|| super::menu_values(&s.path))
}

/// [nvfix] A value of the menu's own file.
pub(super) fn value(s: &State, key: &str) -> Option<String> {
    match &s.menu.values {
        Some(v) => v.get(key).cloned(),
        None => super::menu_values(&s.path).remove(key),
    }
}

/// [nvfix] A value of the menu's own file set (`None`: taken out) and the file written.
pub(super) fn set_value(s: &mut State, key: &str, to: Option<&str>) {
    let mut v = values(s);
    match to {
        Some(to) => v.insert(key.to_owned(), to.to_owned()),
        None => v.remove(key),
    };
    let text: String = v.iter().map(|(k, x)| format!("{k} = {x}\n")).collect();
    s.menu.values = Some(v);
    if let Err(e) = write_file(&super::menu_path(&s.path), &text) {
        println!("settings       menu: menu file not written ({e})");
    }
}

/// [nvfix] Whether the classic panel is shown: only when the menu file asks for it (the new look
/// is the default).
pub(super) fn classic(s: &State) -> bool {
    value(s, "style").as_deref() == Some("classic")
}

/// [nvfix] The new look's button prompts: found from the pad used (`auto`), or always a
/// PlayStation pad's or an Xbox pad's.
pub(super) const PROMPTS: [(&str, &str); 3] = [("auto", "Automatic"), ("playstation", "PlayStation"), ("xbox", "Xbox")];

/// [nvfix] The prompts chosen, an index into [`PROMPTS`].
pub(super) fn prompts(s: &State) -> usize {
    value(s, "prompts").and_then(|v| PROMPTS.iter().position(|p| p.0.eq_ignore_ascii_case(&v))).unwrap_or(0)
}

/// [nvfix] The prompts set to `PROMPTS[to]` and kept in the menu's file.
pub(super) fn set_prompts(s: &mut State, to: usize) {
    set_value(s, "prompts", (to != 0).then_some(PROMPTS[to].0));
}

/// [nvfix] The see-through choices of the new look's background, in percent.
pub(super) const SEES: [u8; 9] = [0, 10, 20, 30, 40, 50, 60, 70, 80];
/// [nvfix] Solid by default, as the game's own settings are (Darner's was a fifth).
pub(super) const SEE_DEFAULT: u8 = 0;

/// [nvfix] How much of the game shows through the new look, in percent.
pub(super) fn see(s: &State) -> u8 {
    value(s, "see").and_then(|v| v.parse().ok()).filter(|v| SEES.contains(v)).unwrap_or(SEE_DEFAULT)
}

/// [nvfix] The see-through set to `to` and kept in the menu's file.
pub(super) fn set_see(s: &mut State, to: u8) {
    set_value(s, "see", Some(&to.to_string()));
}

/// [nvfix] The other style, kept in its file.
pub(super) fn switch_style(s: &mut State) {
    let to = !classic(s);
    set_value(s, "style", Some(if to { "classic" } else { "new" }));
    println!("settings       menu: style -> {}", if to { "classic" } else { "new" });
}

/// [nvfix] The menu's tabs, laid out as the CNF runner's settings in Americas Launcher:
/// the message key of each name, and which file section its options come from.
const TABS: [(&str, Page); 8] = [
    ("menu.tab.display", Page::Picture),
    ("menu.tab.controls", Page::Picture),
    ("menu.tab.upscaling", Page::Picture),
    ("menu.tab.frames", Page::Picture),
    ("menu.tab.quality", Page::Untested),
    ("menu.tab.shadows", Page::Untested),
    ("menu.tab.textures", Page::Untested),
    ("menu.tab.water", Page::Untested),
];

/// [nvfix] The tab an option is shown on.
pub(super) fn tab_of(def: &larp_game::settings::Setting) -> usize {
    let key = def.key;
    match def.page {
        Page::Picture => match key {
            "first_person" | "first_person_fov" | "darner_mouse" => 1,
            "upscaler" | "upscaler_mode" | "upscaler_sharpening" | "upscaler_sharpener" | "ray_reconstruction"
            | "scaling_mode" | "taa" | "neural_rendering" | "neural_rendering_scale"
            | "texture_detail" => 2,
            // [nvfix] Frame Warp and build 21's options for it.
            "frame_generation" | "frame_generator" | "reflex" | "frame_warp" | "frame_warp_ahead" | "frame_warp_reach" | "frame_warp_truekeys"
            | "antilag2" => 3,
            _ if key.starts_with("motion_blur") => 3,
            _ => 0,
        },
        Page::Untested => {
            if key.contains("shadow") || key.starts_with("rt_") {
                5
            } else if key.starts_with("water") || key.starts_with("volumetrics") {
                7
            } else if ["tex_", "texture", "lod", "mip", "cull", "decoration"]
                .iter()
                .any(|part| key.contains(part))
                || key.ends_with("_texture_quality")
                || key == "object_detail_distance"
            {
                6
            } else {
                4
            }
        }
    }
}

/// [nvfix] The Exit game row, last on the first tab: not an option.
const EXIT: usize = usize::MAX;
/// [nvfix] The menu's style, the settings export and import: rows of the first tab, before Exit game.
const STYLE_ROW: usize = usize::MAX - 1;
const EXPORT_ROW: usize = usize::MAX - 2;
const IMPORT_ROW: usize = usize::MAX - 3;

/// [nvfix] Whether `o` is one of the rows that are not an option.
fn special(o: usize) -> bool {
    o >= IMPORT_ROW
}
pub(super) const EXIT_LABEL: &str = "Exit game";
pub(super) const EXIT_ABOUT: &str = "Closes the game and keeps the compiled shaders for the next start. Save your game first: unsaved progress is lost.";

/// The options of tab `page`, by index into the state's ([`EXIT`] for the Exit game row).
fn on_page(s: &State, page: usize) -> Vec<usize> {
    let mut list: Vec<usize> = (0..s.opts.len())
        .filter(|&i| tab_of(s.opts[i].def) == page)
        .collect();
    if page == 0 {
        list.extend([STYLE_ROW, EXPORT_ROW, IMPORT_ROW, EXIT]);
    }
    list
}

/// [nvfix] The next tab with options on it, `step` (1 or `TABS.len() - 1`) along.
fn turn(s: &State, page: usize, step: usize) -> usize {
    let mut next = page;
    for _ in 0..TABS.len() {
        next = (next + step) % TABS.len();
        if !on_page(s, next).is_empty() {
            return next;
        }
    }
    page
}

/// Where `pick` stands in an option's picks: the default first.
pub(super) fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

pub(super) fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

/// Hide Native when the active profile, output or backend cannot use it.
/// Recheck on confirmation too, in case the backend changed while editing.
pub(super) fn hidden(def: &larp_game::settings::Setting, index: usize) -> bool {
    matches!(def.target, Target::UpscalerScale)
        && pick(index).is_some_and(|i| def.choices[i].value == 1.0)
        && !larp_gpu::dlss::native_available()
}

/// The next choice from `from` by `step` (1 or `n - 1`) of `n`, past those
/// the menu leaves out.
pub(super) fn step_choice(def: &larp_game::settings::Setting, from: usize, step: usize, n: usize) -> usize {
    let mut at = from;
    for _ in 0..n {
        at = (at + step) % n;
        if !hidden(def, at) {
            break;
        }
    }
    at
}

/// [nvfix] A row of ours in the title's pause menu was pressed (`crate::pausemenu`): the menu
/// opens over the paused title; for Exit Game at its Exit game row, asking for the press
/// that ends the game. Closing it goes back to the pause menu.
pub fn open_from_pause(exit: bool) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    if s.menu.open {
        return;
    }
    s.menu.open = true;
    s.menu.swallow = None;
    if exit {
        s.menu.page = 0;
        s.menu.cursor[0] = on_page(s, 0).len().saturating_sub(1);
        super::look::point_at_exit(s);
        s.menu.exit_armed = true;
        s.menu.note = Some("Press A/Enter again to exit the game.".to_owned());
    }
    show(s);
}

/// [nvfix] How long the title's pause button is held for it when the new look opens in play.
const PAUSE_PRESS: Duration = Duration::from_millis(150);

/// [nvfix] When the new look last opened in play ([`pause_press`]).
static PAUSE_AT: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

fn lock_pause() -> std::sync::MutexGuard<'static, Option<Instant>> {
    PAUSE_AT.lock().unwrap_or_else(|e| e.into_inner())
}

/// [nvfix] Whether the title is to see its pause button held now: for [`PAUSE_PRESS`] after the
/// new look opened in play, and only while the menu is still open.
pub fn pause_press() -> bool {
    // The menu's state before ours: `input` takes them in that order.
    let open = is_open();
    let mut at = lock_pause();
    match *at {
        Some(t) if t.elapsed() < PAUSE_PRESS && open => true,
        Some(_) => {
            *at = None;
            false
        }
        None => false,
    }
}

/// Whether the menu is shown (mouse and keyboard lets the mouse go while it is).
pub fn is_open() -> bool {
    state().as_ref().is_some_and(|s| s.menu.open)
}

/// The menu's share of a poll of the input: `held`, the actions held now,
/// and whether anything at all is pressed. True if the title is to get no
/// input from this poll.
pub fn input(held: u32, anything: bool) -> bool {
    input_with_keys(held, anything, &[])
}

/// [`input`] with the keyboard's held virtual keys.
pub fn input_with_keys(held: u32, anything: bool, raw_vks: &[u8]) -> bool {
    input_with_pad_ids(held, anything, raw_vks, [0; BACK_PADS]).0
}

/// Return full capture and the individual closing presses still hidden
/// from gameplay together, using the same poll and connection identities.
pub(crate) fn input_with_pad_ids(held: u32, anything: bool, _raw_vks: &[u8], ids: [u64; BACK_PADS]) -> (bool, u32) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return (false, 0);
    };
    // Retire a replaced connection permanently, even if it returns during grace.
    if let Some(hold) = &mut s.menu.swallow {
        for (slot, (&old, &new)) in s.menu.back_ids.iter().zip(&ids).enumerate() {
            if old != new {
                hold.sources &= !(PAD_BACK << slot);
            }
        }
    }
    s.menu.back_ids = ids;
    let taken = poll(s, held, anything);
    (taken, s.menu.swallow.as_ref().map_or(0, |hold| hold.sources))
}

fn poll(s: &mut State, held: u32, anything: bool) -> bool {
    // [nvfix] The settings import's file dialog runs on a thread of its own: take its result,
    // and give the title and the menu nothing while it is open.
    if let Some(result) = super::share::take_picked() {
        s.menu.note = Some(super::share::finish_pick(s, result));
        s.menu.held = held;
        if s.menu.open {
            show(s);
        }
        return true;
    }
    if super::share::picking() {
        s.menu.held = held;
        return true;
    }
    // Switching between Escape and B without releasing both is still one Back action.
    let mut pressed = held & !s.menu.held & !BACK_SOURCES;
    if held & BACK_SOURCES != 0 && s.menu.held & BACK_SOURCES == 0 {
        pressed |= BACK;
    }
    s.menu.held = held;
    if pressed & FIRST_PERSON != 0
        && let Some(o) = s.opts.iter().position(|o| o.def.target == Target::FirstPerson)
    {
        // Its choices are off, on.
        change(s, o, Some(usize::from(!crate::firstperson::on())));
        if s.menu.open {
            show(s);
        }
    }
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close_with(s, TOGGLE);
        } else {
            s.menu.open = true;
            s.menu.swallow = None;
            // [nvfix] The new look opened in play pauses the title under it, so closing the menu
            // leaves its pause menu up; the classic panel leaves the title running.
            if !classic(s) && (crate::mouselook::installed() && crate::mouselook::menu_or_paused().is_none()) {
                *lock_pause() = Some(Instant::now());
                tracing::info!("settings menu: opened in play, the title is paused under it");
            }
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        if let Some(hold) = &mut s.menu.swallow {
            hold.sources &= held;
            if anything && Instant::now() < hold.deadline {
                return true;
            }
            // The grace period is bounded even if Escape, F10 or a single
            // pad's B never comes up. GameInput filters just those sources.
            if hold.sources == 0 {
                s.menu.swallow = None;
            }
        }
        return false;
    }
    let now = Instant::now();
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    if act != 0 {
        act_on(s, act);
        if s.menu.open {
            show(s);
        }
    }
    true
}

pub(super) fn close(s: &mut State) {
    close_with(s, BACK_SOURCES);
}

fn close_with(s: &mut State, sources: u32) {
    s.menu.open = false;
    s.menu.edit = None;
    s.menu.look.choosing = None;
    s.menu.repeat = None;
    s.menu.note = None;
    s.menu.swallow = Some(CloseHold { sources: s.menu.held & sources, deadline: Instant::now() + SWALLOW_MAX });
    overlay::hide();
}

fn act_on(s: &mut State, act: u32) {
    if !classic(s) {
        super::look::act_on(s, act);
        return;
    }
    let page = s.menu.page;
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let Some(&o) = list.get(at) else {
        // An empty tab: only paging leaves it.
        if act & (LEFT | PREV_PAGE) != 0 {
            s.menu.page = turn(s, page, TABS.len() - 1);
        } else if act & (RIGHT | NEXT_PAGE) != 0 {
            s.menu.page = turn(s, page, 1);
        } else if act & BACK != 0 {
            close(s);
        }
        return;
    };
    s.menu.note = None;
    if o == EXIT && s.menu.edit.is_none() && act & CONFIRM != 0 {
        exit_pressed(s);
        return;
    }
    s.menu.exit_armed = false;
    if special(o) && act & CONFIRM != 0 {
        match o {
            STYLE_ROW => switch_style(s),
            EXPORT_ROW => s.menu.note = Some(super::share::export(s)),
            _ => s.menu.note = Some(super::share::start_import(s)),
        }
        return;
    }
    if let Some(e) = s.menu.edit {
        let def = s.opts[o].def;
        let n = def.choices.len() + 1;
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some(step_choice(def, e, n - 1, n));
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some(step_choice(def, e, 1, n));
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            if !hidden(def, e) {
                change(s, o, pick(e));
            }
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[page] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[page] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = turn(s, page, TABS.len() - 1);
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = turn(s, page, 1);
    } else if act & CONFIRM != 0 {
        match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
            Some(var) => {
                s.menu.note = Some(larp_core::i18n::format("menu.note.fixed_by_env", &[&var]));
            }
            None => s.menu.edit = Some(index(s.opts[o].wanted)),
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    // The cursor's row stays in view.
    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

/// [nvfix] The Exit game row confirmed: the first time it asks again, the second it ends the
/// game (the shader cache written first).
pub(super) fn exit_pressed(s: &mut State) {
    if std::mem::take(&mut s.menu.exit_armed) {
        println!("settings       menu: Exit game");
        s.menu.note = Some("Closing the game...".to_owned());
        // Off the input thread: the shader cache is written, then the process ends.
        std::thread::spawn(crate::modules::lifecycle::exit_game);
    } else {
        s.menu.exit_armed = true;
        s.menu.note = Some("Press A/Enter again to exit the game.".to_owned());
    }
}

/// [nvfix] Whether the Exit game row waits for its second press.
pub(super) fn exit_armed(s: &State) -> bool {
    s.menu.exit_armed
}

/// [nvfix] Another press than Exit game's second: it asks again next time.
pub(super) fn disarm_exit(s: &mut State) {
    s.menu.exit_armed = false;
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
pub(super) fn change(s: &mut State, o: usize, to: Pick) {
    let opt = &mut s.opts[o];
    if opt.wanted == to {
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    opt.wanted = to;
    let text = to.map_or("default", |i| def.choices[i].text);
    let saved = match save_choice(&s.path, &mut s.file, def, text) {
        Ok(()) => format!("written to {}", s.path.display()),
        Err(e) => format!("not written to {} ({e})", s.path.display()),
    };
    let opt = &mut s.opts[o];
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def.target, to.map(|i| def.choices[i].value));
            if w == When::Now { "at once, by the layer" } else { "at the title's frame reset, which the layer asks for" }
                .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now { "at once" } else { "at once, by the title's frame reset" }.to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
    if def.target == Target::Upscaler
        && s.live
        && let Some(taa) = s.opts.iter_mut().find(|opt| opt.def.key == "taa")
        && taa.wanted.is_none()
        && taa.running.is_none()
        && taa.env.is_none()
    {
        taa.queued = Some(None);
        QUEUED.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Words / characters of `text` in lines of at most `width` display columns.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut col = 0usize;
    let mut is_first_word = true;
    for word in text.split_whitespace() {
        let word_w = larp_core::i18n::display_width(word);
        let need_space = usize::from(!is_first_word && col > 0);
        if col > 0 && col + need_space + word_w <= width {
            let line = lines.last_mut().expect("one line at least");
            if need_space > 0 {
                line.push(' ');
                col += 1;
            }
            line.push_str(word);
            col += word_w;
        } else if word_w <= width {
            if col > 0 {
                lines.push(String::new());
            }
            let line = lines.last_mut().expect("one line at least");
            line.push_str(word);
            col = word_w;
        } else {
            // Long CJK run or unspaced token: break on char boundaries by display width.
            if col > 0 && need_space > 0 {
                let first_cw = word.chars().next().map_or(1, larp_core::i18n::char_width);
                if col + 1 + first_cw <= width {
                    lines.last_mut().expect("one line at least").push(' ');
                    col += 1;
                } else {
                    lines.push(String::new());
                    col = 0;
                }
            }
            for ch in word.chars() {
                let cw = larp_core::i18n::char_width(ch);
                if col > 0 && col + cw > width {
                    lines.push(String::new());
                    col = 0;
                }
                lines.last_mut().expect("one line at least").push(ch);
                col += cw;
            }
        }
        is_first_word = false;
    }
    lines
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

fn rule() -> Row {
    row(Band::Rule, Vec::new())
}

fn when_text(when: When) -> (&'static str, Tone) {
    match when {
        When::Now => (larp_core::i18n::text("menu.when.now"), Tone::Now),
        When::Reset => (larp_core::i18n::text("menu.when.reset"), Tone::Now),
        When::Start(_) => (larp_core::i18n::text("menu.when.start"), Tone::Later),
    }
}

pub(super) fn setting_label(def: &larp_game::settings::Setting) -> &str {
    let key = format!("setting.{}.label", def.key);
    larp_core::i18n::lookup(&key).unwrap_or(def.label)
}

pub(super) fn setting_about(def: &larp_game::settings::Setting) -> &str {
    let key = format!("setting.{}.about", def.key);
    larp_core::i18n::lookup(&key).unwrap_or(def.about)
}

/// [nvfix] The menu as it stands, shown from the next present: the new look, or the classic
/// panel if it is chosen or the new look cannot be painted.
pub(super) fn show(s: &State) {
    if !classic(s) && super::look::show(s) {
        return;
    }
    show_classic(s);
}

/// The classic panel for the menu as it stands, shown from the next present.
fn show_classic(s: &State) {
    let page = s.menu.page;
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let top = s.menu.top[page];
    let mut rows = Vec::new();
    rows.push(row(
        Band::Title,
        vec![
            span(1, larp_core::i18n::text("menu.title"), Tone::Heading),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    // [nvfix] The tabs, the shown one in brackets; tabs with no options are left out.
    let names: Vec<(usize, String)> = (0..TABS.len())
        .filter(|&i| i == page || !on_page(s, i).is_empty())
        .map(|i| {
            let name = larp_core::i18n::text(TABS[i].0);
            (i, if i == page { format!("[{name}]") } else { format!(" {name} ") })
        })
        .collect();
    let width: usize = names.iter().map(|(_, t)| larp_core::i18n::display_width(t)).sum();
    let mut strip = Vec::new();
    if width <= (COLUMNS - 2) as usize {
        let mut column = 1;
        for (i, text) in names {
            let tone = if i == page { Tone::Value } else { Tone::Dim };
            let w = larp_core::i18n::display_width(&text) as u16;
            strip.push(span(column, text, tone));
            column += w;
        }
    } else {
        // Too wide for the panel (a long translation): the shown tab alone.
        let name = larp_core::i18n::text(TABS[page].0);
        strip.push(span(1, format!("< {name} >"), Tone::Value));
    }
    rows.push(row(Band::Plain, strip));
    let about_page = match TABS[page].1 {
        Page::Picture => larp_core::i18n::text("menu.page_about.picture"),
        Page::Untested => larp_core::i18n::text("menu.page_about.untested"),
    };
    rows.push(row(
        Band::Plain,
        vec![span(1, about_page, Tone::Dim)],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&o) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        if o == EXIT {
            let tone = if selected { Tone::Heading } else { Tone::Text };
            let value = if s.menu.exit_armed && selected { "press again to exit" } else { "" };
            rows.push(row(
                if selected { Band::Selected } else { Band::Plain },
                vec![span(LABEL_AT, EXIT_LABEL, tone), span(VALUE_AT, value, Tone::Later)],
            ));
            continue;
        }
        if special(o) {
            // [nvfix] The menu's style, the export and the import: what a confirm does.
            let tone = if selected { Tone::Heading } else { Tone::Text };
            let (label, value) = match o {
                STYLE_ROW => ("look.menu_style.label", "look.menu_style.classic"),
                EXPORT_ROW => ("look.share.export.label", "look.share.export.value"),
                _ => ("look.share.import.label", "look.share.import.value"),
            };
            rows.push(row(
                if selected { Band::Selected } else { Band::Plain },
                vec![
                    span(LABEL_AT, larp_core::i18n::text(label), tone),
                    span(VALUE_AT, larp_core::i18n::text(value), Tone::Value),
                    span(WHEN_AT, larp_core::i18n::text("menu.when.now"), Tone::Now),
                ],
            ));
            continue;
        }
        let opt = &s.opts[o];
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, setting_label(opt.def), label_tone)];
        match (&opt.env, s.menu.edit.filter(|_| selected)) {
            (Some((text, _)), _) => {
                spans.push(span(VALUE_AT, text.clone(), Tone::Fixed));
                spans.push(span(WHEN_AT, larp_core::i18n::text("menu.when.env"), Tone::Fixed));
            }
            (None, Some(e)) => {
                spans.push(span(
                    VALUE_AT,
                    format!("< {} >", opt.display_text(pick(e))),
                    Tone::Value,
                ));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
            (None, None) => {
                spans.push(span(VALUE_AT, opt.display_text(opt.wanted), Tone::Value));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let on_exit = list.get(at) == Some(&EXIT);
    let selected = list.get(at).filter(|&&o| !special(o)).map(|&o| &s.opts[o]);
    let mut about = if on_exit {
        wrap(EXIT_ABOUT, (COLUMNS - 2) as usize)
    } else if let Some(&o) = list.get(at).filter(|&&o| special(o)) {
        let text = match o {
            STYLE_ROW => larp_core::i18n::text("look.menu_style.about").to_owned(),
            EXPORT_ROW => larp_core::i18n::format("look.share.export.about", &[&super::share::FILE_NAME]),
            _ => larp_core::i18n::text("look.share.import.about").to_owned(),
        };
        wrap(&text, (COLUMNS - 2) as usize)
    } else {
        selected.map_or_else(Vec::new, |o| wrap(setting_about(o.def), (COLUMNS - 2) as usize))
    };
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let (effect, effect_tone, state_line) = match selected {
        Some(o) => match (&o.env, o.def.env) {
            (Some((text, _)), Some(var)) => (
                larp_core::i18n::format("menu.effect.env", &[&var, text]),
                Tone::Fixed,
                String::new(),
            ),
            _ => {
                let when = o.when(s.live);
                let tone = if matches!(when, When::Now | When::Reset) {
                    Tone::Now
                } else {
                    Tone::Later
                };
                let running = if o.wanted != o.running && !matches!(when, When::Now | When::Reset) {
                    larp_core::i18n::format("menu.status.this_run", &[&o.display_text(o.running)])
                } else {
                    super::ours_status(o.def.target)
                };
                (file::when_localized(when), tone, running)
            }
        },
        None => (String::new(), Tone::Dim, String::new()),
    };
    let mut effect = wrap(&effect, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, effect_tone)]));
    }
    let line = s.menu.note.clone().unwrap_or(state_line);
    rows.push(row(Band::Plain, vec![span(1, line, Tone::Later)]));
    if s.manager.is_none() && selected.is_some_and(|o| o.def.target.in_block()) {
        let last = rows.len() - 1;
        rows[last] = row(
            Band::Plain,
            vec![span(
                1,
                larp_core::i18n::text("menu.status.no_hooks"),
                Tone::Fixed,
            )],
        );
    }
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        larp_core::i18n::text("menu.hints.edit")
    } else {
        larp_core::i18n::text("menu.hints.browse")
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

#[cfg(test)]
mod tab_tests {
    use super::{TABS, tab_of};
    use larp_game::settings::SETTINGS;

    #[test]
    fn every_setting_has_a_tab_of_its_own_section() {
        let mut count = [0usize; TABS.len()];
        for def in SETTINGS {
            let tab = tab_of(def);
            assert_eq!(TABS[tab].1, def.page, "{} on {}", def.key, TABS[tab].0);
            count[tab] += 1;
        }
        for (i, n) in count.iter().enumerate() {
            println!("{}: {n}", TABS[i].0);
        }
        assert!(count.iter().all(|&n| n > 0), "an empty tab: {count:?}");
    }

    #[test]
    fn settings_go_where_americas_launcher_shows_them() {
        let tab = |key: &str| {
            let def = SETTINGS.iter().find(|d| d.key == key).unwrap_or_else(|| panic!("{key}"));
            TABS[tab_of(def)].0.trim_start_matches("menu.tab.")
        };
        assert_eq!(tab("resolution"), "display");
        assert_eq!(tab("first_person"), "controls");
        assert_eq!(tab("upscaler_mode"), "upscaling");
        assert_eq!(tab("reflex"), "frames");
        assert_eq!(tab("motion_blur_scale"), "frames");
        assert_eq!(tab("directional_shadow_quality"), "shadows");
        assert_eq!(tab("tex_lod_scale_global"), "textures");
        assert_eq!(tab("ped_max_texture_quality"), "textures");
        assert_eq!(tab("water_quality"), "water");
        assert_eq!(tab("volumetrics_quality"), "water");
        assert_eq!(tab("particle_quality"), "quality");
    }
}
