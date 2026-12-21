//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. Drawn by `larp_gpu::overlay`.

use std::time::{Duration, Instant};

use larp_game::settings::{Target, When};
use larp_gpu::overlay;

use super::{Pick, QUEUED, State, save_choice, state, write_file};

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
pub(super) const BACK_SOURCES: u32 = BACK | SCRIPT_BACK | (((1 << BACK_PADS) - 1) * PAD_BACK);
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

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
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
    /// [nvfix] The new look could not be painted: the classic menu stands in for it.
    no_look: bool,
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

/// [nvfix] Whether the classic menu (VODKA's own) is shown: only when the menu file asks for it (the new look
/// is the default).
pub(super) fn classic(s: &State) -> bool {
    s.menu.no_look || value(s, "style").as_deref() == Some("classic")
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

pub(super) const EXIT_LABEL: &str = "Exit game";
pub(super) const EXIT_ABOUT: &str = "Closes the game and keeps the compiled shaders for the next start. Save your game first: unsaved progress is lost.";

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
    if s.menu.open || s.classic.is_open() {
        return;
    }
    keep_values(s);
    if classic(s) {
        super::classic::open_from_pause(s, exit, Instant::now());
        return;
    }
    s.menu.open = true;
    s.menu.swallow = None;
    if exit {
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
    state().as_ref().is_some_and(|s| s.menu.open || s.classic.is_open())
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
pub(crate) fn input_with_pad_ids(held: u32, anything: bool, raw_vks: &[u8], ids: [u64; BACK_PADS]) -> (bool, u32) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return (false, 0);
    };
    keep_values(s);
    let now = Instant::now();
    if let Some(taken) = import(s, held, now) {
        return (taken, 0);
    }
    if by_classic(s) {
        let taken = super::classic::poll_with_pad_ids(s, held, anything, raw_vks, ids);
        let closing = s.classic.closing();
        hand_over(s, now);
        return (taken, closing);
    }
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
    hand_over(s, now);
    (taken, s.menu.swallow.as_ref().map_or(0, |hold| hold.sources))
}

/// [nvfix] Another window is in front, though pads still report. The menu stays up but takes no
/// input. False if it is closed.
pub(crate) fn suspend() -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return false };
    let now = Instant::now();
    if import(s, !0, now).is_some() {
        return true;
    }
    if s.classic.is_open() {
        super::classic::suspend_at(s, now);
        return true;
    }
    if !s.menu.open {
        return false;
    }
    // What is still down on return is not a new press.
    s.menu.held = !0;
    s.menu.repeat = None;
    true
}

/// [nvfix] The menu's own file, read once: every poll asks for the style.
fn keep_values(s: &mut State) {
    if s.menu.values.is_none() {
        s.menu.values = Some(super::menu_values(&s.path));
    }
}

/// [nvfix] The settings import's file dialog runs on a thread of its own: its result is taken
/// here, and the title and the menu get nothing while it is open.
fn import(s: &mut State, held: u32, now: Instant) -> Option<bool> {
    let result = super::share::take_picked();
    if result.is_none() && !super::share::picking() {
        return None;
    }
    s.menu.held = held;
    s.classic.hold(held);
    if let Some(result) = result {
        let note = super::share::finish_pick(s, result);
        if s.classic.is_open() {
            super::classic::say(s, note, now);
        } else {
            s.menu.note = Some(note);
            if s.menu.open {
                show(s);
            }
        }
        hand_over(s, now);
    }
    Some(true)
}

fn poll(s: &mut State, held: u32, anything: bool) -> bool {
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
            // leaves its pause menu up; the classic menu leaves the title running.
            if crate::mouselook::installed() && crate::mouselook::menu_or_paused().is_none() {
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
    super::classic::sample(s, now);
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
    s.menu.look.choosing = None;
    s.menu.repeat = None;
    s.menu.note = None;
    s.menu.swallow = Some(CloseHold { sources: s.menu.held & sources, deadline: Instant::now() + SWALLOW_MAX });
    overlay::hide();
}

fn act_on(s: &mut State, act: u32) {
    super::look::act_on(s, act);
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
            super::ours(def, to.map(|i| def.choices[i].value));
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
    if def.target == Target::Upscaler && s.live && super::queue_taa_for_switch(&mut s.opts) {
        QUEUED.store(true, std::sync::atomic::Ordering::Release);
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

/// [nvfix] The menu as it stands, shown from the next present: the new look, or VODKA's own
/// menu if the new look cannot be painted.
pub(super) fn show(s: &mut State) {
    if !super::look::show(s) {
        tracing::warn!("settings menu: the new look cannot be painted, the classic menu is shown");
        s.menu.no_look = true;
        hand_over(s, Instant::now());
    }
}

/// [nvfix] Whether a poll is the classic menu's (`super::classic`): it is up, or it is the one
/// F10 would open.
fn by_classic(s: &State) -> bool {
    s.classic.is_open() || (!s.menu.open && classic(s))
}

/// [nvfix] The style changed while a menu is up: the other one takes its place, with what is held
/// now no new press to it.
fn hand_over(s: &mut State, now: Instant) {
    if s.menu.open && classic(s) {
        let held = s.menu.held;
        let note = s.menu.note.take();
        s.menu.open = false;
        s.menu.look.choosing = None;
        s.menu.repeat = None;
        s.menu.swallow = None;
        super::classic::open(s, held, note, now);
    } else if s.classic.is_open() && !classic(s) {
        let held = super::classic::leave(s, now);
        s.menu.open = true;
        s.menu.held = held;
        s.menu.repeat = None;
        s.menu.swallow = None;
        show(s);
    }
}
