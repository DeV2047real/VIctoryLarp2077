//! rc25's pad, over 0.4.0's menu. While 0.4.0's menu is up, what its XInput reads is reshaped so
//! that the page drawn with rc25's look (`paint`) answers the pad the way rc25's did:
//! - L1 and R1 go along rc25's tabs (Listings, My Homes, Garages, Vehicles, Settings, and round): the
//!   presses 0.4.0 needs to get there (LB/RB for the tabs of Properties, LT/RT for its icons) are made
//!   one at a time, each after the page shows the last one's effect. From a page of one home, car or
//!   listing, B back to its list first.
//! - On the listing cards the D-pad goes along the row (left and right, which 0.4.0 has as up and
//!   down); up leaves the cards for the order button, where A sorts (0.4.0's Y), and down comes back.
//! - Pages of two columns (Vehicles, Settings, any page of sections): the D-pad goes down the left
//!   column (the homes, the sections), A goes into the right one (the spaces, the settings) and B
//!   back out to the left; B on the left is 0.4.0's own (back, close). L2 and R2 change the section
//!   too (0.4.0's LB and RB).
//! - On Vehicles the left column is the kinds (All, Cars, Boats) and the right one every home's
//!   spaces under it, a block of lines each, gone through with the D-pad from home to home (left at
//!   a line's start back to the kinds). 0.4.0's grid goes
//!   its own ways, so the pad learns where each of its presses leads and takes it to the space
//!   chosen by the shortest way known, trying presses not made yet where none is; while the homes
//!   have the focus, it learns them all, so that every home's cars are known.
//! - On a home's page, whose choices are rows of rc25's buttons, left and right go along their row
//!   (0.4.0's up and down) and stop at its ends, and up and down go to the nearest button of the row
//!   above or below, a press of 0.4.0's at a time.
//! - The left stick acts as the D-pad, so it cannot take 0.4.0 elsewhere.

use super::sound::Cue;
use super::{at_goal, blocks, came_from_list, chosen_block, forget_list, goal_pick, is_grid, is_list, moving, note, top_tab, Body, Cols, Goal, Page, Pick, KINDS, TABS};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

pub const UP: u16 = 0x0001;
pub const DOWN: u16 = 0x0002;
pub const LEFT: u16 = 0x0004;
pub const RIGHT: u16 = 0x0008;
pub const LB: u16 = 0x0100;
pub const RB: u16 = 0x0200;
pub const A: u16 = 0x1000;
pub const B: u16 = 0x2000;
pub const X: u16 = 0x4000;
pub const Y: u16 = 0x8000;
const DPAD: u16 = UP | DOWN | LEFT | RIGHT;
/// The presses tried on 0.4.0's Vehicles grid, in the order tried.
const WAYS: [u16; 4] = [DOWN, RIGHT, UP, LEFT];

/// How long a press made for the page is held, and the gap after it: 0.4.0's menu reads the pad
/// once a frame of its own and takes a press only as the one new button of a read.
const PRESS: Duration = Duration::from_millis(30);
const GAP: Duration = Duration::from_millis(15);
/// How long a step waits for the page to change before the next is tried.
const SETTLE: Duration = Duration::from_millis(300);
/// How long a press on Vehicles waits for 0.4.0's choice to change before it is taken as leading
/// nowhere (an edge of its grid).
const WALK_SETTLE: Duration = Duration::from_millis(140);
/// The most presses one L1 or R1 makes.
const MOST_STEPS: u32 = 8;
/// The most presses made to take 0.4.0 to one space, and to learn the grid while on the homes.
const MOST_WALK: u32 = 40;
/// How long a press made while 0.4.0 is taken to the card chosen waits for it to get there.
const HELD_PRESS: Duration = Duration::from_millis(1500);
const MOST_LEARN: u32 = 120;
/// A stick pushed this far is a D-pad press.
const STICK: i16 = 16_000;
/// A trigger pulled this far is pressed.
const TRIGGER: u8 = 128;

/// One read of the pad: XInput's buttons, triggers and left stick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    pub buttons: u16,
    pub lt: u8,
    pub rt: u8,
    pub lx: i16,
    pub ly: i16,
}

/// A press made for the page: its buttons and triggers, from when.
#[derive(Clone, Copy, Debug)]
struct Step {
    buttons: u16,
    lt: bool,
    rt: bool,
    from: Instant,
    /// Where the page was among the tabs when it was made.
    was: Option<usize>,
}

/// A press made on Vehicles: which, when, from which of 0.4.0's choices, and whether where it led
/// has been noted.
#[derive(Clone, Copy, Debug)]
struct WalkStep {
    way: u16,
    from: Instant,
    at: Option<Pick>,
    noted: bool,
}

#[derive(Debug, Default)]
pub struct Pad {
    held: u16,
    triggers: (bool, bool),
    /// The order button has the focus (on the listing cards).
    order: bool,
    /// The tab L1 or R1 is taking the page to, and how many presses it has made.
    target: Option<(usize, u32)>,
    step: Option<Step>,
    /// Presses of ours held a moment, then let go: a section's (L1, R1), or one held while 0.4.0
    /// was taken to its card (`held_press`).
    sections: Vec<(Instant, u16)>,
    /// Where the page put its choices as buttons (`paint::buttons`): line and middle across, each.
    pub layout: Vec<(usize, f32)>,
    /// The button up or down is taking the choice to, how many presses it has made, and the last.
    aim: Option<(usize, u32)>,
    aim_step: Option<Step>,
    /// The two columns' focus, on a page of two.
    cols: Option<Cols>,
    /// On Vehicles: where each press leads from each of 0.4.0's choices (`None`: off its grid), the
    /// space 0.4.0 is being taken to with the presses made, the last press, and the presses made
    /// learning the grid.
    ways: HashMap<(Pick, u16), Option<Pick>>,
    walk: Option<(Goal, u32)>,
    walk_step: Option<WalkStep>,
    learnt: u32,
    /// The ways learnt on each page left (Vehicles, 0.4.0's page of spaces for a car it moves), for
    /// when it is back.
    ways_kept: HashMap<String, (HashMap<(Pick, u16), Option<Pick>>, u32)>,
    /// A press of A, X or Y made while 0.4.0 was being taken to the card drawn chosen: given it
    /// once it is there (`HELD_PRESS`), when.
    held_press: Option<(Instant, u16)>,
    /// Buttons kept from 0.4.0 until let go (a press that was taken as another).
    mask: u16,
    /// What the last read's press did, for its sound (`take_cue`): sure where the pad itself moved
    /// something, else only if the page then changes (a press 0.4.0 was given).
    cue: Option<(Cue, bool)>,
}

/// 0.4.0's tab of Properties for each of rc25's first three: For sale is its second, Owned its first.
fn properties_tab(ours: usize) -> usize {
    match ours {
        0 => 1,
        1 => 0,
        _ => 2,
    }
}

/// Whether `page` is drawn as two columns: Vehicles, and a page of rows with sections down the left
/// (not a home's buttons, not the listing cards).
pub fn two_columns(page: &Page) -> bool {
    match &page.body {
        Body::Vehicles(groups) => !groups.is_empty(),
        Body::List { .. } => page.tabs.len() > 1 && !is_grid(page),
        _ => false,
    }
}

/// The card a D-pad press goes to on Vehicles from card `at` of block `block`, the blocks' cards
/// `lens` (`GRID_ACROSS` a line): left and right along the line, stopping at its ends; up and down
/// a line, on into the block above or below (empty ones passed by), to the line's last card where
/// it is shorter. `None`: nowhere.
fn stack_move(lens: &[usize], (block, at): (usize, usize), pressed: u16) -> Option<(usize, usize)> {
    let across = super::paint::GRID_ACROSS;
    let len = *lens.get(block)?;
    let col = at % across;
    let to = if pressed & LEFT != 0 {
        (col > 0).then(|| (block, at - 1))
    } else if pressed & RIGHT != 0 {
        (col + 1 < across && at + 1 < len).then_some((block, at + 1))
    } else if pressed & UP != 0 {
        match at.checked_sub(across) {
            Some(up) => Some((block, up)),
            None => (0..block).rev().find(|b| lens[*b] > 0).map(|b| (b, ((lens[b] - 1) / across * across + col).min(lens[b] - 1))),
        }
    } else if pressed & DOWN != 0 {
        if at / across + 1 < len.div_ceil(across) {
            Some((block, (at + across).min(len - 1)))
        } else {
            (block + 1..lens.len()).find(|b| lens[*b] > 0).map(|b| (b, col.min(lens[b] - 1)))
        }
    } else {
        None
    };
    to.filter(|t| *t != (block, at))
}

fn opposite(way: u16) -> u16 {
    match way {
        UP => DOWN,
        DOWN => UP,
        LEFT => RIGHT,
        _ => LEFT,
    }
}

impl Pad {
    /// Whether the order button has the focus (drawn so).
    pub fn order_focused(&self) -> bool {
        self.order
    }

    /// The tab L1 or R1 is taking the page to, while it is on the way.
    pub fn heading(&self) -> Option<usize> {
        self.target.map(|t| t.0)
    }

    /// The two columns' focus, as drawn.
    pub fn cols(&self) -> Option<Cols> {
        self.cols.clone()
    }

    /// Whether `page` is one 0.4.0 passes on the way to the button the D-pad chose (not the one
    /// chosen): drawn, it would show the light running through the row.
    pub fn passing_button(&self, page: &Page) -> bool {
        self.aim.is_some_and(|(to, _)| self.as_buttons(page).map(|b| b.0) != Some(to))
    }

    /// What the last read's press did, once: its cue, and whether it surely changed the page.
    pub fn take_cue(&mut self) -> Option<(Cue, bool)> {
        self.cue.take()
    }

    /// What 0.4.0 reads for `real`, with `page` the page it shows (`None`: its menu is not up).
    pub fn state(&mut self, real: State, page: Option<&Page>, now: Instant) -> State {
        self.cue = None;
        // The quick wheel is pointed at with the stick: 0.4.0's own.
        let page = page.filter(|p| !matches!(p.body, Body::Wheel(_)));
        let Some(page) = page else {
            forget_list();
            *self = Pad { held: real.buttons, triggers: (real.lt >= TRIGGER, real.rt >= TRIGGER), layout: std::mem::take(&mut self.layout), ..Pad::default() };
            return real;
        };
        // The stick as the D-pad.
        let mut buttons = real.buttons;
        if real.lx <= -STICK {
            buttons |= LEFT;
        } else if real.lx >= STICK {
            buttons |= RIGHT;
        }
        if real.ly >= STICK {
            buttons |= UP;
        } else if real.ly <= -STICK {
            buttons |= DOWN;
        }
        let pressed = buttons & !self.held;
        self.held = buttons;
        let triggers = (real.lt >= TRIGGER, real.rt >= TRIGGER);
        let pulled = (triggers.0 && !self.triggers.0, triggers.1 && !self.triggers.1);
        self.triggers = triggers;

        let tab = top_tab(page);
        // Where the page is for L1 and R1's presses: its tab, and whether it is the list itself.
        let place = tab.map(|t| t * 2 + usize::from(is_list(page)));
        if pressed & (LB | RB) != 0 {
            let n = TABS.len();
            let to = match (tab, pressed & RB != 0) {
                (Some(t), true) => (t + 1) % n,
                (Some(t), false) => (t + n - 1) % n,
                (None, true) => 0,
                (None, false) => n - 1,
            };
            self.target = Some((to, 0));
            self.order = false;
            self.cue = Some((Cue::Tab, true));
        }

        let mut out = State { buttons: buttons & !(LB | RB), lt: 0, rt: 0, lx: 0, ly: 0 };
        let vehicles = matches!(page.body, Body::Vehicles(_));
        if vehicles {
            note(page);
        }
        if is_grid(page) {
            self.cols = None;
            out.buttons &= !DPAD;
            if self.order {
                if pressed & DOWN != 0 {
                    self.order = false;
                    self.cue = Some((Cue::Move, true));
                }
                if buttons & A != 0 {
                    out.buttons = (out.buttons & !A) | Y;
                }
            } else {
                if pressed & UP != 0 && page.actions.iter().any(|a| a.label.starts_with("Sort")) {
                    self.order = true;
                    self.cue = Some((Cue::Move, true));
                }
                if pressed & (LEFT | RIGHT) != 0 {
                    self.cue = Some((Cue::Move, false));
                }
                if buttons & LEFT != 0 {
                    out.buttons |= UP;
                }
                if buttons & RIGHT != 0 {
                    out.buttons |= DOWN;
                }
            }
        } else if two_columns(page) && self.as_buttons(page).is_none() {
            self.order = false;
            self.aim = None;
            self.columns(page, pressed, &mut out, now);
            if pulled.0 {
                self.sections.push((now, LB));
            }
            if pulled.1 {
                self.sections.push((now, RB));
            }
        } else {
            self.order = false;
            self.cols = None;
            if let Some((at, rows)) = self.as_buttons(page) {
                out.buttons &= !DPAD;
                let layout = &self.layout[..rows];
                let (line, x) = layout[at];
                let to = if line == usize::MAX {
                    // On a choice not drawn (0.4.0's Go back): any way is to the first button.
                    if pressed & DPAD != 0 { layout.iter().position(|b| b.0 != usize::MAX) } else { None }
                } else if pressed & LEFT != 0 {
                    at.checked_sub(1).filter(|i| layout[*i].0 == line)
                } else if pressed & RIGHT != 0 {
                    Some(at + 1).filter(|i| *i < rows && layout[*i].0 == line)
                } else if pressed & UP != 0 {
                    line.checked_sub(1).and_then(|l| nearest(layout, l, x))
                } else if pressed & DOWN != 0 {
                    nearest(layout, line + 1, x)
                } else {
                    None
                };
                if let Some(i) = to {
                    self.aim = Some((i, 0));
                    self.cue = Some((Cue::Move, true));
                }
            } else {
                self.aim = None;
            }
            if pulled.0 {
                self.sections.push((now, LB));
            }
            if pulled.1 {
                self.sections.push((now, RB));
            }
        }
        if !vehicles {
            self.walk = None;
            self.walk_step = None;
        }

        self.mask &= buttons;
        out.buttons &= !self.mask;
        // A section press: held a moment, then let go.
        self.sections.retain(|(from, _)| now.saturating_duration_since(*from) < PRESS);
        for (_, b) in &self.sections {
            out.buttons |= b;
        }

        // L1 and R1: one press for 0.4.0 at a time towards the tab, each once the page shows the last.
        if let Some((to, made)) = self.target {
            if tab == Some(to) || made >= MOST_STEPS {
                self.target = None;
                self.step = None;
            } else if due(self.step, place, now) {
                // A page of one home opened from the wheel has no list to go back to.
                let (buttons, lt, rt) = toward(tab, to, is_list(page) || !came_from_list());
                self.step = Some(Step { buttons, lt, rt, from: now, was: place });
                self.target = Some((to, made + 1));
            }
        }
        // Up and down on the buttons: one press for 0.4.0 at a time towards the button.
        let chosen = self.as_buttons(page).map(|b| b.0);
        if let Some((to, made)) = self.aim {
            if chosen.is_none() || chosen == Some(to) || made >= MOST_STEPS || self.target.is_some() {
                self.aim = None;
            } else if due(self.aim_step, chosen, now) {
                let b = if Some(to) > chosen { DOWN } else { UP };
                self.aim_step = Some(Step { buttons: b, lt: false, rt: false, from: now, was: chosen });
                self.aim = Some((to, made + 1));
            }
        }
        if vehicles && self.target.is_none() {
            self.walk(page, now);
        }
        if let Some(s) = self.aim_step
            && now.saturating_duration_since(s.from) < PRESS
        {
            out.buttons |= s.buttons;
        }
        if let Some(s) = self.walk_step
            && now.saturating_duration_since(s.from) < PRESS
        {
            out.buttons |= s.way;
        }
        if let Some(s) = self.step
            && now.saturating_duration_since(s.from) < PRESS
        {
            out.buttons |= s.buttons;
            if s.lt {
                out.lt = 255;
            }
            if s.rt {
                out.rt = 255;
            }
        }
        // A press of the player's that 0.4.0 was given: its sound waits for the page to change.
        if self.cue.is_none() {
            let given = pressed & out.buttons;
            self.cue = if given & A != 0 || given & (X | Y) != 0 {
                Some((Cue::Select, false))
            } else if given & B != 0 {
                Some((Cue::Back, false))
            } else if given & DPAD != 0 || pulled.0 || pulled.1 {
                Some((Cue::Move, false))
            } else {
                None
            };
        }
        out
    }

    /// A page of two columns: the D-pad down the left one, A into the right one, B back out.
    fn columns(&mut self, page: &Page, pressed: u16, out: &mut State, now: Instant) {
        let vehicles = matches!(page.body, Body::Vehicles(_));
        if self.cols.as_ref().is_none_or(|c| c.page != page.title) {
            // A page come up: the left column has the focus (on Vehicles, All). 0.4.0's page of
            // spaces for a car it moves keeps the kind and has the spaces focused, on its choice,
            // with the car carried.
            // Back on Vehicles from it, the spaces keep the focus, on where the car went.
            let was = self.cols.as_ref().filter(|c| c.page == "Vehicles" || c.carried.is_some());
            let kind = was.map_or(0, |c| c.kind);
            let back = was.is_some_and(|c| c.carried.is_some()) && page.title == "Vehicles";
            let (group, row) = chosen_block(page, kind).unwrap_or((0, 0));
            let carried = moving(page).map(str::to_string);
            let left = self.cols.as_ref().map(|c| c.page.clone());
            self.cols = Some(if carried.is_some() || back {
                Cols { page: page.title.clone(), left: false, group, row, kind, carried }
            } else {
                Cols { page: page.title.clone(), left: true, ..Default::default() }
            });
            // The ways of the page left kept, and this one's taken up where it was learnt before.
            let (ways, learnt) = self.ways_kept.remove(&page.title).unwrap_or_default();
            let was = (std::mem::replace(&mut self.ways, ways), std::mem::replace(&mut self.learnt, learnt));
            if let Some(left) = left.filter(|_| !was.0.is_empty()) {
                self.ways_kept.insert(left, was);
            }
            self.walk = None;
            self.held_press = None;
        }
        let groups = page.tabs.len();
        let Some(c) = self.cols.as_mut() else { return };
        if c.left {
            out.buttons &= !DPAD;
            if vehicles {
                let was = c.kind;
                if pressed & UP != 0 {
                    c.kind = c.kind.saturating_sub(1);
                } else if pressed & DOWN != 0 && c.kind + 1 < KINDS.len() {
                    c.kind += 1;
                }
                if c.kind != was {
                    self.cue = Some((Cue::Move, true));
                }
                // What 0.4.0 has chosen is anywhere while it is learnt: its own buttons wait.
                out.buttons &= !(A | X | Y);
            } else {
                let at = page.tab.unwrap_or(0);
                if pressed & UP != 0 && at > 0 {
                    self.sections.push((now, LB));
                    self.cue = Some((Cue::Move, true));
                } else if pressed & DOWN != 0 && at + 1 < groups {
                    self.sections.push((now, RB));
                    self.cue = Some((Cue::Move, true));
                }
                out.buttons &= !A;
            }
            // Into the right column (on Vehicles, right too): there, where it has anything.
            let into = if vehicles { pressed & (A | RIGHT) != 0 && !blocks(page, c.kind).is_empty() } else { pressed & A != 0 };
            if into {
                c.left = false;
                c.row = 0;
                self.mask |= pressed & A;
                self.cue = Some((Cue::Select, true));
                if vehicles {
                    // On 0.4.0's choice where it is under this kind, else the first home's first space.
                    let (b, i) = chosen_block(page, c.kind).unwrap_or((0, 0));
                    (c.group, c.row) = (b, i);
                    self.walk = blocks(page, c.kind).get(b).and_then(|k| k.slots.get(i)).and_then(|s| s.to.clone()).map(|to| (to, 0));
                }
            }
        } else {
            // B goes back to the left column, unless 0.4.0 has something of its own under way
            // (no Back or Close among its actions: a car being moved).
            let own = page.actions.iter().any(|a| matches!(a.label.as_str(), "Back" | "Close"));
            if pressed & B != 0 && own {
                c.left = true;
                self.mask |= B;
                self.walk = None;
                self.cue = Some((Cue::Back, true));
                return;
            }
            if vehicles {
                out.buttons &= !DPAD;
                let blocks = blocks(page, c.kind);
                let lens: Vec<usize> = blocks.iter().map(|b| b.slots.len()).collect();
                c.group = c.group.min(lens.len().saturating_sub(1));
                c.row = c.row.min(lens.get(c.group).map_or(0, |l| l.saturating_sub(1)));
                if pressed & LEFT != 0 && c.row % super::paint::GRID_ACROSS == 0 && c.carried.is_none() {
                    // Left at a line's start: back to the kinds (not with a car carried).
                    c.left = true;
                    self.walk = None;
                    self.cue = Some((Cue::Back, true));
                    return;
                }
                // A car carried goes to 0.4.0's spaces only (not a mooring).
                let carried = c.carried.is_some();
                if let Some((b, r)) = stack_move(&lens, (c.group, c.row), pressed).filter(|&(b, r)| !carried || blocks.get(b).and_then(|k| k.slots.get(r)).is_some_and(|s| s.to.is_some())) {
                    (c.group, c.row) = (b, r);
                    self.cue = Some((Cue::Move, true));
                    self.held_press = None;
                    // A mooring is not 0.4.0's: it stays where it was.
                    if let Some(to) = blocks.get(b).and_then(|k| k.slots.get(r)).and_then(|s| s.to.clone()) {
                        self.walk = Some((to, 0));
                    }
                }
                // 0.4.0's buttons act on its own choice: one pressed meanwhile waits until it is the
                // one drawn, and is given it then.
                if self.walk.is_some() {
                    if pressed & (A | X | Y) != 0 {
                        self.held_press = Some((now, pressed & (A | X | Y)));
                    }
                    out.buttons &= !(A | X | Y);
                } else if let Some((at, buttons)) = self.held_press.take() {
                    let there = blocks.get(c.group).and_then(|k| k.slots.get(c.row)).and_then(|s| s.to.as_ref()).is_some_and(|to| at_goal(page, to));
                    if there && now.saturating_duration_since(at) < HELD_PRESS {
                        self.sections.push((now, buttons));
                    }
                }
            }
        }
    }

    /// On Vehicles: 0.4.0 taken a press at a time to the space chosen (or, with the homes focused,
    /// round its grid to learn it), noting where each press led.
    fn walk(&mut self, page: &Page, now: Instant) {
        let at = page.pick;
        if let Some(s) = self.walk_step.as_mut()
            && !s.noted
        {
            let age = now.saturating_duration_since(s.from);
            if age < PRESS + GAP || (at == s.at && age < WALK_SETTLE) {
                return;
            }
            s.noted = true;
            if let Some(from) = s.at {
                self.ways.insert((from, s.way), at);
            }
        }
        if let Some((goal, made)) = &self.walk
            && (at_goal(page, goal) || *made >= MOST_WALK)
        {
            self.walk = None;
        }
        let way = match at {
            // Off the grid (a press led out of it): straight back.
            None => match self.walk_step {
                Some(WalkStep { at: Some(_), way, .. }) => Some(opposite(way)),
                _ => None,
            },
            Some(at) => {
                if let Some((goal, _)) = &self.walk {
                    let goal = goal.clone();
                    let way = self.route(at, |p| goal_pick(&goal) == Some(p)).or_else(|| self.unknown(at));
                    if way.is_none() {
                        self.walk = None;
                    }
                    way
                } else if self.cols.as_ref().is_some_and(|c| c.left) && self.learnt < MOST_LEARN {
                    self.unknown(at)
                } else {
                    None
                }
            }
        };
        let Some(way) = way else { return };
        if self.walk_step.is_some_and(|s| s.at.is_none() && at.is_none()) {
            // Back from off the grid made once already.
            return;
        }
        match &mut self.walk {
            Some((_, made)) => *made += 1,
            None => self.learnt += 1,
        }
        self.walk_step = Some(WalkStep { way, from: now, at, noted: false });
    }

    /// The first press of the shortest way known from `from` to a choice `is`.
    fn route(&self, from: Pick, is: impl Fn(Pick) -> bool) -> Option<u16> {
        if is(from) {
            return None;
        }
        let mut first: HashMap<Pick, u16> = HashMap::new();
        let mut queue = VecDeque::from([from]);
        first.insert(from, 0);
        while let Some(p) = queue.pop_front() {
            for way in WAYS {
                let Some(Some(next)) = self.ways.get(&(p, way)) else { continue };
                if first.contains_key(next) {
                    continue;
                }
                let w = if p == from { way } else { first[&p] };
                if is(*next) {
                    return Some(w);
                }
                first.insert(*next, w);
                queue.push_back(*next);
            }
        }
        None
    }

    /// The first press towards the nearest press not made yet (from `from` itself, or from a
    /// choice reached by the ways known).
    fn unknown(&self, from: Pick) -> Option<u16> {
        let open = |p: Pick| WAYS.into_iter().find(|w| !self.ways.contains_key(&(p, *w)));
        if let Some(w) = open(from) {
            return Some(w);
        }
        self.route(from, |p| open(p).is_some())
    }

    /// The chosen button and how many there are, where the page shows its choices as buttons.
    fn as_buttons(&self, page: &Page) -> Option<(usize, usize)> {
        let Body::List { rows, chosen: Some(at), .. } = &page.body else { return None };
        (!rows.is_empty() && self.layout.len() == rows.len() && *at < rows.len()).then_some((*at, rows.len()))
    }
}

/// Whether the next press is due after `last`: the last let go, and the page has shown it (`now`
/// where `was` differs) or had long enough to.
fn due(last: Option<Step>, now_at: Option<usize>, now: Instant) -> bool {
    match last {
        None => true,
        Some(s) => {
            let age = now.saturating_duration_since(s.from);
            age >= PRESS + GAP && (now_at != s.was || age >= SETTLE)
        }
    }
}

/// The button of line `line` nearest across to `x`.
fn nearest(layout: &[(usize, f32)], line: usize, x: f32) -> Option<usize> {
    layout
        .iter()
        .enumerate()
        .filter(|(_, b)| b.0 == line)
        .min_by(|a, b| (a.1.1 - x).abs().total_cmp(&(b.1.1 - x).abs()))
        .map(|(i, _)| i)
}

/// The press that takes 0.4.0 from tab `from` towards `to`: from a page of one home, car or listing
/// (not the `list` itself), B back to its list first (its LB, RB and triggers do nothing there);
/// LB/RB within Properties, LT/RT between its icons (where you are, Properties, Vehicles, Settings).
fn toward(from: Option<usize>, to: usize, list: bool) -> (u16, bool, bool) {
    // The icon each of rc25's tabs is under.
    let icon = |t: usize| match t {
        0..=2 => 1,
        3 => 2,
        _ => 3,
    };
    match from {
        Some(_) if !list => (B, false, false),
        Some(f) if icon(f) == icon(to) => {
            if properties_tab(to) > properties_tab(f) { (RB, false, false) } else { (LB, false, false) }
        }
        Some(f) if icon(to) > icon(f) => (0, false, true),
        Some(_) => (0, true, false),
        // Where you are (or a page within one): Properties is the next icon.
        None => (0, false, true),
    }
}

#[cfg(test)]
mod tests {
    use super::super::Card;
    use super::*;
    use std::collections::HashMap;

    fn properties(tab: usize) -> Page {
        Page {
            title: "Properties".into(),
            tabs: vec!["Owned".into(), "For sale".into(), "Garages".into()],
            tab: Some(tab),
            actions: vec![super::super::Action { label: "Sort: Nearest".into(), key: "Y".into() }],
            card: Some(Card::default()),
            body: Body::List { notes: vec![], rows: vec![], chosen: None },
            ..Page::default()
        }
    }

    fn named(title: &str) -> Page {
        Page { title: title.into(), body: Body::List { notes: vec![], rows: vec![], chosen: None }, ..Page::default() }
    }

    fn press(b: u16) -> State {
        State { buttons: b, ..State::default() }
    }

    #[test]
    fn r1_from_listings_presses_lb_to_my_homes_then_stops() {
        let mut pad = Pad::default();
        let t = Instant::now();
        let for_sale = properties(1);
        let out = pad.state(press(RB), Some(&for_sale), t);
        // For sale is 0.4.0's second tab and Owned its first: LB, not RB.
        assert_eq!(out.buttons & (LB | RB), LB);
        let owned = properties(0);
        let out = pad.state(press(0), Some(&owned), t + Duration::from_millis(200));
        assert_eq!(out.buttons & (LB | RB), 0);
        assert!(pad.target.is_none());
    }

    #[test]
    fn r1_from_garages_pulls_rt_for_vehicles() {
        let mut pad = Pad::default();
        let t = Instant::now();
        let out = pad.state(press(RB), Some(&properties(2)), t);
        assert_eq!((out.lt, out.rt), (0, 255));
        assert_eq!(out.buttons & (LB | RB), 0);
    }

    #[test]
    fn l1_from_vehicles_to_garages_waits_for_the_page_between_presses() {
        let mut pad = Pad::default();
        let t = Instant::now();
        let vehicles = named("Vehicles");
        let out = pad.state(press(LB), Some(&vehicles), t);
        assert_eq!(out.lt, 255);
        // Properties came up on For sale: RB on to Garages, only after the gap.
        let for_sale = properties(1);
        let out = pad.state(press(0), Some(&for_sale), t + Duration::from_millis(20));
        assert_eq!(out.buttons & RB, 0);
        let out = pad.state(press(0), Some(&for_sale), t + Duration::from_millis(50));
        assert_eq!(out.buttons & (LB | RB), RB);
        let out = pad.state(press(0), Some(&properties(2)), t + Duration::from_millis(600));
        assert_eq!(out.buttons & (LB | RB), 0);
        assert!(pad.target.is_none());
    }

    #[test]
    fn r1_on_settings_goes_round_to_listings() {
        let mut pad = Pad::default();
        let t = Instant::now();
        pad.state(press(RB), Some(&named("Settings")), t);
        assert_eq!(pad.target.map(|t| t.0), Some(0));
    }

    #[test]
    fn the_cards_go_along_the_row_and_up_to_the_order_button() {
        let mut pad = Pad::default();
        let t = Instant::now();
        let p = properties(1);
        assert_eq!(pad.state(press(RIGHT), Some(&p), t).buttons & DPAD, DOWN);
        assert_eq!(pad.state(press(LEFT), Some(&p), t).buttons & DPAD, UP);
        assert_eq!(pad.state(press(UP), Some(&p), t).buttons & DPAD, 0);
        assert!(pad.order_focused());
        assert_eq!(pad.state(press(A), Some(&p), t).buttons & (A | Y), Y);
        pad.state(press(DOWN), Some(&p), t);
        assert!(!pad.order_focused());
    }

    #[test]
    fn l2_and_r2_change_a_section_elsewhere() {
        let mut pad = Pad::default();
        let t = Instant::now();
        let s = named("Settings");
        let out = pad.state(State { rt: 255, ..State::default() }, Some(&s), t);
        assert_eq!(out.buttons & (LB | RB), RB);
        assert_eq!(out.rt, 0);
        let out = pad.state(State { rt: 255, ..State::default() }, Some(&s), t + Duration::from_millis(80));
        assert_eq!(out.buttons & (LB | RB), 0);
    }

    fn home(chosen: usize) -> Page {
        let row = |l: &str| super::super::Row { label: l.into(), ..Default::default() };
        Page {
            title: "Hamlet Cottage".into(),
            body: Body::List { notes: vec![], rows: vec![row("Set as waypoint"), row("Parking"), row("Pets"), row("Decorate")], chosen: Some(chosen) },
            ..Page::default()
        }
    }

    #[test]
    fn the_buttons_of_a_home_go_by_the_rows_drawn() {
        let mut pad = Pad::default();
        // Three on the top line, the fourth under the first.
        pad.layout = vec![(0, 400.0), (0, 880.0), (0, 1200.0), (1, 270.0)];
        let t = Instant::now();
        assert_eq!(pad.state(press(RIGHT), Some(&home(0)), t).buttons & DPAD, DOWN);
        pad.state(press(0), Some(&home(1)), t + Duration::from_millis(10));
        // Down from Parking: to Decorate, three of 0.4.0's downs, each once the page has moved.
        let ms = |m| t + Duration::from_millis(m);
        // (Right's own press made, the next waits its gap.)
        assert_eq!(pad.state(press(DOWN), Some(&home(1)), ms(50)).buttons & DPAD, DOWN);
        assert_eq!(pad.state(press(0), Some(&home(1)), ms(70)).buttons & DPAD, DOWN);
        assert_eq!(pad.state(press(0), Some(&home(2)), ms(85)).buttons & DPAD, 0);
        // Pages on the way are passed, not drawn; the one aimed at is drawn.
        assert!(pad.passing_button(&home(2)));
        assert!(!pad.passing_button(&home(3)));
        assert_eq!(pad.state(press(0), Some(&home(2)), ms(100)).buttons & DPAD, DOWN);
        assert_eq!(pad.state(press(0), Some(&home(3)), ms(180)).buttons & DPAD, 0);
        assert!(pad.aim.is_none());
        assert!(!pad.passing_button(&home(3)));
        // Up from Decorate: Set as waypoint, the nearest across.
        pad.state(press(UP), Some(&home(3)), ms(430));
        assert_eq!(pad.aim.map(|a| a.0), Some(0));
    }

    #[test]
    fn the_vehicles_list_goes_along_its_lines_and_on_from_home_to_home() {
        let across = super::super::paint::GRID_ACROSS;
        // Three homes: one of a line and a short one, none, two cards.
        let lens = [across + 2, 0, 2];
        assert_eq!(stack_move(&lens, (0, 0), RIGHT), Some((0, 1)));
        assert_eq!(stack_move(&lens, (0, across - 1), RIGHT), None);
        assert_eq!(stack_move(&lens, (0, 0), LEFT), None);
        assert_eq!(stack_move(&lens, (0, across - 1), DOWN), Some((0, across + 1)));
        assert_eq!(stack_move(&lens, (0, across + 1), UP), Some((0, 1)));
        // Down from the last line into the next home with cards, the empty one passed by.
        assert_eq!(stack_move(&lens, (0, across + 1), DOWN), Some((2, 1)));
        assert_eq!(stack_move(&lens, (0, across), DOWN), Some((2, 0)));
        // Up from a home's first line into the last line of the one above.
        assert_eq!(stack_move(&lens, (2, 1), UP), Some((0, across + 1)));
        assert_eq!(stack_move(&lens, (2, 0), UP), Some((0, across)));
        assert_eq!(stack_move(&lens, (2, 1), DOWN), None);
        assert_eq!(stack_move(&lens, (0, 0), UP), None);
    }

    #[test]
    fn left_and_right_stay_on_their_row_and_go_back_is_no_button() {
        let mut pad = Pad::default();
        // Claim keys and Set as waypoint on the top row, 0.4.0's Go back not drawn.
        pad.layout = vec![(0, 300.0), (0, 800.0), (usize::MAX, 0.0)];
        let t = Instant::now();
        let ms = |m| t + Duration::from_millis(m);
        let row = |l: &str| super::super::Row { label: l.into(), ..Default::default() };
        let page = |c| Page {
            title: "9th Ave House".into(),
            body: Body::List { notes: vec![], rows: vec![row("Claim keys"), row("Set as waypoint"), row("Go back")], chosen: Some(c) },
            ..Page::default()
        };
        // Right from the row's last: nothing (not on to Go back).
        assert_eq!(pad.state(press(RIGHT), Some(&page(1)), t).buttons & DPAD, 0);
        assert!(pad.aim.is_none());
        // Left: one of 0.4.0's ups.
        assert_eq!(pad.state(press(LEFT), Some(&page(1)), ms(100)).buttons & DPAD, UP);
        // From Go back (chosen by 0.4.0 itself), any way is to the first button.
        pad.state(press(0), Some(&page(0)), ms(200));
        pad.state(press(DOWN), Some(&page(2)), ms(300));
        assert_eq!(pad.aim.map(|a| a.0), Some(0));
    }

    #[test]
    fn r1_from_a_home_s_page_goes_back_to_the_list_first() {
        let mut pad = Pad::default();
        let t = Instant::now();
        let card = super::super::Card { name: "Hamlet Cottage".into(), ..Default::default() };
        let home = Page { title: "Hamlet Cottage".into(), card: Some(card), body: Body::List { notes: vec![], rows: vec![], chosen: None }, ..Page::default() };
        // Come from the list (Owned).
        pad.state(press(0), Some(&properties(0)), t);
        let out = pad.state(press(RB), Some(&home), t);
        assert_eq!(out.buttons & (B | LB | RB), B);
        // Back on the list (Owned), RB on to Garages, without waiting out the settle time.
        let out = pad.state(press(0), Some(&properties(0)), t + Duration::from_millis(60));
        assert_eq!(out.buttons & (B | LB | RB), RB);
    }

    fn settings(tab: usize, c: usize) -> Page {
        let row = super::super::Row::default();
        Page {
            title: "Settings".into(),
            tabs: vec!["General".into(), "Parking".into(), "Economy".into()],
            tab: Some(tab),
            actions: vec![super::super::Action { label: "Back".into(), key: "B".into() }],
            body: Body::List { notes: vec![], rows: vec![row.clone(), row.clone()], chosen: Some(c) },
            ..Page::default()
        }
    }

    #[test]
    fn settings_go_down_the_sections_then_into_one_and_back_out() {
        let mut pad = Pad::default();
        let t = Instant::now();
        let ms = |m| t + Duration::from_millis(m);
        // The sections have the focus: down is the next section (0.4.0's RB), not a row.
        let out = pad.state(press(DOWN), Some(&settings(0, 0)), t);
        assert_eq!(out.buttons & (DOWN | RB), RB);
        assert!(pad.cols().is_some_and(|c| c.left));
        // Up on the first section: nothing.
        pad.state(press(0), Some(&settings(0, 0)), ms(40));
        assert_eq!(pad.state(press(UP), Some(&settings(0, 0)), ms(80)).buttons & (UP | LB), 0);
        // A goes into the section; 0.4.0 has none of it.
        pad.state(press(0), Some(&settings(1, 0)), ms(120));
        assert_eq!(pad.state(press(A), Some(&settings(1, 0)), ms(160)).buttons & A, 0);
        assert!(pad.cols().is_some_and(|c| !c.left));
        // The rows are 0.4.0's: down and A are its own.
        pad.state(press(0), Some(&settings(1, 0)), ms(200));
        assert_eq!(pad.state(press(DOWN), Some(&settings(1, 0)), ms(240)).buttons & (DOWN | RB), DOWN);
        pad.state(press(0), Some(&settings(1, 1)), ms(280));
        assert_eq!(pad.state(press(A), Some(&settings(1, 1)), ms(320)).buttons & A, A);
        // B back out to the sections, kept from 0.4.0 while held; then B is 0.4.0's.
        pad.state(press(0), Some(&settings(1, 1)), ms(360));
        assert_eq!(pad.state(press(B), Some(&settings(1, 1)), ms(400)).buttons & B, 0);
        assert_eq!(pad.state(press(B), Some(&settings(1, 1)), ms(440)).buttons & B, 0);
        assert!(pad.cols().is_some_and(|c| c.left));
        pad.state(press(0), Some(&settings(1, 1)), ms(480));
        assert_eq!(pad.state(press(B), Some(&settings(1, 1)), ms(520)).buttons & B, B);
    }

    #[test]
    fn a_press_sounds_only_when_it_does_something() {
        let mut pad = Pad::default();
        let t = Instant::now();
        let ms = |m| t + Duration::from_millis(m);
        let mut cue = |b: u16, page: Page, at: u64| {
            pad.state(press(0), Some(&page), ms(at));
            pad.state(press(b), Some(&page), ms(at + 40));
            pad.take_cue()
        };
        // Down the sections: a move the pad made itself.
        assert_eq!(cue(DOWN, settings(0, 0), 0), Some((Cue::Move, true)));
        // Up on the first section goes nowhere: quiet.
        assert_eq!(cue(UP, settings(0, 0), 100), None);
        // Into the section, then a row's change is 0.4.0's: heard once its page changes.
        assert_eq!(cue(A, settings(1, 0), 200), Some((Cue::Select, true)));
        assert_eq!(cue(DOWN, settings(1, 0), 300), Some((Cue::Move, false)));
        assert_eq!(cue(B, settings(1, 1), 400), Some((Cue::Back, true)));
        // L1 and R1: a tab.
        assert_eq!(cue(RB, settings(1, 1), 500), Some((Cue::Tab, true)));
        // Nothing pressed: nothing.
        assert_eq!(cue(0, settings(1, 1), 600), None);
    }

    /// 0.4.0's Vehicles, played: its choice moves with each new direction pressed, by `moves`.
    struct Grid {
        at: u64,
        last: u16,
        moves: HashMap<(u64, u16), u64>,
        names: HashMap<u64, &'static str>,
        groups: Vec<super::super::Group>,
        /// 0.4.0 moving a car, on its page of spaces for it ("Move <car>", A puts it down there, B
        /// cancels): started by A when `moves_on_a`.
        moving: Option<&'static str>,
        moves_on_a: bool,
        last_a: u16,
    }

    impl Grid {
        fn page(&self) -> Page {
            Page {
                title: self.moving.map_or("Vehicles".into(), |name| format!("Move {name}")),
                chosen: self.names[&self.at].into(),
                help: "Impounded".into(),
                pick: Some(Pick::Car(self.at)),
                actions: if self.moving.is_some() {
                    vec![super::super::Action { label: "Put it here".into(), key: "A".into() }, super::super::Action { label: "Cancel".into(), key: "B".into() }]
                } else {
                    vec![super::super::Action { label: "Move".into(), key: "A".into() }, super::super::Action { label: "Back".into(), key: "B".into() }]
                },
                body: Body::Vehicles(self.groups.clone()),
                ..Page::default()
            }
        }

        /// The pad over `ms` milliseconds a frame each 10, `input` held the first `held` of them.
        fn play(&mut self, pad: &mut Pad, t: &mut Instant, ms: u64, input: u16, held: u64) -> u16 {
            let mut seen = 0;
            for f in 0..ms / 10 {
                let b = if f * 10 < held { input } else { 0 };
                let out = pad.state(press(b), Some(&self.page()), *t);
                let new = out.buttons & !self.last & DPAD;
                self.last = out.buttons;
                seen |= out.buttons;
                if new != 0 && let Some(to) = self.moves.get(&(self.at, new)) {
                    self.at = *to;
                }
                // A reaching 0.4.0 starts its move, or puts the car down; B cancels it.
                let new = out.buttons & !self.last_a;
                if new & A != 0 && self.moves_on_a {
                    self.moving = match self.moving {
                        None => Some(self.names[&self.at]),
                        Some(_) => None,
                    };
                } else if new & B != 0 {
                    self.moving = None;
                }
                self.last_a = out.buttons;
                *t += Duration::from_millis(10);
            }
            seen
        }
    }

    #[test]
    fn a_car_is_carried_on_0_4_0_s_page_of_spaces_and_put_down_or_left() {
        use super::super::Group;
        let (a, b) = (110, 111);
        let mut grid = Grid {
            at: a,
            last: 0,
            moves: HashMap::from([((a, DOWN), b), ((b, UP), a)]),
            names: HashMap::from([(a, "Carry Car A"), (b, "Carry Car B")]),
            groups: vec![Group { name: "Carry Elsewhere".into(), count: "2".into(), cars: vec![("Carry Car A".into(), "Impounded".into()), ("Carry Car B".into(), "Impounded".into())] }],
            moving: None,
            moves_on_a: true,
            last_a: 0,
        };
        let mut pad = Pad::default();
        let mut t = Instant::now();
        grid.play(&mut pad, &mut t, 3000, 0, 0);
        grid.play(&mut pad, &mut t, 600, A, 30);
        assert_eq!(pad.cols().map(|c| (c.left, c.carried.clone())), Some((false, None)));
        let picked = grid.names[&grid.at];
        // A on the car: 0.4.0's page of spaces for it, the spaces focused and the car carried.
        grid.play(&mut pad, &mut t, 300, A, 30);
        assert_eq!(grid.moving, Some(picked));
        assert_eq!(pad.cols().map(|c| (c.left, c.carried.clone())), Some((false, Some(picked.to_string()))));
        // Left takes it along the line (0.4.0's choice walked there), and at the line's start it
        // stays on the spaces, carried.
        grid.play(&mut pad, &mut t, 1500, LEFT, 30);
        assert_eq!(pad.cols().map(|c| (c.left, c.row)), Some((false, 0)));
        assert_eq!(grid.at, a);
        grid.play(&mut pad, &mut t, 300, LEFT, 30);
        assert_eq!(pad.cols().map(|c| (c.left, c.carried.clone())), Some((false, Some(picked.to_string()))));
        // A puts it down: Vehicles again, its spaces still focused.
        grid.play(&mut pad, &mut t, 300, A, 30);
        assert_eq!(grid.moving, None);
        assert_eq!(pad.cols().map(|c| (c.page.clone(), c.left, c.carried.clone())), Some(("Vehicles".to_string(), false, None)));
        // Picked up again, B is 0.4.0's Cancel: it is left where it was.
        grid.play(&mut pad, &mut t, 300, A, 30);
        assert!(grid.moving.is_some());
        grid.play(&mut pad, &mut t, 300, B, 30);
        assert_eq!(grid.moving, None);
        assert_eq!(pad.cols().map(|c| (c.left, c.carried.clone())), Some((false, None)));
    }

    #[test]
    fn a_press_made_on_the_way_to_a_card_is_given_once_0_4_0_is_there() {
        use super::super::Group;
        let (a, b, c) = (120, 121, 122);
        let mut grid = Grid {
            at: a,
            last: 0,
            moves: HashMap::from([((a, RIGHT), b), ((b, LEFT), a), ((b, RIGHT), c), ((c, LEFT), b)]),
            names: HashMap::from([(a, "Held Car A"), (b, "Held Car B"), (c, "Held Car C")]),
            groups: vec![Group { name: "Held Elsewhere".into(), count: "3".into(), cars: vec![("Held Car A".into(), "Impounded".into()), ("Held Car B".into(), "Impounded".into()), ("Held Car C".into(), "Impounded".into())] }],
            moving: None,
            moves_on_a: true,
            last_a: 0,
        };
        let mut pad = Pad::default();
        let mut t = Instant::now();
        grid.play(&mut pad, &mut t, 3000, 0, 0);
        grid.play(&mut pad, &mut t, 600, A, 30);
        // Back on the first car, then right twice and A at once: 0.4.0 is still on its way.
        while pad.cols().is_some_and(|c| c.row > 0) {
            grid.play(&mut pad, &mut t, 1500, LEFT, 30);
        }
        assert_eq!(pad.cols().map(|c| (c.left, c.row)), Some((false, 0)));
        assert_eq!(grid.at, a);
        grid.play(&mut pad, &mut t, 60, RIGHT, 30);
        grid.play(&mut pad, &mut t, 60, RIGHT, 30);
        grid.play(&mut pad, &mut t, 1500, A, 30);
        assert_eq!(pad.cols().map(|c| c.row), Some(2));
        assert_eq!(grid.moving, Some("Held Car C"), "A given on the card drawn chosen");
    }

    #[test]
    fn vehicles_go_home_by_home_then_into_one_and_find_its_cars_in_0_4_0_s_grid() {
        use super::super::Group;
        // Indices of these tests' own (the model's tests note others).
        let (a, b, c) = (100, 101, 102);
        let mut moves = HashMap::new();
        // 0.4.0 goes A, C, B down and back up; left and right go nowhere.
        moves.insert((a, DOWN), c);
        moves.insert((c, DOWN), b);
        moves.insert((b, UP), c);
        moves.insert((c, UP), a);
        let mut grid = Grid {
            at: a,
            last: 0,
            moves,
            names: HashMap::from([(a, "Pad Car A"), (b, "Pad Car B"), (c, "Pad Car C")]),
            groups: vec![
                Group { name: "Pad Elsewhere".into(), count: "2".into(), cars: vec![("Pad Car A".into(), "Impounded".into()), ("Pad Car B".into(), "Impounded".into())] },
                Group { name: "Pad Nowhere".into(), count: "1".into(), cars: vec![("Pad Car C".into(), "Impounded".into())] },
            ],
            moving: None,
            moves_on_a: false,
            last_a: 0,
        };
        let mut pad = Pad::default();
        let mut t = Instant::now();
        // On the homes: 0.4.0's own buttons wait, and its grid is learnt meanwhile.
        let seen = grid.play(&mut pad, &mut t, 100, A | X, 0);
        assert_eq!(seen & (A | X), 0);
        grid.play(&mut pad, &mut t, 3000, 0, 0);
        assert!(pad.learnt > 0 && pad.learnt <= MOST_LEARN);
        assert_eq!(pad.ways.len(), 12, "every way from every car learnt");
        // Down and up the kinds, then A into All: on 0.4.0's choice as learning left it.
        grid.play(&mut pad, &mut t, 60, DOWN, 30);
        assert_eq!(pad.cols().map(|c| (c.left, c.kind)), Some((true, 1)));
        grid.play(&mut pad, &mut t, 60, UP, 30);
        let (group, row) = [(a, (0, 0)), (b, (0, 1)), (c, (1, 0))].into_iter().find(|x| x.0 == grid.at).map(|x| x.1).unwrap();
        grid.play(&mut pad, &mut t, 600, A, 30);
        assert_eq!(pad.cols().map(|c| (c.left, c.kind, c.group, c.row)), Some((false, 0, group, row)));
        if group == 1 {
            grid.play(&mut pad, &mut t, 600, UP, 30);
        }
        // Down from the first home's last line into the second home: 0.4.0 taken to its car.
        grid.play(&mut pad, &mut t, 600, DOWN, 30);
        assert_eq!(pad.cols().map(|c| (c.group, c.row)), Some((1, 0)));
        assert_eq!(grid.at, c);
        assert!(pad.walk.is_none());
        // B back to the kinds, kept from 0.4.0.
        let seen = grid.play(&mut pad, &mut t, 60, B, 30);
        assert_eq!(seen & B, 0);
        assert!(pad.cols().is_some_and(|c| c.left));
        // In again (with right), on C; up to the first home, A, two of 0.4.0's ups away.
        grid.play(&mut pad, &mut t, 60, RIGHT, 30);
        assert_eq!(pad.cols().map(|c| (c.left, c.group)), Some((false, 1)));
        grid.play(&mut pad, &mut t, 600, UP, 30);
        assert_eq!(grid.at, a);
        // Right to its second card, B: 0.4.0 goes by C. Left twice: back to the kinds.
        grid.play(&mut pad, &mut t, 600, RIGHT, 30);
        assert_eq!(pad.cols().map(|c| c.row), Some(1));
        assert_eq!(grid.at, b);
        grid.play(&mut pad, &mut t, 60, LEFT, 30);
        grid.play(&mut pad, &mut t, 60, LEFT, 30);
        assert!(pad.cols().is_some_and(|c| c.left));
    }

    #[test]
    fn closed_the_pad_is_as_it_is() {
        let mut pad = Pad::default();
        let s = State { buttons: LB | A, lt: 200, rt: 0, lx: 3000, ly: -20000 };
        assert_eq!(pad.state(s, None, Instant::now()), s);
    }
}
