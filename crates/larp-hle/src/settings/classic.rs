//! VODKA's own F10 menu (0.9.0), shown when the menu's style is `classic` (`super::menu::classic`);
//! `super::menu` gives it its share of the input.
//!
//! F10 owns input until the closing press has been handed back to GameInput.
//! Keyboard, pad and pointer all operate on the same selected catalog item.

mod catalog;
mod change;
mod controls;
mod framegen;
mod input;
mod mouse;
mod own;
pub(crate) mod pointer;
mod view;

#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use larp_gpu::overlay;
use larp_overlay::{SettingsView, Vram, settings::{Status, Target}};

use super::{Opt, State};
use catalog::{Item, Tab};
use controls::Id;
pub(super) use input::{poll_with_pad_ids, suspend_at};

pub(super) use super::menu::{
    BACK, BACK_PADS, BACK_SOURCES, CONFIRM, DOWN, FIRST_PERSON, LEFT, NEXT_PAGE, PAD_BACK, PREV_PAGE, RESET, RIGHT,
    TOGGLE, UP,
};

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);
/// Bound the wait for neutral input after closing (#1078, @oVolkra's #1118).
const SWALLOW_MAX: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
struct Rebind {
    control_idx: usize,
    /// Wait for the Enter/A press that started rebinding to be released first.
    wait_release: bool,
    /// A key already down when capture starts is not the player's next press.
    ignored: Vec<u8>,
    /// Bind a standalone Alt on release, once we know it wasn't Alt+Enter.
    pending_alt: Option<u8>,
}

struct CloseHold {
    /// Only closing buttons held continuously since close can outlast the deadline.
    sources: u32,
    deadline: Instant,
}

#[derive(Clone, Copy, Default)]
struct Position {
    // Row indices change when a dependent setting appears or disappears.
    item: Option<Item>,
    scroll: f32,
}

struct Pending {
    item: Item,
    // Always the underlying choice, even if its place in the list changes.
    index: usize,
    due: Instant,
}

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    page: usize,
    positions: [Position; Tab::ALL.len()],
    pending: Option<Pending>,
    rebind: Option<Rebind>,
    armed: bool,
    held: u32,
    back_ids: [u64; BACK_PADS],
    repeat: Option<(u32, Instant)>,
    swallow: Option<CloseHold>,
    status: Option<Status>,
    hover: Option<Target>,
    drag: Option<mouse::Drag>,
    // The same rows as the picture under the pointer. Headings have no item.
    items: Vec<Option<Item>>,
    shown: Option<SettingsView>,
    reveal: bool,
    limiter_seen: u64,
    sampled: Option<Instant>,
    stats: (Option<f32>, Option<Vram>),
    /// How each frame generator stands, sampled with `stats`.
    frame_gen: larp_gpu::dlssfg::Live,
}

impl Menu {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// The closing presses still hidden from gameplay.
    pub(super) fn closing(&self) -> u32 {
        self.swallow.as_ref().map_or(0, |hold| hold.sources)
    }

    /// What is held now is no new press at the next poll.
    pub(super) fn hold(&mut self, held: u32) {
        self.held = held;
    }

    fn selected(&self) -> Option<Item> {
        self.positions[self.page].item
    }

    fn shown_index(&self, item: Item) -> Option<usize> {
        self.pending.as_ref().filter(|p| p.item == item).map(|p| p.index)
    }

    fn report(&mut self, result: Result<(), String>, success: &str) {
        self.status = Some(match result {
            Ok(()) => Status { text: success.into(), problem: false },
            Err(text) => Status { text, problem: true },
        });
    }

    fn leave(&mut self) {
        self.status = None;
        self.armed = false;
        self.drag = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Select(Item),
    Tab(usize),
    Step(i32),
    Press,
    Fraction(f32),
    Reset,
    Scroll(f32),
    Release,
    Close(u32),
}

/// [nvfix] This menu up in place of the new look, or over the paused title, `held` no new press.
pub(super) fn open(s: &mut State, held: u32, note: Option<String>, now: Instant) {
    let menu = &mut s.classic;
    menu.open = true;
    menu.held = held;
    menu.repeat = None;
    menu.swallow = None;
    menu.status = note.map(|text| Status { text, problem: false });
    pointer::set_open(true);
    view::refresh(s, now, true);
}

/// [nvfix] [`open`] from a row of the title's pause menu; `exit`: at the row that ends the game,
/// asking for the press that does.
pub(super) fn open_from_pause(s: &mut State, exit: bool, now: Instant) {
    if exit {
        s.classic.page = Tab::ALL.iter().position(|&t| t == Tab::Advanced).unwrap_or(0);
        s.classic.positions[s.classic.page].item = Some(Item::Own(own::Own::Exit));
        s.classic.reveal = true;
        s.classic.armed = true;
    }
    let held = s.classic.held;
    open(s, held, None, now);
}

/// [nvfix] This menu down for the new look to take its place. What is held.
pub(super) fn leave(s: &mut State, now: Instant) -> u32 {
    change::flush(s);
    input::close(s, 0, now);
    s.classic.swallow = None;
    s.classic.held
}

/// [nvfix] A line under the rows (a settings import's result).
pub(super) fn say(s: &mut State, text: String, now: Instant) {
    s.classic.status = Some(Status { text, problem: false });
    view::refresh(s, now, true);
}

/// [nvfix] How each frame generator stands, for the new look's help too. Twice a second.
pub(super) fn sample(s: &mut State, now: Instant) {
    if s.classic.sampled.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(500)) {
        s.classic.frame_gen = larp_gpu::dlssfg::live();
        s.classic.sampled = Some(now);
    }
}

/// [nvfix] What this session says about the option as it is chosen (frame generation).
pub(super) fn notice(s: &State, key: &str) -> Option<String> {
    framegen::report(s, key).notice
}

/// [nvfix] Whether the option does something as the others stand.
pub(super) fn relevant(s: &State, key: &str) -> bool {
    catalog::relevant(key, &|k| option(s, k).and_then(|opt| change::effective(s, opt)).unwrap_or_default())
}

/// [nvfix] A choice in words, where 0.9.0 has some for it.
pub(super) fn choice(key: &str, text: &str) -> String {
    catalog::choice(key, text).into_owned()
}

fn act(s: &mut State, action: Action, now: Instant) -> bool {
    match action {
        Action::Close(sources) => {
            change::flush(s);
            input::close(s, sources, now);
        }
        Action::Tab(page) => {
            if s.classic.page == page {
                return false;
            }
            s.classic.leave();
            if !change::flush(s) {
                return true;
            }
            s.classic.page = page;
            s.classic.hover = None;
        }
        Action::Select(item) => {
            if s.classic.selected() == Some(item) {
                return false;
            }
            s.classic.leave();
            // A setting that only shows with the new choice must not be
            // edited when that choice was not saved.
            if !change::flush(s) {
                return true;
            }
            s.classic.positions[s.classic.page].item = Some(item);
        }
        Action::Scroll(to) => {
            let Some(view) = &s.classic.shown else { return false };
            let scroll = to.clamp(0.0, view.scroll_most());
            if scroll == view.scroll {
                return false;
            }
            s.classic.positions[s.classic.page].scroll = scroll;
            s.classic.hover = None;
        }
        Action::Release => {
            s.classic.drag = None;
            let waiting = s.classic.pending.is_some();
            change::flush(s);
            return waiting;
        }
        _ => {
            let Some(item) = s.classic.selected() else { return false };
            return change::edit(s, item, action, now);
        }
    }
    true
}

fn output() -> (u32, u32) {
    super::RUN_OUTPUT.lock().unwrap_or_else(|e| e.into_inner()).size
}

fn option<'a>(s: &'a State, key: &str) -> Option<&'a Opt> {
    s.opts.iter().find(|o| o.def.key == key)
}

#[cfg(test)]
pub(crate) fn first_binding_row() -> usize {
    catalog::groups(Tab::KeyBindings).iter().flat_map(|g| g.items)
        .position(|&item| item == Item::Control(Id::Bind(0))).unwrap()
}
