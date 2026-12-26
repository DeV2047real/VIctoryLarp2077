//! rc25's pad, over 0.4.0's menu. While 0.4.0's menu is up, what its XInput reads is reshaped so
//! that the page drawn with rc25's look (`paint`) answers the pad the way rc25's did:
//! - L1 and R1 go along rc25's tabs (Listings, My homes, Garages, Vehicles, Settings, and round): the
//!   presses 0.4.0 needs to get there (LB/RB for the tabs of Properties, LT/RT for its icons) are made
//!   one at a time, each after the page shows the last one's effect.
//! - On the listing cards the D-pad goes along the row (left and right, which 0.4.0 has as up and
//!   down); up leaves the cards for the order button, where A sorts (0.4.0's Y), and down comes back.
//! - Elsewhere L2 and R2 change the section (0.4.0's LB and RB): Settings' tabs, a pet's Indoors/Yard.
//! - The left stick acts as the D-pad, so it cannot take 0.4.0 elsewhere.

use super::{is_grid, top_tab, Page, TABS};
#[cfg(test)]
use super::Body;
use std::time::{Duration, Instant};

pub const UP: u16 = 0x0001;
pub const DOWN: u16 = 0x0002;
pub const LEFT: u16 = 0x0004;
pub const RIGHT: u16 = 0x0008;
pub const LB: u16 = 0x0100;
pub const RB: u16 = 0x0200;
pub const A: u16 = 0x1000;
pub const Y: u16 = 0x8000;
const DPAD: u16 = UP | DOWN | LEFT | RIGHT;

/// How long a press made for the page is held, and the gap after it: 0.4.0's menu reads the pad
/// once a frame of its own and takes a press only as the one new button of a read.
const PRESS: Duration = Duration::from_millis(120);
const GAP: Duration = Duration::from_millis(120);
/// How long a step waits for the page to change before the next is tried.
const SETTLE: Duration = Duration::from_millis(600);
/// The most presses one L1 or R1 makes.
const MOST_STEPS: u32 = 8;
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

#[derive(Debug, Default)]
pub struct Pad {
    held: u16,
    triggers: (bool, bool),
    /// The order button has the focus (on the listing cards).
    order: bool,
    /// The tab L1 or R1 is taking the page to, and how many presses it has made.
    target: Option<(usize, u32)>,
    step: Option<Step>,
    sections: Vec<(Instant, u16)>,
}

/// 0.4.0's tab of Properties for each of rc25's first three: For sale is its second, Owned its first.
fn properties_tab(ours: usize) -> usize {
    match ours {
        0 => 1,
        1 => 0,
        _ => 2,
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

    /// What 0.4.0 reads for `real`, with `page` the page it shows (`None`: its menu is not up).
    pub fn state(&mut self, real: State, page: Option<&Page>, now: Instant) -> State {
        // The quick wheel is pointed at with the stick: 0.4.0's own.
        let page = page.filter(|p| !matches!(p.body, super::Body::Wheel(_)));
        let Some(page) = page else {
            *self = Pad { held: real.buttons, triggers: (real.lt >= TRIGGER, real.rt >= TRIGGER), ..Pad::default() };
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
        }

        let mut out = State { buttons: buttons & !(LB | RB), lt: 0, rt: 0, lx: 0, ly: 0 };
        if is_grid(page) {
            out.buttons &= !DPAD;
            if self.order {
                if pressed & DOWN != 0 {
                    self.order = false;
                }
                if buttons & A != 0 {
                    out.buttons = (out.buttons & !A) | Y;
                }
            } else {
                if pressed & UP != 0 && page.actions.iter().any(|a| a.label.starts_with("Sort")) {
                    self.order = true;
                }
                if buttons & LEFT != 0 {
                    out.buttons |= UP;
                }
                if buttons & RIGHT != 0 {
                    out.buttons |= DOWN;
                }
            }
        } else {
            self.order = false;
            if pulled.0 {
                self.sections.push((now, LB));
            }
            if pulled.1 {
                self.sections.push((now, RB));
            }
        }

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
            } else {
                let due = match self.step {
                    None => true,
                    Some(s) => {
                        let age = now.saturating_duration_since(s.from);
                        age >= PRESS + GAP && (tab != s.was || age >= SETTLE)
                    }
                };
                if due {
                    let (buttons, lt, rt) = toward(tab, to);
                    self.step = Some(Step { buttons, lt, rt, from: now, was: tab });
                    self.target = Some((to, made + 1));
                }
            }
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
        out
    }
}

/// The press that takes 0.4.0 from tab `from` towards `to`: LB/RB within Properties, LT/RT between
/// its icons (where you are, Properties, Vehicles, Settings).
fn toward(from: Option<usize>, to: usize) -> (u16, bool, bool) {
    // The icon each of rc25's tabs is under.
    let icon = |t: usize| match t {
        0..=2 => 1,
        3 => 2,
        _ => 3,
    };
    match from {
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
        let out = pad.state(press(0), Some(&for_sale), t + Duration::from_millis(130));
        assert_eq!(out.buttons & RB, 0);
        let out = pad.state(press(0), Some(&for_sale), t + Duration::from_millis(250));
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
        let out = pad.state(State { rt: 255, ..State::default() }, Some(&s), t + Duration::from_millis(130));
        assert_eq!(out.buttons & (LB | RB), 0);
    }

    #[test]
    fn closed_the_pad_is_as_it_is() {
        let mut pad = Pad::default();
        let s = State { buttons: LB | A, lt: 200, rt: 0, lx: 3000, ly: -20000 };
        assert_eq!(pad.state(s, None, Instant::now()), s);
    }
}
