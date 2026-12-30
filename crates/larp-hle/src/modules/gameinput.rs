//! `gameinput.dll`: input devices from the host. Gamepads (host slots 0-3)
//! come from SDL3 when its DLL is there and starts (`sdl`: XInput's pads
//! and the DualShock 4 and DualSense too), else from XInput (`host`);
//! while none is connected, the keyboard drives one
//! stand-in gamepad (`FALLBACK_BUTTONS`). The keyboard is a device of its own
//! too. A poll thread turns host state into readings (a new one per change)
//! and runs device callbacks on connect and disconnect. `LARP_INPUT_SCRIPT`
//! plays a script of presses on host slot 0 (`script`).
#![allow(non_snake_case)]
// Title code calls these through the objects, passing pointers the real API
// would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::xasync::{E_INVALIDARG, E_NOTIMPL};
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleExport, HleModule};

pub mod mnk;
pub mod mouse;
pub mod homestead;
mod modlist;
mod playstation;
mod ps5_trigger;
mod script;
mod sdl;
mod stats;

/// Whether a PlayStation pad (DualSense, DualSense Edge, or DualShock 4) is connected over HID.
pub fn playstation_pad_present() -> bool {
    playstation::present()
}

/// Installs the DualSense adaptive-trigger hook when `LARP_DS_TRIGGERS=1` is set.
pub fn install_dualsense_triggers() {
    playstation::install_hook();
}

/// The documented errors.
pub const DEVICE_DISCONNECTED: HRESULT = 0x838A_0001_u32 as i32;
pub const DEVICE_NOT_FOUND: HRESULT = 0x838A_0002_u32 as i32;
pub const READING_NOT_FOUND: HRESULT = 0x838A_0003_u32 as i32;
pub const REFERENCE_TOO_OLD: HRESULT = 0x838A_0004_u32 as i32;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;

/// Input kinds (bits) our devices have.
const KEYBOARD_KIND: u32 = 0x10;
const GAMEPAD_KIND: u32 = 0x4_0000;
/// Device status of a connected device: connected, input enabled.
const STATUS_CONNECTED: u32 = 0x3;
const ASYNC_ENUMERATION: u32 = 1;

/// Gamepad buttons; the title maps each bit to one of its pad buttons.
const MENU: u32 = 0x1;
const VIEW: u32 = 0x2;
const A: u32 = 0x4;
const B: u32 = 0x8;
const X: u32 = 0x10;
const Y: u32 = 0x20;
const UP: u32 = 0x40;
const DOWN: u32 = 0x80;
const LEFT: u32 = 0x100;
const RIGHT: u32 = 0x200;
const LEFT_SHOULDER: u32 = 0x400;
const RIGHT_SHOULDER: u32 = 0x800;
const LEFT_STICK: u32 = 0x1000;
const RIGHT_STICK: u32 = 0x2000;
/// [nvfix] The PS button: the host's only, never given to the title, whose pad has no such button
/// ([`menu_input`] takes it off). Held, it is Homestead's View ([`ps_held`]), which opens its wheel.
const GUIDE: u32 = 0x8000_0000;
/// [nvfix] A PlayStation pad's Create button: the host's only, never given to the title (its map
/// is the touchpad's press, View). Tapped, it switches the first-person view; held with Options, or
/// with both bumpers, it is View in the menu's chords ([`menu_input`]).
const CREATE: u32 = 0x4000_0000;

/// [nvfix] Whether the pad whose buttons were last pressed is a PlayStation one, as the source
/// reading it knows (SDL's pad type, or a native HID pad): the new menu look shows its shapes.
static LAST_PRESS_PLAYSTATION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [nvfix] Notes a pad's buttons read: pressed ones say which kind of pad was used last.
fn note_pad_kind(buttons: u32, playstation: bool) {
    if buttons != 0 {
        LAST_PRESS_PLAYSTATION.store(playstation, Ordering::Relaxed);
    }
}

/// [nvfix] The last thing used was a PlayStation pad (a mod's prompts show its buttons).
pub fn playstation_pad_last() -> bool {
    PAD_IN_USE.load(Ordering::Relaxed) && LAST_PRESS_PLAYSTATION.load(Ordering::Relaxed)
}

/// [nvfix] Whether a pad was used after the mouse and keyboard: the cursor is hidden over the
/// window then (`lifecycle`'s WM_SETCURSOR), not left as Windows' starting one.
static PAD_IN_USE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [nvfix] See [`PAD_IN_USE`].
pub fn pad_in_use() -> bool {
    PAD_IN_USE.load(Ordering::Relaxed)
}

/// [nvfix] The mouse moved or a key was pressed: the cursor shows again.
pub fn mouse_or_keys_used() {
    PAD_IN_USE.store(false, Ordering::Relaxed);
}

/// [nvfix] A pad's button was pressed: the cursor goes (asked of the window at once).
fn pad_used() {
    if !PAD_IN_USE.swap(true, Ordering::Relaxed) {
        mnk::refresh_cursor();
    }
}

/// Devices: host pad slots, the keyboard's stand-in pad, the keyboard.
const PADS: usize = 4;
const FALLBACK: usize = PADS;
const KEYBOARD: usize = PADS + 1;
const DEVICES: usize = PADS + 2;

/// Readings kept per device for next/previous lookups.
const HISTORY: usize = 32;
const POLL: Duration = Duration::from_millis(8);

/// The keyboard's stand-in gamepad (virtual key, button); README lists it.
/// Sticks: W/A/S/D left, I/J/K/L right; triggers Z and C.
const FALLBACK_BUTTONS: [(u8, u32); 14] = [
    (0x1B, MENU), // Esc
    (0x09, VIEW), // Tab
    (0x0D, A),    // Enter
    (0x08, B),    // Backspace
    (b'X', X),
    (b'Y', Y),
    (0x26, UP), // arrows
    (0x28, DOWN),
    (0x25, LEFT),
    (0x27, RIGHT),
    (b'Q', LEFT_SHOULDER),
    (b'E', RIGHT_SHOULDER),
    (b'F', LEFT_STICK),
    (b'H', RIGHT_STICK),
];

/// A gamepad reading: triggers 0 to 1, sticks -1 to 1 (up positive).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PadState {
    buttons: u32,
    left_trigger: f32,
    right_trigger: f32,
    left_x: f32,
    left_y: f32,
    right_x: f32,
    right_y: f32,
}

impl PadState {
    /// Whether anything on the pad is pressed or held off its rest.
    fn pressed(&self) -> bool {
        self.buttons != 0
            || [self.left_trigger, self.right_trigger, self.left_x, self.left_y, self.right_x, self.right_y]
                .iter()
                .any(|v| v.abs() > 0.25)
    }
}

/// A pad of the host's (not the script, not the keyboard) has pressed
/// something since the start.
static HOST_PAD_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Per host slot: the times the host's state for it changed (its packet
/// number), since the last report.
static HOST_PACKETS: [AtomicU64; PADS] = [const { AtomicU64::new(0) }; PADS];
/// Per host slot: by how much its packet number rose, since the last
/// report (above [`HOST_PACKETS`]: the host's state changed more than once
/// between two polls).
static HOST_PACKET_STEPS: [AtomicU64; PADS] = [const { AtomicU64::new(0) }; PADS];

/// What a read of a host slot with a pad feeds besides its state, for
/// either host source: the counts of its packet number ([`HOST_PACKETS`],
/// [`HOST_PACKET_STEPS`]), a debug line per press and release, and
/// [`HOST_PAD_USED`].
#[derive(Default)]
struct Packets {
    /// The packet number last seen per slot.
    packet: [Option<u32>; PADS],
    /// Per slot, what was down when last read: XInput's button bits, and
    /// above them the two triggers past half way.
    down: [u32; PADS],
}

impl Packets {
    /// A read of `slot`: its packet number (a count of the host state's
    /// changes), what is down (in [`Packets::down`]'s layout), its state.
    fn read(&mut self, slot: usize, packet: u32, down: u32, pad: &PadState) {
        let steps = self.packet[slot].map_or(0, |before| packet.wrapping_sub(before));
        if self.packet[slot] != Some(packet) {
            self.packet[slot] = Some(packet);
            HOST_PACKETS[slot].fetch_add(1, Ordering::Relaxed);
            HOST_PACKET_STEPS[slot].fetch_add(u64::from(steps), Ordering::Relaxed);
        }
        // A line per press and release, with the log's own time: beside
        // the kernel's time for the same event (`evtest` on the pad) it
        // gives the delay below this read.
        if down != self.down[slot] {
            tracing::debug!(
                "input edge: host slot {slot} buttons {:#06x} -> {:#06x}, triggers down (left, right) {:?} -> {:?}, \
                 packet number up {steps}",
                self.down[slot] & 0xffff,
                down & 0xffff,
                (self.down[slot] >> 16 & 1, self.down[slot] >> 17 & 1),
                (down >> 16 & 1, down >> 17 & 1),
            );
            self.down[slot] = down;
        }
        if !HOST_PAD_USED.load(Ordering::Relaxed) && pad.pressed() {
            HOST_PAD_USED.store(true, Ordering::Relaxed);
            tracing::debug!(slot, "input: a host pad is in use, the keyboard no longer presses the pads");
        }
    }

    /// `slot` was found empty: the next pad there starts a count of its own.
    fn gone(&mut self, slot: usize) {
        self.packet[slot] = None;
    }
}

/// One key held down: scan code (0xE0xx when extended), character, key.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct KeyState {
    scan_code: u32,
    code_point: u32,
    virtual_key: u8,
    dead_key: bool,
}

const _: () = assert!(size_of::<KeyState>() == 12 && size_of::<PadState>() == 28);

/// The host's input.
trait Source: Send {
    /// The pad in host slot `slot`, `None` when the slot is empty.
    fn pad(&mut self, slot: usize) -> Option<PadState>;
    /// Keys held down; none while the title's window lacks focus.
    fn keys(&mut self) -> Vec<KeyState>;
    /// What sets a pad's motor speeds on the host (slot; low frequency,
    /// left; high frequency, right). Apart from the source: the host's call
    /// can block, and must not hold up the readings.
    fn rumbler(&self) -> Rumbler;
}

type Rumbler = Box<dyn FnMut(usize, u16, u16) + Send>;

fn fallback(keys: &[KeyState]) -> PadState {
    if mouse::mnk_enabled() {
        return mouse::mnk_pad(keys);
    }
    let on = |vk: u8| {
        if keys.iter().any(|k| k.virtual_key == vk) {
            1.0
        } else {
            0.0
        }
    };
    PadState {
        buttons: FALLBACK_BUTTONS
            .iter()
            .filter(|(vk, _)| on(*vk) != 0.0)
            .fold(0, |all, (_, bit)| all | bit),
        left_trigger: on(b'Z'),
        right_trigger: on(b'C'),
        left_x: on(b'D') - on(b'A'),
        left_y: on(b'W') - on(b'S'),
        right_x: on(b'L') - on(b'J'),
        right_y: on(b'I') - on(b'K'),
    }
}

/// A pad with the keyboard's stand-in state on top: its buttons added, and
/// a trigger or stick the keys drive taking the keys' value while held.
fn with_keys(pad: PadState, keys: &PadState) -> PadState {
    let or = |pad: f32, key: f32| if key != 0.0 { key } else { pad };
    PadState {
        buttons: pad.buttons | keys.buttons,
        left_trigger: or(pad.left_trigger, keys.left_trigger),
        right_trigger: or(pad.right_trigger, keys.right_trigger),
        left_x: or(pad.left_x, keys.left_x),
        left_y: or(pad.left_y, keys.left_y),
        right_x: or(pad.right_x, keys.right_x),
        right_y: or(pad.right_y, keys.right_y),
    }
}

/// The performance panel's key, F9 (`larp_gpu::overlay::perf`): each
/// press shows or hides the panel. The title is not given the key.
fn perf_key(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    const F9: u8 = 0x78;
    static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let held = keys.iter().any(|k| k.virtual_key == F9);
    if HELD.swap(held, Ordering::Relaxed) != held && held {
        larp_gpu::overlay::perf::toggle();
        close_mod_overlays();
    }
    keys.retain(|k| k.virtual_key != F9);
    keys
}

/// Diagnostics: F7 captures the next frame with its targets
/// (`larp_gpu::capture::key`); F8, while the pass recorder is on
/// (`larp_gpu::passrec`), starts or stops its continuous recording. The
/// title is not given a key taken here.
#[cfg(feature = "diagnostics")]
fn record_keys(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    const KEYS: [u8; 2] = [0x76, 0x77];
    static HELD: [std::sync::atomic::AtomicBool; 2] = [const { std::sync::atomic::AtomicBool::new(false) }; 2];
    let taken = [true, larp_gpu::passrec::on()];
    for (i, key) in KEYS.into_iter().enumerate() {
        if !taken[i] {
            continue;
        }
        let held = keys.iter().any(|k| k.virtual_key == key);
        if HELD[i].swap(held, Ordering::Relaxed) != held && held {
            if i == 0 {
                larp_gpu::capture::key();
            } else {
                larp_gpu::passrec::key();
            }
        }
    }
    keys.retain(|k| !KEYS.iter().zip(taken).any(|(&key, taken)| taken && k.virtual_key == key));
    keys
}

/// [nvfix] Whether Create was tapped: true at the poll it is let go, unless one of the menu's chords
/// joined it while it was held (`chord`). Taken at the release, so that Create + Options opens the
/// menu without switching the view first.
fn create_tap(held: bool, chord: bool) -> bool {
    static DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static CHORDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // [nvfix] Held this long alone, Create takes a screenshot instead (as on the console).
    const HOLD_FOR_SHOT: std::time::Duration = std::time::Duration::from_millis(700);
    static SINCE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    if held {
        if !DOWN.swap(true, Ordering::Relaxed) {
            CHORDED.store(false, Ordering::Relaxed);
            *since = Some(std::time::Instant::now());
        }
        if chord {
            CHORDED.store(true, Ordering::Relaxed);
        }
        if !CHORDED.load(Ordering::Relaxed) && since.is_some_and(|t| t.elapsed() >= HOLD_FOR_SHOT) {
            // Taken: the release does not switch the view.
            CHORDED.store(true, Ordering::Relaxed);
            larp_gpu::capture::screenshot();
        }
        false
    } else {
        DOWN.swap(false, Ordering::Relaxed) && !CHORDED.load(Ordering::Relaxed)
    }
}

/// [nvfix] Whether the PS (guide) button has just been held for [`GUIDE_HOLD`]: true once a press,
/// at the poll the hold is reached (Homestead's wheel is opening then, and the list a tap opened in
/// another mod is closed). A tap is the mods': Meritline's achievements read the PS button from the
/// pad themselves, so the runner leaves a tap alone.
fn guide_hold(held: bool) -> bool {
    use std::sync::atomic::AtomicBool;
    static DOWN: AtomicBool = AtomicBool::new(false);
    static SINCE: Mutex<Option<Instant>> = Mutex::new(None);
    let mut since = SINCE.lock().unwrap_or_else(PoisonError::into_inner);
    if held {
        if !DOWN.swap(true, Ordering::Relaxed) {
            *since = Some(Instant::now());
        }
        since.is_some_and(|t| t.elapsed() >= GUIDE_HOLD) && !GUIDE_LONG.swap(true, Ordering::Relaxed)
    } else {
        DOWN.store(false, Ordering::Relaxed);
        GUIDE_LONG.store(false, Ordering::Relaxed);
        *since = None;
        false
    }
}

/// [nvfix] How long the PS button is held before it counts as a hold (a tap is the mods').
const GUIDE_HOLD: Duration = Duration::from_millis(500);
/// [nvfix] The PS button's hold has been reached, and the button is not let go yet.
static GUIDE_LONG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// [nvfix] The PS button has been down on a host pad for [`PS_VIEW_AFTER`] and is still down.
static PS_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [nvfix] Whether the PS button is held as Homestead's View: Homestead's XInput shows it as View
/// (`mods::xinput`) and the title gets View with it ([`homestead_view`]), so holding it opens
/// Homestead's wheel as holding View does on an Xbox pad. Homestead reads View both ways: from its
/// XInput and from the title's controls, and the two must agree or its wheel shuts at once.
pub fn ps_held() -> bool {
    PS_HELD.load(Ordering::Relaxed)
}

/// [nvfix] Until when (ms since [`EPOCH`]; 0 none) a list another mod opens is closed: the PS
/// button's hold was just let go, and Meritline may open its achievements as it is.
static CLOSE_AFTER_HOLD_UNTIL: AtomicU64 = AtomicU64::new(0);
/// [nvfix] How long after a hold of the PS button a list opening is closed.
const CLOSE_AFTER_HOLD: Duration = Duration::from_millis(1500);

/// [nvfix] Closes the others' list (Homestead's wheel spared) once it is open after a hold.
fn close_after_hold() {
    let until = CLOSE_AFTER_HOLD_UNTIL.load(Ordering::Relaxed);
    if until == 0 {
        return;
    }
    if EPOCH.elapsed().as_millis() as u64 > until {
        CLOSE_AFTER_HOLD_UNTIL.store(0, Ordering::Relaxed);
    } else if modlist::state() == modlist::State::Open {
        CLOSE_AFTER_HOLD_UNTIL.store(0, Ordering::Relaxed);
        close_mod_overlays_but_homestead();
    }
}

/// [nvfix] How long the PS button is down before it is Homestead's View (a tap is the mods').
const PS_VIEW_AFTER: Duration = Duration::from_millis(300);

/// [nvfix] Until when (ms since [`EPOCH`]) Meritline sees the PS button down: a tap of it was let go.
static MERITLINE_PS_UNTIL: AtomicU64 = AtomicU64::new(0);
/// [nvfix] How long Meritline sees a tap of the PS button, once it is let go.
const MERITLINE_TAP: Duration = Duration::from_millis(150);

/// [nvfix] Whether Meritline, which reads the pad itself (`mods::meritline`), sees the PS button
/// down: only for a moment after a tap is let go, never while it is down (a hold is Homestead's).
pub fn meritline_ps() -> bool {
    (EPOCH.elapsed().as_millis() as u64) < MERITLINE_PS_UNTIL.load(Ordering::Relaxed)
}

/// [nvfix] Whether Meritline's list is open (its log says so). Open, its lock keeps the pad's
/// reports from the runner, which then never sees the PS button: Meritline reads it as it is,
/// and a press closes the list.
pub fn meritline_open() -> bool {
    modlist::state() == modlist::State::Open
}

/// [nvfix] Times the PS button for Meritline: let go before [`PS_VIEW_AFTER`], it was a tap.
fn note_ps_for_meritline(ps: Option<Duration>) {
    static LAST_MS: AtomicU64 = AtomicU64::new(u64::MAX);
    match ps {
        Some(d) => LAST_MS.store(d.as_millis() as u64, Ordering::Relaxed),
        None => {
            if LAST_MS.swap(u64::MAX, Ordering::Relaxed) < PS_VIEW_AFTER.as_millis() as u64 {
                let now = EPOCH.elapsed().as_millis() as u64;
                MERITLINE_PS_UNTIL.store(now + MERITLINE_TAP.as_millis() as u64, Ordering::Relaxed);
            }
        }
    }
}
/// [nvfix] With Homestead, how long the title sees View of a touchpad press: a tap, the map's,
/// however long the press, so holding the touchpad never opens Homestead's wheel.
const TOUCHPAD_TAP: Duration = Duration::from_millis(120);

/// [nvfix] Whether the title sees View, with Homestead and a PlayStation pad, from how long the
/// touchpad (the pad's View) and the PS button have been down: the touchpad's first
/// [`TOUCHPAD_TAP`], and the PS button from [`PS_VIEW_AFTER`] on.
fn homestead_title_view(touchpad: Option<Duration>, ps: Option<Duration>) -> bool {
    touchpad.is_some_and(|d| d < TOUCHPAD_TAP) || ps.is_some_and(|d| d >= PS_VIEW_AFTER)
}

/// [nvfix] Times the touchpad and the PS button at this poll (`buttons` the pad's, PS among them):
/// how long each has been down, or none.
fn held_for(buttons: u32) -> (Option<Duration>, Option<Duration>) {
    static SINCE: Mutex<(Option<Instant>, Option<Instant>)> = Mutex::new((None, None));
    let mut since = SINCE.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    let time = |at: &mut Option<Instant>, down: bool| {
        if !down {
            *at = None;
            return None;
        }
        Some(now - *at.get_or_insert(now))
    };
    let touchpad = time(&mut since.0, buttons & VIEW != 0);
    let ps = time(&mut since.1, buttons & GUIDE != 0);
    (touchpad, ps)
}
/// [nvfix] The first host pad's buttons at the last poll, as XInput's `wButtons`, with 1 << 16
/// set when a pad is there (0: none).
static XINPUT_BUTTONS: AtomicU32 = AtomicU32::new(0);
/// [nvfix] The first host pad's triggers for the mods' XInput: left in the low byte, right above (0..=255).
static XINPUT_TRIGGERS: AtomicU32 = AtomicU32::new(0);
/// [nvfix] The first host pad's sticks for the mods' XInput: left x, left y, right x, right y as
/// XInput's `sThumb*` (i16, up positive), 16 bits each from the low end.
static XINPUT_STICKS: AtomicU64 = AtomicU64::new(0);

/// [nvfix] The first host pad's sticks as XInput gives them (`sThumbLX`, `sThumbLY`, `sThumbRX`,
/// `sThumbRY`), for the mods that read XInput while the pad is one XInput does not see (a DualSense).
pub fn xinput_sticks() -> [i16; 4] {
    let v = XINPUT_STICKS.load(Ordering::Relaxed);
    std::array::from_fn(|i| (v >> (16 * i)) as u16 as i16)
}

fn stick_word(v: f32) -> u64 {
    u64::from((v.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16)
}

/// [nvfix] The host pads' triggers as XInput gives them (`bLeftTrigger`, `bRightTrigger`), for the mods
/// that read XInput while the pad is one XInput does not see: the radio's volume (L2 / R2),
/// Meritline's tabs.
pub fn xinput_triggers() -> (u8, u8) {
    let v = XINPUT_TRIGGERS.load(Ordering::Relaxed);
    (v as u8, (v >> 8) as u8)
}

fn trigger_byte(v: f32) -> u32 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u32
}

/// [nvfix] When (ms since [`EPOCH`], +1; 0 for never) a button of a host pad was last down.
static PAD_PRESSED_AT: AtomicU64 = AtomicU64::new(0);

/// [nvfix] A button of a host pad was down in the last `within`: the pad, not the keyboard or mouse, is
/// what the player is using (a mod's page opened from the pause menu then shows the pad's prompts).
pub fn pad_used_within(within: Duration) -> bool {
    let at = PAD_PRESSED_AT.load(Ordering::Relaxed);
    at != 0 && (EPOCH.elapsed().as_millis() as u64 + 1).saturating_sub(at) <= within.as_millis() as u64
}

/// [nvfix] The first host pad, as an XInput pad's buttons (`XINPUT_GAMEPAD`'s `wButtons`), for the
/// mods that read XInput while the pad is one XInput does not see (a DualSense). No Guide bit: a
/// mod that wants the PS button reads the pad itself (Meritline does), and the same press given
/// twice would open and close its list at once. `None` with no pad.
pub fn xinput_buttons() -> Option<u16> {
    let v = XINPUT_BUTTONS.load(Ordering::Relaxed);
    (v & 1 << 16 != 0).then_some(v as u16)
}

/// [nvfix] When (ms since [`EPOCH`], +1; 0 for none) the mods were last asked to close their overlays: a
/// press of B closes one a mod has open (Meritline's achievements), and is nothing to one that has none.
static CLOSE_UNTIL: AtomicU64 = AtomicU64::new(0);
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
/// [nvfix] The close is presses of B, each this long with as long between: a mod that misses
/// one (polling slowly, or taking B only as a new press) has the next.
const CLOSE_PRESS: Duration = Duration::from_millis(150);
/// [nvfix] How long presses go on while the mod's log still says its list is open.
const CLOSE_FOR: Duration = Duration::from_millis(2400);

/// [nvfix] Closes the overlays mods have open (by presses of B in their XInput, never given to
/// the title): the settings menu (F10), the performance panel (F9), the title's pause menu
/// (Options) or its map (the touchpad, View) is opening. With the mod's log (`modlist`) the
/// presses go on until it says its list closed, and none are sent to a closed one; without it,
/// two presses.
pub fn close_mod_overlays() {
    if modlist::state() == modlist::State::Closed {
        return;
    }
    SPARE_HOMESTEAD.store(false, Ordering::Relaxed);
    // +1: 0 is "none asked".
    CLOSE_UNTIL.store(EPOCH.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
}

/// [nvfix] The close of [`close_mod_overlays`] is not Homestead's: the PS button's hold, which
/// opens its wheel, closes only the others' lists.
static SPARE_HOMESTEAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [nvfix] As [`close_mod_overlays`], with Homestead left out ([`xinput_close_press_for`]).
fn close_mod_overlays_but_homestead() {
    if modlist::state() == modlist::State::Closed {
        return;
    }
    SPARE_HOMESTEAD.store(true, Ordering::Relaxed);
    CLOSE_UNTIL.store(EPOCH.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
}

/// [nvfix] [`xinput_close_press`] for one mod: none for Homestead while the close spares it.
pub fn xinput_close_press_for(homestead: bool) -> bool {
    xinput_close_press() && !(homestead && SPARE_HOMESTEAD.load(Ordering::Relaxed))
}

/// [nvfix] Whether the mods' XInput shows B held now ([`close_mod_overlays`]): every other
/// [`CLOSE_PRESS`] span from the request, until the list closed ([`CLOSE_FOR`] at most), or
/// the first two presses where the mod's state is not known.
pub fn xinput_close_press() -> bool {
    let from = CLOSE_UNTIL.load(Ordering::Relaxed);
    if from == 0 {
        return false;
    }
    let since = (EPOCH.elapsed().as_millis() as u64 + 1).saturating_sub(from);
    let span = CLOSE_PRESS.as_millis() as u64;
    let longest = match modlist::state() {
        modlist::State::Closed => 0,
        modlist::State::Open => CLOSE_FOR.as_millis() as u64,
        modlist::State::Unknown => 3 * span,
    };
    if since >= longest {
        CLOSE_UNTIL.store(0, Ordering::Relaxed);
        return false;
    }
    (since / span) % 2 == 0
}

/// [nvfix] Our pad's buttons as XInput's (`wButtons`), without Guide ([`xinput_buttons`]).
fn as_xinput(buttons: u32) -> u16 {
    const MAP: [(u32, u16); 14] = [
        (UP, 0x0001),
        (DOWN, 0x0002),
        (LEFT, 0x0004),
        (RIGHT, 0x0008),
        (MENU, 0x0010),
        (VIEW, 0x0020),
        (LEFT_STICK, 0x0040),
        (RIGHT_STICK, 0x0080),
        (LEFT_SHOULDER, 0x0100),
        (RIGHT_SHOULDER, 0x0200),
        (A, 0x1000),
        (B, 0x2000),
        (X, 0x4000),
        (Y, 0x8000),
    ];
    MAP.iter().filter(|(ours, _)| buttons & ours != 0).fold(0, |w, (_, x)| w | x)
}

/// The settings menu's share of a poll (`crate::settings`): the actions
/// held on the host's pads and keyboard. While the menu takes the input
/// the title gets pads at rest and no keys.
fn menu_input(mut pads: [Option<PadState>; PADS], keys: Vec<KeyState>) -> ([Option<PadState>; PADS], Vec<KeyState>) {
    use crate::settings as menu;
    // [nvfix] The PS button opens and closes the menu, as F10 does; the title never sees it.
    // [nvfix] A PlayStation pad's Create is the host's too (`CREATE`): the chords below take it as
    // View, and tapped alone it switches the first-person view (F7). It is taken off here, before
    // the title, whose map is the touchpad's press (View).
    let mut guide = false;
    let mut create = false;
    let mut create_chord = false;
    let mut chord_buttons = [0u32; PADS];
    // [nvfix] The first pad as XInput's, for mods (`xinput_buttons`); Guide after the hold below.
    let first = pads.iter().flatten().next().map(|p| p.buttons);
    for (seen, pad) in chord_buttons.iter_mut().zip(pads.iter_mut()) {
        let Some(pad) = pad else { continue };
        guide |= pad.buttons & GUIDE != 0;
        *seen = pad.buttons & !(GUIDE | CREATE);
        if pad.buttons & CREATE != 0 {
            create = true;
            *seen |= VIEW;
            // Options or both bumpers with it make it one of the menu's chords, not a tap.
            const BUMPERS: u32 = LEFT_SHOULDER | RIGHT_SHOULDER;
            create_chord |= pad.buttons & MENU != 0 || pad.buttons & BUMPERS == BUMPERS;
        }
        pad.buttons &= !(GUIDE | CREATE);
    }
    // Virtual keys: F10, F7, the arrows, Enter, Escape, Tab, Page Up, Page Down; [nvfix] Q and E
    // (the new look's tabs), Space and F (back to the default: the row, the tab).
    const KEYS: [(u8, u32); 15] = [
        (0x79, menu::TOGGLE),
        (0x76, menu::FIRST_PERSON),
        (0x26, menu::UP),
        (0x28, menu::DOWN),
        (0x25, menu::LEFT),
        (0x27, menu::RIGHT),
        (0x0D, menu::CONFIRM),
        (0x1B, menu::BACK),
        (0x09, menu::NEXT_PAGE),
        (0x21, menu::PREV_PAGE),
        (0x22, menu::NEXT_PAGE),
        (0x51, menu::PREV_PAGE),
        (0x45, menu::NEXT_PAGE),
        (0x20, menu::RESET),
        (0x46, menu::RESET_ALL),
    ];
    const BUTTONS: [(u32, u32); 10] = [
        (UP, menu::UP),
        (DOWN, menu::DOWN),
        (LEFT, menu::LEFT),
        (RIGHT, menu::RIGHT),
        (A, menu::CONFIRM),
        (B, menu::BACK),
        (LEFT_SHOULDER, menu::PREV_PAGE),
        (RIGHT_SHOULDER, menu::NEXT_PAGE),
        (X, menu::RESET),
        (Y, menu::RESET_ALL),
    ];
    let mut held = KEYS
        .iter()
        .filter(|(vk, _)| keys.iter().any(|k| k.virtual_key == *vk))
        .fold(0, |all, (_, action)| all | action);
    // [nvfix] Held, the PS button is Homestead's View (its wheel), in its XInput and the title's
    // pad alike; the settings menu has the pause menu's row and the chords below. A tap is the
    // mods' (Meritline's achievements): held half a second, the list a tap opened is closed, with
    // B kept from Homestead so its wheel stays.
    let (touchpad_for, ps_for) = held_for(first.unwrap_or(0) | if guide { GUIDE } else { 0 });
    let homestead_pad = homestead::loaded() && LAST_PRESS_PLAYSTATION.load(Ordering::Relaxed);
    let ps_view = ps_for.is_some_and(|d| d >= PS_VIEW_AFTER);
    note_ps_for_meritline(ps_for);
    if PS_HELD.swap(ps_view, Ordering::Relaxed) != ps_view {
        tracing::info!(held = ps_view, homestead = homestead::loaded(), playstation = homestead_pad, "homestead: the PS button as its View and its key");
        if !ps_view {
            // Meritline reads the PS button from the pad itself: a list it opens as a hold is let
            // go is closed once its log says it is open (`close_after_hold`).
            CLOSE_AFTER_HOLD_UNTIL.store(EPOCH.elapsed().as_millis() as u64 + CLOSE_AFTER_HOLD.as_millis() as u64, Ordering::Relaxed);
        }
    }
    close_after_hold();
    if homestead_pad {
        // [nvfix] The title's View, which Homestead reads too: the touchpad's as a tap (the map),
        // the PS button's held (Homestead's wheel, as its XInput shows it).
        let view = homestead_title_view(touchpad_for, ps_for);
        for pad in pads.iter_mut().flatten() {
            pad.buttons = (pad.buttons & !VIEW) | if view { VIEW } else { 0 };
        }
    }
    if guide_hold(guide) {
        close_mod_overlays_but_homestead();
    }
    // [nvfix] Options (the title's pause menu) or the touchpad's press (View: its map) pressed,
    // not in a chord with Create: it opens over a mod's overlay, which closes. Each press, opening
    // or closing the title's menu: a close is sent only to an overlay the mod says is open.
    {
        static PRESSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let now = first.map_or(0, |b| if b & CREATE == 0 { b & (MENU | VIEW) } else { 0 });
        let before = PRESSED.swap(now, Ordering::Relaxed);
        if now & !before != 0 {
            close_mod_overlays();
        }
    }
    XINPUT_BUTTONS.store(first.map_or(0, |b| 1 << 16 | u32::from(as_xinput(b))), Ordering::Relaxed);
    if first.is_some_and(|b| b != 0) {
        PAD_PRESSED_AT.store(EPOCH.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
    }
    XINPUT_TRIGGERS.store(
        pads.iter().flatten().next().map_or(0, |p| trigger_byte(p.left_trigger) | trigger_byte(p.right_trigger) << 8),
        Ordering::Relaxed,
    );
    XINPUT_STICKS.store(
        pads.iter().flatten().next().map_or(0, |p| {
            stick_word(p.left_x) | stick_word(p.left_y) << 16 | stick_word(p.right_x) << 32 | stick_word(p.right_y) << 48
        }),
        Ordering::Relaxed,
    );
    if create_tap(create, create_chord) {
        held |= menu::FIRST_PERSON;
    }
    for (pad, &buttons) in pads.iter().zip(&chord_buttons) {
        let Some(pad) = pad else { continue };
        // Controller toggle for the F10 settings menu (Issue #32):
        // View + Menu (Back+Start / Create+Options) or LB + RB + View.
        const CHORD_VIEW_MENU: u32 = VIEW | MENU;
        const CHORD_BUMPERS_VIEW: u32 = LEFT_SHOULDER | RIGHT_SHOULDER | VIEW;
        if (buttons & CHORD_VIEW_MENU) == CHORD_VIEW_MENU
            || (buttons & CHORD_BUMPERS_VIEW) == CHORD_BUMPERS_VIEW
        {
            held |= menu::TOGGLE;
        }
        held |= BUTTONS.iter().filter(|(bit, _)| pad.buttons & bit != 0).fold(0, |all, (_, action)| all | action);
        // The left stick as a d-pad.
        for (on, action) in [(pad.left_y > 0.5, menu::UP), (pad.left_y < -0.5, menu::DOWN), (pad.left_x < -0.5, menu::LEFT), (pad.left_x > 0.5, menu::RIGHT)] {
            if on {
                held |= action;
            }
        }
    }
    // [nvfix] PrtScn takes a screenshot (`larp_gpu::capture::screenshot`), at the press.
    {
        static PRINT_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        const VK_SNAPSHOT: u8 = 0x2C;
        let print = keys.iter().any(|k| k.virtual_key == VK_SNAPSHOT);
        if !PRINT_HELD.swap(print, Ordering::Relaxed) && print {
            larp_gpu::capture::screenshot();
        }
    }
    let pad_pressed = pads.iter().flatten().any(PadState::pressed);
    let anything = !keys.is_empty() || pad_pressed;
    if pad_pressed && keys.is_empty() {
        pad_used();
    } else if !keys.is_empty() {
        mouse_or_keys_used();
    }
    if anything {
        // [nvfix] The new look shows the pad's buttons or the keys, by what was used last.
        // A PlayStation pad's shapes when the pad pressed is one (by its slot).
        let playstation = LAST_PRESS_PLAYSTATION.load(Ordering::Relaxed);
        menu::from_pad(pad_pressed && keys.is_empty(), playstation);
    }
    let shown = menu::input(held, anything);
    // [nvfix] The settings menu opening closes a mod's overlay.
    {
        static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let open = menu::is_open();
        if !OPEN.swap(open, Ordering::Relaxed) && open {
            close_mod_overlays();
        }
    }
    if shown {
        let mut rest = pads.map(|p| p.map(|_| PadState::default()));
        // [nvfix] The new look just opened in play: the title sees its pause button (Options on
        // the first pad there is, else Esc), so its pause menu is up when ours closes.
        if menu::pause_press() {
            if let Some(pad) = rest.iter_mut().flatten().next() {
                pad.buttons = MENU;
                return (rest, Vec::new());
            }
            // Esc: the keyboard's (scan code 1) and its stand-in pad's Options.
            return (rest, vec![KeyState { scan_code: 0x01, virtual_key: 0x1B, ..Default::default() }]);
        }
        (rest, Vec::new())
    } else {
        browser_input(pads, keys)
    }
}

/// [nvfix] The phone's browser (`crate::browser`): while it is up the pad and the keys are its
/// own, and the title gets its pause and map buttons, and Back where that closes the browser.
fn browser_input(pads: [Option<PadState>; PADS], keys: Vec<KeyState>) -> ([Option<PadState>; PADS], Vec<KeyState>) {
    use crate::browser as web;
    // A mod's app's screen (`crate::modapp`): while the mod holds and draws it, the mod reads the
    // pad itself; the title gets its pause and map buttons, and Back (the pad's B, the keyboard's
    // own Back keys) once the mod lets the screen go.
    if let Some(back) = crate::modapp::back_to_title() {
        let pads = pads.map(|p| p.map(|p| PadState { buttons: (p.buttons & (MENU | VIEW)) | if back { B } else { 0 }, ..Default::default() }));
        let keys = if back { keys.into_iter().filter(|k| k.virtual_key == 0x1B || k.virtual_key == 0x08).collect() } else { Vec::new() };
        return (pads, keys);
    }
    const BUTTONS: [(u32, u32); 11] = [
        (UP, web::UP),
        (DOWN, web::DOWN),
        (LEFT, web::LEFT),
        (RIGHT, web::RIGHT),
        (A, web::CLICK),
        (B, web::BACK),
        (X, web::THIRD),
        (Y, web::FOURTH),
        (LEFT_SHOULDER, web::BEFORE),
        (RIGHT_SHOULDER, web::AFTER),
        (LEFT_STICK, web::SHIFT),
    ];
    // The arrows, Enter, Escape.
    const KEYS: [(u8, u32); 6] =
        [(0x26, web::UP), (0x28, web::DOWN), (0x25, web::LEFT), (0x27, web::RIGHT), (0x0D, web::CLICK), (0x1B, web::BACK)];
    let mut held = KEYS.iter().filter(|(vk, _)| keys.iter().any(|k| k.virtual_key == *vk)).fold(0, |all, (_, b)| all | b);
    let mut sticks = [0.0f32; 4];
    for p in pads.iter().flatten() {
        held |= BUTTONS.iter().filter(|(bit, _)| p.buttons & bit != 0).fold(0, |all, (_, b)| all | b);
        if p.right_trigger > 0.5 {
            held |= web::ENTER;
        }
        for (all, one) in sticks.iter_mut().zip([p.left_x, p.left_y, p.right_x, p.right_y]) {
            if one.abs() > all.abs() {
                *all = one;
            }
        }
    }
    match web::pad(held, sticks) {
        web::Share::All => (pads, keys),
        web::Share::Little { back } => {
            let passed = MENU | VIEW | if back { B } else { 0 };
            (
                pads.map(|p| p.map(|p| PadState { buttons: p.buttons & passed, ..Default::default() })),
                keys.into_iter().filter(|k| back && k.virtual_key == 0x1B).collect(),
            )
        }
    }
}

/// While the layer makes the title's pipelines the title gets pads at
/// rest and no keys (`larp_gpu::pipeline::holding_input`): it stands at
/// its menu, and its world starts with a press made after the last
/// pipeline. The layer's own menu and keys are served before this.
fn held_at_menu((pads, keys): ([Option<PadState>; PADS], Vec<KeyState>)) -> ([Option<PadState>; PADS], Vec<KeyState>) {
    if larp_gpu::pipeline::holding_input() {
        (pads.map(|p| p.map(|_| PadState::default())), Vec::new())
    } else {
        (pads, keys)
    }
}

#[repr(C)]
struct Table<const N: usize>([*const (); N]);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Table<N> {}

/// The input object; one per hub.
#[repr(C)]
pub struct Object {
    vtable: &'static Table<22>,
    hub: *const Hub,
}

#[repr(C)]
pub struct Device {
    vtable: &'static Table<21>,
    hub: *const Hub,
    index: usize,
    info: DeviceInfo,
}

/// What a device says about itself. The title reads `id` (+0x20); the rest
/// follows the public layout and is zero where we have nothing to say.
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // read by title code
struct DeviceInfo {
    size: u32,
    vendor: u16,
    product: u16,
    revision: u16,
    interface: u8,
    collection: u8,
    usage: [u16; 2],
    versions: [u16; 8],
    id: [u8; 32],
    root_id: [u8; 32],
    family: i32,
    capabilities: u32,
    supported_input: u32,
    rumble_motors: u32,
    /// Counts and optional detail pointers.
    rest: [u64; 26],
}

const _: () = assert!(std::mem::offset_of!(DeviceInfo, id) == 0x20);

fn kind(index: usize) -> u32 {
    if index == KEYBOARD {
        KEYBOARD_KIND
    } else {
        GAMEPAD_KIND
    }
}

impl Device {
    fn new(index: usize) -> Device {
        let mut id = [0; 32];
        id[..4].copy_from_slice(b"larp");
        id[31] = index as u8 + 1;
        let info = DeviceInfo {
            size: size_of::<DeviceInfo>() as u32,
            id,
            root_id: id,
            supported_input: kind(index),
            // Low and high frequency.
            rumble_motors: if index < PADS {
                if playstation::enabled() { 0xF } else { 0x3 }
            } else {
                0
            },
            ..Default::default()
        };
        Device {
            vtable: &DEVICE,
            hub: std::ptr::null(),
            index,
            info,
        }
    }

    fn hub(&self) -> &'static Hub {
        // SAFETY: set by `Hub::new`; hubs are never freed.
        unsafe { &*self.hub }
    }
}

#[derive(PartialEq)]
enum Value {
    Pad(PadState),
    Keys(Vec<KeyState>),
}

#[repr(C)]
pub struct Reading {
    vtable: &'static Table<25>,
    refs: AtomicU32,
    device: *const Device,
    sequence: u64,
    timestamp: u64,
    value: Value,
}

impl Reading {
    fn kind(&self) -> u32 {
        match self.value {
            Value::Pad(_) => GAMEPAD_KIND,
            Value::Keys(_) => KEYBOARD_KIND,
        }
    }
}

/// A counted reference to a reading.
struct Ref(NonNull<Reading>);

impl Ref {
    fn new(reading: Reading) -> Ref {
        Ref(NonNull::from(Box::leak(Box::new(reading))))
    }

    /// Another reference, for the title.
    fn share(&self) -> *const Reading {
        reading_add_ref(self.0.as_ptr());
        self.0.as_ptr()
    }
}

impl Deref for Ref {
    type Target = Reading;
    fn deref(&self) -> &Reading {
        // SAFETY: we hold a reference, so it is alive.
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Ref {
    fn drop(&mut self) {
        reading_release(self.0.as_ptr());
    }
}

type DeviceCallback = extern "system" fn(u64, *mut c_void, *const Device, u64, u32, u32);

#[derive(Clone, Copy)]
struct Registration {
    token: u64,
    /// One device's address, or 0 for any.
    device: usize,
    kind: u32,
    status: u32,
    context: usize,
    callback: DeviceCallback,
}

impl Registration {
    fn matches(&self, devices: &[Device; DEVICES], index: usize) -> bool {
        kind(index) & self.kind != 0
            && (self.device == 0 || self.device == &devices[index] as *const Device as usize)
    }

    fn event(&self, device: usize, timestamp: u64, current: u32, previous: u32) -> Event {
        Event {
            registration: *self,
            device,
            timestamp,
            current,
            previous,
        }
    }
}

struct Event {
    registration: Registration,
    device: usize,
    timestamp: u64,
    current: u32,
    previous: u32,
}

#[derive(Default)]
struct Slot {
    connected: bool,
    sequence: u64,
    history: VecDeque<Ref>,
}

struct State {
    slots: [Slot; DEVICES],
    callbacks: Vec<Registration>,
    /// Asynchronous enumerations, delivered by the next poll.
    pending: Vec<Event>,
    /// Device callbacks running now: token and thread.
    running: Vec<(u64, ThreadId)>,
}

pub struct Hub {
    object: Object,
    devices: [Device; DEVICES],
    /// Apart from the state: XInput can be slow, and the title reads
    /// readings every frame.
    source: Mutex<Box<dyn Source>>,
    /// Sets motor speeds on the host; taken by the rumble thread alone.
    rumbler: Mutex<Rumbler>,
    /// The motor levels the title asked for last on each pad and the rumble
    /// thread has not set yet: [`RUMBLE_SET`], the low motor's level << 16,
    /// the high's.
    rumble: [AtomicU64; PADS],
    state: Mutex<State>,
    /// A device callback returned.
    returned: Condvar,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// SAFETY: the back pointers are set before the hub is shared and never
// change; what changes sits behind the mutex or is atomic.
unsafe impl Send for Hub {}
// SAFETY: as above.
unsafe impl Sync for Hub {}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds, the clock of every timestamp we hand out.
fn now() -> u64 {
    START.elapsed().as_micros() as u64
}

impl Hub {
    fn new(source: Box<dyn Source>) -> &'static Hub {
        let hub = Box::into_raw(Box::new(Hub {
            object: Object {
                vtable: &INPUT,
                hub: std::ptr::null(),
            },
            devices: std::array::from_fn(Device::new),
            rumbler: Mutex::new(source.rumbler()),
            rumble: [const { AtomicU64::new(0) }; PADS],
            source: Mutex::new(source),
            state: Mutex::new(State {
                slots: Default::default(),
                callbacks: Vec::new(),
                pending: Vec::new(),
                running: Vec::new(),
            }),
            returned: Condvar::new(),
        }));
        // SAFETY: just allocated and never freed; nothing else sees it yet.
        unsafe {
            (*hub).object.hub = hub;
            for device in &mut (*hub).devices {
                device.hub = hub;
            }
            &*hub
        }
    }

    /// A hub over the host's input, polled from now on.
    fn start(source: Box<dyn Source>) -> &'static Hub {
        let hub = Hub::new(source);
        larp_gpu::on_every_report(stats::report);
        larp_gpu::queue::on_present(stats::presented);
        hub.poll();
        std::thread::spawn(move || {
            larp_tracy::thread_name("gameinput: poll");
            super::placement::title_thread();
            loop {
                std::thread::sleep(POLL);
                hub.poll();
            }
        });
        std::thread::spawn(move || {
            larp_tracy::thread_name("gameinput: rumble");
            loop {
                std::thread::sleep(POLL);
                hub.rumble();
            }
        });
        hub
    }

    /// Sets on the host the motor levels the title asked for since the last
    /// time, the newest per pad.
    fn rumble(&self) {
        for (slot, wanted) in self.rumble.iter().enumerate() {
            let wanted = wanted.swap(0, Ordering::Relaxed);
            if wanted & RUMBLE_SET != 0 {
                (lock(&self.rumbler))(slot, (wanted >> 16) as u16, wanted as u16);
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Reads the host once; device callbacks run on the calling thread.
    fn poll(&self) {
        stats::poll_begins();
        let (pads, keys) = {
            let asked = Instant::now();
            let mut source = lock(&self.source);
            let wait = asked.elapsed();
            let mut pads: [_; PADS] = std::array::from_fn(|slot| source.pad(slot));
            // `LARP_TRAINER=1`: publish host pad buttons to Z-ROX's shared page and hold menu buttons while open.
            let all_buttons = pads.iter().flatten().fold(0u32, |b, p| b | (p.buttons & !(GUIDE | CREATE)));
            let held_by_trainer = menu_share::exchange(all_buttons);
            if held_by_trainer != 0 {
                for pad in pads.iter_mut().flatten() {
                    pad.buttons &= !held_by_trainer;
                }
            }
            let typed = Instant::now();
            let keys = source.keys();
            stats::poll_host(wait, typed.elapsed());
            (pads, keys)
        };
        #[cfg(feature = "diagnostics")]
        let keys = record_keys(keys);
        let (pads, keys) = held_at_menu(menu_input(pads, perf_key(keys)));
        let events = self.state().poll(&self.devices, pads, keys);
        stats::polled();
        self.deliver(events);
    }

    /// Runs callbacks, never under our lock: they call back into us. One
    /// unregistered since the event was taken does not run, and
    /// `UnregisterCallback` waits for one that runs.
    fn deliver(&self, events: Vec<Event>) {
        let me = std::thread::current().id();
        for e in events {
            let r = e.registration;
            {
                let mut state = self.state();
                if !state.callbacks.iter().any(|c| c.token == r.token) {
                    continue;
                }
                state.running.push((r.token, me));
            }
            (r.callback)(
                r.token,
                r.context as *mut c_void,
                &self.devices[e.device],
                e.timestamp,
                e.current,
                e.previous,
            );
            let mut state = self.state();
            if let Some(i) = state.running.iter().position(|&x| x == (r.token, me)) {
                state.running.swap_remove(i);
            }
            self.returned.notify_all();
        }
    }

    fn index(&self, device: *const Device) -> Option<usize> {
        self.devices.iter().position(|d| std::ptr::eq(d, device))
    }
}

impl State {
    fn poll(
        &mut self,
        devices: &[Device; DEVICES],
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        let any_pad = pads.iter().any(Option::is_some);
        // Until a host pad has pressed something: with a pad in the user's
        // hands the keyboard is a keyboard.
        // With mouse and keyboard on (`mnk`) the keys and the mouse always
        // press the pad, a host pad or not.
        let typed = if mnk::enabled() {
            mnk::pad(&keys)
        } else if HOST_PAD_USED.load(Ordering::Relaxed) {
            PadState::default()
        } else {
            fallback(&keys)
        };
        for (slot, pad) in pads.into_iter().enumerate() {
            // The keyboard also presses every connected pad: hosts list
            // pads that press nothing (a keyboard's analog-joystick
            // interface, a virtual copy of a pad), and with one listed the
            // stand-in is gone, so a title waiting on "its" pad (at its
            // start screen) never heard the keyboard.
            let pad = pad.map(|p| with_keys(p, &typed));
            self.update(devices, slot, pad.map(Value::Pad), now, &mut events);
        }
        let fallback = (!any_pad).then_some(Value::Pad(typed));
        self.update(devices, FALLBACK, fallback, now, &mut events);
        self.update(devices, KEYBOARD, Some(Value::Keys(keys)), now, &mut events);
        events
    }

    /// Records a device's state: a reading when it changed, callbacks when
    /// the device came or went.
    fn update(
        &mut self,
        devices: &[Device; DEVICES],
        index: usize,
        value: Option<Value>,
        now: u64,
        events: &mut Vec<Event>,
    ) {
        let slot = &mut self.slots[index];
        let was = slot.connected;
        slot.connected = value.is_some();
        if let Some(value) = value
            && (!was || slot.history.back().is_none_or(|r| r.value != value))
        {
            slot.sequence += 1;
            if let Value::Pad(pad) = &value {
                stats::changed(index, slot.sequence, now, pad);
            }
            if slot.history.len() == HISTORY {
                slot.history.pop_front();
            }
            slot.history.push_back(Ref::new(Reading {
                vtable: &READING,
                refs: AtomicU32::new(1),
                device: &devices[index],
                sequence: slot.sequence,
                timestamp: now,
                value,
            }));
        }
        if was != slot.connected {
            tracing::debug!(device = index, connected = !was, "input device: connection changed");
            let (current, previous) = if was {
                (0, STATUS_CONNECTED)
            } else {
                (STATUS_CONNECTED, 0)
            };
            events.extend(
                self.callbacks
                    .iter()
                    .filter(|r| r.matches(devices, index) && r.status & STATUS_CONNECTED != 0)
                    .map(|r| r.event(index, now, current, previous)),
            );
        }
    }
}

/// The host's input: pads from SDL when it starts, else from XInput; the
/// keyboard either way.
fn host() -> Box<dyn Source> {
    match sdl::start() {
        Ok(sdl) => sdl,
        Err(why) => {
            tracing::warn!("host pads: from XInput, which sees no DualShock 4 or DualSense: {why}");
            Box::new(host::Host::default())
        }
    }
}

static HUB: LazyLock<&'static Hub> = LazyLock::new(|| Hub::start(script::wrap(host())));

type This = *const Object;
type Out = *mut *const c_void;

/// The DLL's only export (ordinal 1): the input object, static and shared.
pub extern "system" fn GameInputCreate(out: *mut This) -> HRESULT {
    tracing::debug!("GameInputCreate: called");
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes room for a pointer.
    unsafe { out.write(&HUB.object) };
    S_OK
}

fn hub(this: This) -> &'static Hub {
    // SAFETY: `this` is a hub's object; hubs are never freed.
    unsafe { &*(*this).hub }
}

/// Clears a COM out pointer and returns `hr`.
fn fail(out: Out, hr: HRESULT) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a pointer.
        unsafe { out.write(std::ptr::null()) };
    }
    hr
}

/// Gives the title a reference to `reading`, or fails as with none.
fn hand(out: Out, reading: Option<&Ref>) -> HRESULT {
    match reading {
        _ if out.is_null() => E_INVALIDARG,
        Some(reading) => {
            // SAFETY: checked non-null; the title passes room for a pointer.
            unsafe { out.write(reading.share().cast()) };
            S_OK
        }
        None => fail(out, READING_NOT_FOUND),
    }
}

extern "system" fn no_interface(_: *const c_void, _iid: *const c_void, out: Out) -> HRESULT {
    tracing::warn!("input: QueryInterface not implemented");
    fail(out, E_NOINTERFACE)
}
/// The input object and devices live as long as the process.
extern "system" fn add_ref(_: *const c_void) -> u32 {
    1
}

extern "system" fn timestamp(_: This) -> u64 {
    stats::timestamp();
    now()
}

extern "system" fn current_reading(
    this: This,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    stats::call(stats::Call::Current, hub.index(device));
    let state = hub.state();
    let newest = |i: usize| {
        state.slots[i]
            .history
            .back()
            .filter(|r| r.kind() & kind != 0)
    };
    let found = if device.is_null() {
        (0..DEVICES)
            .filter(|&i| state.slots[i].connected)
            .filter_map(newest)
            .max_by_key(|r| r.timestamp)
    } else {
        match hub.index(device) {
            None => return fail(out, E_INVALIDARG),
            Some(i) if !state.slots[i].connected => return fail(out, DEVICE_DISCONNECTED),
            Some(i) => newest(i),
        }
    };
    tracing::trace!(
        kind = format_args!("{kind:#x}"),
        device = ?hub.index(device),
        sequence = found.map(|r| r.sequence),
        "input: current reading"
    );
    counted(&state, hub.index(device), found, true);
    hand(out, found)
}

/// Counts what a reading call on `device` answers (`stats`).
fn counted(state: &State, device: Option<usize>, found: Option<&Ref>, current: bool) {
    match found {
        Some(r) if matches!(r.value, Value::Pad(_)) => {
            // SAFETY: our readings name one of the hub's devices.
            let index = unsafe { (*r.device).index };
            let newest = state.slots[index].sequence;
            stats::pad_reading(index, r.sequence, r.timestamp, newest, current);
        }
        Some(_) => {}
        None => stats::failed(device, false),
    }
}

/// The reading after (`forward`) or before `reference` on its device.
fn relative(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
    forward: bool,
) -> HRESULT {
    if reference.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let hub = hub(this);
    // SAFETY: a reading we handed out and the title still holds.
    let reference = unsafe { &*reference };
    let call = if forward {
        stats::Call::Next
    } else {
        stats::Call::Previous
    };
    stats::call(call, hub.index(reference.device));
    // shortcut: with no device given only the reference's device is walked,
    // not every device's readings in time order; the title walks
    // only keyboard readings (one device) and the current pad's previous one.
    let Some(index) = hub.index(reference.device) else {
        return fail(out, E_INVALIDARG);
    };
    if !device.is_null() && !std::ptr::eq(device, reference.device) {
        return fail(out, E_INVALIDARG);
    }
    let state = hub.state();
    let history = &state.slots[index].history;
    if history
        .front()
        .is_none_or(|oldest| reference.sequence < oldest.sequence)
    {
        stats::failed(Some(index), true);
        return fail(out, REFERENCE_TOO_OLD);
    }
    let wanted = |r: &&Ref| r.kind() & kind != 0;
    let found = if forward {
        history
            .iter()
            .filter(|r| r.sequence > reference.sequence)
            .find(wanted)
    } else {
        history
            .iter()
            .rev()
            .filter(|r| r.sequence < reference.sequence)
            .find(wanted)
    };
    counted(&state, Some(index), found, false);
    hand(out, found)
}
extern "system" fn next_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, true)
}
extern "system" fn previous_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, false)
}
/// The device's reading at `time`, among those still kept.
extern "system" fn temporal_reading(
    this: This,
    time: u64,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    stats::call(stats::Call::Temporal, hub.index(device));
    let Some(index) = hub.index(device) else {
        return fail(out, E_INVALIDARG);
    };
    let state = hub.state();
    let history = &state.slots[index].history;
    let found = history.iter().rev().find(|r| r.timestamp <= time);
    counted(&state, Some(index), found, false);
    hand(out, found)
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn token(out: *mut u64) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)) };
    }
    S_OK
}

// shortcut: reading callbacks never run; the title registers none
// (it polls).
extern "system" fn register_reading(
    _: This,
    _device: *const c_void,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    tracing::warn!("input: reading callbacks are never called");
    token(out)
}

/// Device callbacks run on our poll thread when a device comes or goes.
/// Enumeration reports the devices already there: blocking on the caller's
/// thread before we return (the title registers holding a lock its callback
/// takes again), asynchronous on the next poll.
extern "system" fn register_device(
    this: This,
    device: *const Device,
    kind: u32,
    status: u32,
    enumeration: u32,
    context: *mut c_void,
    callback: Option<DeviceCallback>,
    out: *mut u64,
) -> HRESULT {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let hub = hub(this);
    let registration = Registration {
        token: NEXT_TOKEN.fetch_add(1, Ordering::Relaxed),
        device: device as usize,
        kind,
        status,
        context: context as usize,
        callback,
    };
    let mut found = Vec::new();
    {
        let mut state = hub.state();
        if enumeration != 0 && status & STATUS_CONNECTED != 0 {
            let now = now();
            found = (0..DEVICES)
                .filter(|&i| state.slots[i].connected && registration.matches(&hub.devices, i))
                .map(|i| registration.event(i, now, STATUS_CONNECTED, 0))
                .collect();
        }
        tracing::debug!(
            kind = format_args!("{kind:#x}"),
            enumeration,
            devices = found.len(),
            "input: device callback registered"
        );
        state.callbacks.push(registration);
        if enumeration == ASYNC_ENUMERATION {
            state.pending.append(&mut found);
        }
    }
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(registration.token) };
    }
    hub.deliver(found);
    S_OK
}
/// Guide button and keyboard layout callbacks: neither ever changes here.
extern "system" fn register_other(
    _: This,
    _device: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    token(out)
}

fn forget(this: This, token: u64) {
    let mut state = hub(this).state();
    state.callbacks.retain(|r| r.token != token);
    state.pending.retain(|e| e.registration.token != token);
}
extern "system" fn stop_callback(this: This, token: u64) {
    forget(this, token);
}
/// Stops the callback, then waits up to `timeout` µs for a call of it that
/// is running; false on time-out, or from inside that callback (it cannot
/// wait for itself), as documented. Either way it is never called again.
extern "system" fn unregister_callback(this: This, token: u64, timeout: u64) -> bool {
    forget(this, token);
    let hub = hub(this);
    let me = std::thread::current().id();
    let deadline = Instant::now().checked_add(Duration::from_micros(timeout));
    let mut state = hub.state();
    loop {
        let running = state.running.iter().filter(|r| r.0 == token);
        if running.clone().any(|r| r.1 == me) {
            return false;
        }
        if running.count() == 0 {
            return true;
        }
        state = match deadline {
            None => hub.returned.wait(state).unwrap_or_else(PoisonError::into_inner),
            Some(deadline) => {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let waited = hub.returned.wait_timeout(state, left);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
        };
    }
}

/// Dispatcher and aggregate device: no title of ours asks for them.
extern "system" fn create_dispatcher(_: This, out: Out) -> HRESULT {
    tracing::warn!("input: dispatcher not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn create_aggregate(_: This, _kind: u32, out: Out) -> HRESULT {
    tracing::warn!("input: aggregate device not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn find_by_id(this: This, id: *const [u8; 32], out: Out) -> HRESULT {
    if id.is_null() || out.is_null() {
        return fail(out, E_INVALIDARG);
    }
    // SAFETY: checked non-null; the title passes a device id.
    let id = unsafe { &*id };
    match hub(this).devices.iter().find(|d| d.info.id == *id) {
        Some(device) => {
            // SAFETY: checked non-null.
            unsafe { out.write((device as *const Device).cast()) };
            S_OK
        }
        None => fail(out, DEVICE_NOT_FOUND),
    }
}
/// Lookup by object, platform handle or platform string: our devices have
/// none of these.
extern "system" fn find_device(_: This, _value: *const c_void, out: Out) -> HRESULT {
    fail(out, DEVICE_NOT_FOUND)
}
extern "system" fn enable_oem_device(
    _: This,
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _collection: u8,
) -> HRESULT {
    S_OK
}
extern "system" fn set_focus_policy(_: This, _policy: u32) {}

static INPUT: Table<22> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    timestamp as *const (),           // 0x18
    current_reading as *const (),     // 0x20
    next_reading as *const (),        // 0x28
    previous_reading as *const (),    // 0x30
    temporal_reading as *const (),    // 0x38
    register_reading as *const (),    // 0x40
    register_device as *const (),     // 0x48
    register_other as *const (),      // 0x50 guide button
    register_other as *const (),      // 0x58 keyboard layout
    stop_callback as *const (),       // 0x60
    unregister_callback as *const (), // 0x68
    create_dispatcher as *const (),   // 0x70
    create_aggregate as *const (),    // 0x78
    find_by_id as *const (),          // 0x80
    find_device as *const (),         // 0x88 by object
    find_device as *const (),         // 0x90 by platform handle
    find_device as *const (),         // 0x98 by platform string
    enable_oem_device as *const (),   // 0xa0
    set_focus_policy as *const (),    // 0xa8
]);

extern "system" fn device_info(this: *const Device) -> *const DeviceInfo {
    // SAFETY: one of our devices.
    unsafe { &(*this).info }
}
extern "system" fn device_status(this: *const Device) -> u32 {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.hub().state().slots[device.index].connected {
        STATUS_CONNECTED
    } else {
        0
    }
}
// shortcut: trigger motors are dropped. XInput has none; SDL drives them
// (`SDL_RumbleGamepadTriggers`) on pads that have them, and is not asked to.
// The title sends trigger levels in slot 0x50.
extern "system" fn set_rumble(this: *const Device, params: *const [f32; 4]) {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.index >= PADS {
        return;
    }
    let [low, high, left_trigger, right_trigger] = if params.is_null() {
        [0.0; 4]
    } else {
        // SAFETY: checked non-null; four motor levels.
        unsafe { *params }
    };
    if playstation::enabled() {
        playstation::set_levels(left_trigger, right_trigger);
    }
    let speed = |level: f32| (level.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    // The call returns at once, as the API's does: the levels are left for
    // the rumble thread, which sets the newest on the host. The title calls
    // this from its input update; the host's call can block, and under the
    // source's lock it held up the readings as well.
    let asked = Instant::now();
    let wanted = RUMBLE_SET | u64::from(speed(low)) << 16 | u64::from(speed(high));
    device.hub().rumble[device.index].store(wanted, Ordering::Relaxed);
    stats::rumble(asked.elapsed());
}

const RUMBLE_SET: u64 = 1 << 32;
extern "system" fn unsupported<const SLOT: usize>(_: *const c_void) -> HRESULT {
    tracing::warn!(
        slot = format_args!("{SLOT:#x}"),
        "input device: method not implemented"
    );
    E_NOTIMPL
}

static DEVICE: Table<21> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    device_info as *const (),         // 0x18
    device_status as *const (),       // 0x20
    unsupported::<0x28> as *const (), // battery
    unsupported::<0x30> as *const (), // force feedback
    unsupported::<0x38> as *const (), //
    unsupported::<0x40> as *const (), //
    unsupported::<0x48> as *const (), // haptics
    set_rumble as *const (),          // 0x50
    unsupported::<0x58> as *const (), // input synchronization
    unsupported::<0x60> as *const (), //
    unsupported::<0x68> as *const (), // power off
    unsupported::<0x70> as *const (), // raw device access
    unsupported::<0x78> as *const (), //
    unsupported::<0x80> as *const (), //
    unsupported::<0x88> as *const (), //
    unsupported::<0x90> as *const (), //
    unsupported::<0x98> as *const (), //
    unsupported::<0xa0> as *const (), //
]);

fn reading<'a>(this: *const Reading) -> &'a Reading {
    // SAFETY: a reading we handed out and the title still holds.
    unsafe { &*this }
}
extern "system" fn reading_add_ref(this: *const Reading) -> u32 {
    reading(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
extern "system" fn reading_release(this: *const Reading) -> u32 {
    let left = reading(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference is gone; `Ref::new` boxed it.
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}
extern "system" fn input_kind(this: *const Reading) -> u32 {
    reading(this).kind()
}
extern "system" fn sequence_number(this: *const Reading, kind: u32) -> u64 {
    let reading = reading(this);
    if reading.kind() & kind != 0 {
        reading.sequence
    } else {
        0
    }
}
extern "system" fn reading_timestamp(this: *const Reading) -> u64 {
    reading(this).timestamp
}
extern "system" fn reading_device(this: *const Reading, out: *mut *const Device) {
    if !out.is_null() {
        // SAFETY: checked non-null; devices need no reference.
        unsafe { out.write(reading(this).device) };
    }
}
extern "system" fn key_count(this: *const Reading) -> u32 {
    match &reading(this).value {
        Value::Keys(keys) => keys.len() as u32,
        Value::Pad(_) => 0,
    }
}
extern "system" fn key_state(this: *const Reading, count: u32, out: *mut KeyState) -> u32 {
    let Value::Keys(keys) = &reading(this).value else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let n = keys.len().min(count as usize);
    // SAFETY: the title passes room for `count` keys.
    unsafe { std::ptr::copy_nonoverlapping(keys.as_ptr(), out, n) };
    n as u32
}
extern "system" fn gamepad_state(this: *const Reading, out: *mut PadState) -> bool {
    match &reading(this).value {
        Value::Pad(state) if !out.is_null() => {
            // SAFETY: checked non-null.
            unsafe { out.write(*state) };
            true
        }
        _ => false,
    }
}
/// Kinds our devices do not have: no count, no state.
extern "system" fn nothing(_: *const c_void) -> usize {
    0
}

static READING: Table<25> = Table([
    no_interface as *const (),      // 0x00
    reading_add_ref as *const (),   // 0x08
    reading_release as *const (),   // 0x10
    input_kind as *const (),        // 0x18
    sequence_number as *const (),   // 0x20
    reading_timestamp as *const (), // 0x28
    reading_device as *const (),    // 0x30
    nothing as *const (),           // 0x38 raw report
    nothing as *const (),           // 0x40 controller axes, buttons, switches
    nothing as *const (),           // 0x48
    nothing as *const (),           // 0x50
    nothing as *const (),           // 0x58
    nothing as *const (),           // 0x60
    nothing as *const (),           // 0x68
    key_count as *const (),         // 0x70
    key_state as *const (),         // 0x78
    nothing as *const (),           // 0x80 mouse
    nothing as *const (),           // 0x88 touch
    nothing as *const (),           // 0x90
    nothing as *const (),           // 0x98 motion
    nothing as *const (),           // 0xa0 arcade stick
    nothing as *const (),           // 0xa8 flight stick
    gamepad_state as *const (),     // 0xb0
    nothing as *const (),           // 0xb8 racing wheel
    nothing as *const (),           // 0xc0 UI navigation
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "gameinput",
        dlls: &["gameinput.dll"],
        // Titles import it by ordinal only.
        exports: vec![HleExport {
            name: "#1",
            address: GameInputCreate as *const () as usize,
        }],
    }
}

/// Host input: XInput pads, the keyboard while our process has focus.
mod host {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
    };
    use windows_sys::Win32::UI::Input::XboxController::{
        XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_BACK,
        XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_THUMB,
        XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB, XINPUT_GAMEPAD_START,
        XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION, XInputGetState,
        XInputSetState,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    use super::*;

    /// Asking XInput about an empty slot is slow (up to 67 ms),
    /// so a thread of its own does it, this often
    /// ([`empty_slots`]); the poll thread asks only about slots with a pad.
    const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);
    /// Per host slot: a pad was there when it was last asked about.
    static CONNECTED: [std::sync::atomic::AtomicBool; PADS] = [const { std::sync::atomic::AtomicBool::new(false) }; PADS];
    /// A trigger pressed past this counts as down in the edge lines.
    const TRIGGER_DOWN: u8 = 128;

    /// Asks XInput about every slot that had no pad when last asked.
    fn empty_slots() {
        for (slot, connected) in CONNECTED.iter().enumerate() {
            if connected.load(Ordering::Relaxed) {
                continue;
            }
            let mut state = XINPUT_STATE::default();
            let asked = Instant::now();
            // SAFETY: room for the state.
            let found = unsafe { XInputGetState(slot as u32, &mut state) } == 0;
            stats::get_state(asked.elapsed(), false);
            connected.store(found, Ordering::Relaxed);
        }
    }

    const BUTTONS: [(u16, u32); 14] = [
        (XINPUT_GAMEPAD_START, MENU),
        (XINPUT_GAMEPAD_BACK, VIEW),
        (XINPUT_GAMEPAD_A, A),
        (XINPUT_GAMEPAD_B, B),
        (XINPUT_GAMEPAD_X, X),
        (XINPUT_GAMEPAD_Y, Y),
        (XINPUT_GAMEPAD_DPAD_UP, UP),
        (XINPUT_GAMEPAD_DPAD_DOWN, DOWN),
        (XINPUT_GAMEPAD_DPAD_LEFT, LEFT),
        (XINPUT_GAMEPAD_DPAD_RIGHT, RIGHT),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, LEFT_SHOULDER),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, RIGHT_SHOULDER),
        (XINPUT_GAMEPAD_LEFT_THUMB, LEFT_STICK),
        (XINPUT_GAMEPAD_RIGHT_THUMB, RIGHT_STICK),
    ];

    /// Raw values, no dead zone: titles apply their own.
    pub(super) fn convert(pad: &XINPUT_GAMEPAD) -> PadState {
        let stick = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
        PadState {
            buttons: BUTTONS
                .iter()
                .filter(|(host, _)| pad.wButtons & host != 0)
                .fold(0, |all, (_, bit)| all | bit),
            left_trigger: f32::from(pad.bLeftTrigger) / 255.0,
            right_trigger: f32::from(pad.bRightTrigger) / 255.0,
            left_x: stick(pad.sThumbLX),
            left_y: stick(pad.sThumbLY),
            right_x: stick(pad.sThumbRX),
            right_y: stick(pad.sThumbRY),
        }
    }

    /// Our button bits as XInput's.
    pub(super) fn xinput_buttons(buttons: u32) -> u16 {
        BUTTONS.iter().filter(|(_, bit)| buttons & bit != 0).fold(0, |all, (host, _)| all | host)
    }

    /// Native PlayStation HID pad IDs currently assigned to each slot.
    static PS_SLOT_IDS: [AtomicU64; PADS] = [const { AtomicU64::new(u64::MAX) }; PADS];


    #[derive(Default)]
    pub(super) struct Host {
        packets: Packets,
        ps_cache: Vec<(u64, PadState)>,
    }

    impl Source for Host {
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            // The slots are asked about once here, so that the first poll
            // sees the pads there are, then by a thread of their own.
            static EMPTY: std::sync::Once = std::sync::Once::new();
            EMPTY.call_once(|| {
                empty_slots();
                std::thread::spawn(|| {
                    larp_tracy::thread_name("gameinput: empty slots");
                    loop {
                        std::thread::sleep(EMPTY_SLOT_RECHECK);
                        empty_slots();
                    }
                });
            });
            if slot == 0 {
                self.ps_cache = if super::playstation::mode() == super::playstation::Mode::Off {
                    Vec::new()
                } else {
                    super::playstation::pads()
                };
            }
            if CONNECTED[slot].load(Ordering::Relaxed) {
                let mut state = XINPUT_STATE::default();
                let asked = Instant::now();
                // SAFETY: room for the state.
                let failed = unsafe { XInputGetState(slot as u32, &mut state) } != 0;
                stats::get_state(asked.elapsed(), !failed);
                if !failed {
                    PS_SLOT_IDS[slot].store(u64::MAX, Ordering::Relaxed);
                    let down = u32::from(state.Gamepad.wButtons)
                        | (u32::from(state.Gamepad.bLeftTrigger >= TRIGGER_DOWN) << 16)
                        | (u32::from(state.Gamepad.bRightTrigger >= TRIGGER_DOWN) << 17);
                    let pad = convert(&state.Gamepad);
                    self.packets.read(slot, state.dwPacketNumber, down, &pad);
                    super::note_pad_kind(pad.buttons, false);
                    return Some(pad);
                }
                CONNECTED[slot].store(false, Ordering::Relaxed);
                self.packets.gone(slot);
            }
            // Fall back to native PlayStation HID pads (DualSense / DualShock 4) in empty slots.
            if let Some((ps_id, ps_pad)) = super::playstation::hid_for_slot(slot, &self.ps_cache, |i| {
                PS_SLOT_IDS[i].load(Ordering::Relaxed)
            }) {
                PS_SLOT_IDS[slot].store(ps_id, Ordering::Relaxed);
                super::note_pad_kind(ps_pad.buttons, true);
                return Some(ps_pad);
            }
            PS_SLOT_IDS[slot].store(u64::MAX, Ordering::Relaxed);
            None
        }

        fn keys(&mut self) -> Vec<KeyState> {
            keys()
        }

        fn rumbler(&self) -> Rumbler {
            Box::new(|slot, low, high| {
                let ps_id = PS_SLOT_IDS[slot].load(Ordering::Relaxed);
                if ps_id != u64::MAX {
                    super::playstation::rumble(ps_id, low, high);
                    return;
                }
                let speeds = XINPUT_VIBRATION {
                    wLeftMotorSpeed: low,
                    wRightMotorSpeed: high,
                };
                let asked = Instant::now();
                // SAFETY: a valid vibration; an empty slot just fails.
                unsafe { XInputSetState(slot as u32, &speeds) };
                stats::set_state(asked.elapsed());
            })
        }
    }

    /// [nvfix] A key for the host's browser, sound, media or programs (Browser Back to Launch App 2):
    /// nothing of the title's. A program or a headset may leave one down for good (Play/Pause was
    /// seen so), and it then counted as something held at every poll.
    pub(super) fn host_key(vk: u8) -> bool {
        (0xA6..=0xB7).contains(&vk)
    }

    /// Keys held down while our process has focus, none without it.
    pub(super) fn keys() -> Vec<KeyState> {
        let mut down = Vec::new();
        if focused() {
            // Left/right modifier keys only, as devices report them; no
            // mouse buttons (below 0x08).
            let held: Vec<u8> = (0x08..=0xFE_u8)
                .filter(|vk| !(0x10..=0x12).contains(vk) && !down.contains(vk) && !host_key(*vk))
                // SAFETY: plain queries.
                .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0)
                .collect();
            down.extend(held);
        }
        down.into_iter()
            .map(|vk| KeyState {
                // SAFETY: plain query.
                scan_code: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) },
                virtual_key: vk,
                // shortcut: no characters (code point 0);
                // the title reads scan codes and virtual keys only.
                ..Default::default()
            })
            .collect()
    }

    /// The foreground window is one of ours (the title's or our fallback).
    fn focused() -> bool {
        let mut process = 0;
        // SAFETY: plain queries; a null window gives process 0.
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
            process == GetCurrentProcessId()
        }
    }

}

/// `LARP_TRAINER=1` (off by default): a page shared with a mod menu running inside the title
/// (the Z-ROX trainer). We publish the host pads' buttons there, and while the menu says it is
/// open, the buttons that drive it (D-pad, A, B, LB, RB) are held back from the title, so they
/// move the menu and not the game. The menu writes a heartbeat; one that stops (the menu gone)
/// ends the hold within a second. Without the switch no page is mapped and nothing changes.
///
/// Ported from Darner / Zettrox's `cgbj-controller-hold.patch` (Z-ROX), GPL-3.0.
mod menu_share {
    use super::{A, B, DOWN, LEFT, LEFT_SHOULDER, RIGHT, RIGHT_SHOULDER, UP};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant};

    /// "ZROX" in the address, 64 KiB aligned; the menu looks for the page here.
    pub const ADDRESS: usize = 0x5A52_4F58_0000;
    const MAGIC: u32 = 0x5A52_4F58;
    const MENU_BUTTONS: u32 = UP | DOWN | LEFT | RIGHT | A | B | LEFT_SHOULDER | RIGHT_SHOULDER;

    #[repr(C)]
    struct Page {
        magic: AtomicU32,
        version: AtomicU32,
        buttons: AtomicU32,
        menu_open: AtomicU32,
        heartbeat: AtomicU32,
    }

    static PAGE: LazyLock<Option<&'static Page>> =
        LazyLock::new(|| if super::super::trainer() { map() } else { None });
    static BEAT: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));

    #[cfg(windows)]
    fn map() -> Option<&'static Page> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        // SAFETY: a fresh committed page at a fixed address, or null if it is taken.
        let at = unsafe { VirtualAlloc(ADDRESS as *const _, 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        if at as usize != ADDRESS {
            tracing::info!("trainer menu page not mapped (address taken)");
            return None;
        }
        // SAFETY: committed, zeroed, ours for the process' life; only atomics live there.
        let page = unsafe { &*(at as *const Page) };
        page.version.store(1, Ordering::Relaxed);
        page.magic.store(MAGIC, Ordering::Release);
        tracing::info!("trainer menu page mapped (LARP_TRAINER=1)");
        Some(page)
    }

    #[cfg(not(windows))]
    fn map() -> Option<&'static Page> {
        None
    }

    /// Publishes the host pads' `buttons`; returns the buttons to hold back from the title.
    pub fn exchange(buttons: u32) -> u32 {
        let Some(page) = *PAGE else { return 0 };
        page.buttons.store(buttons, Ordering::Release);
        if page.menu_open.load(Ordering::Acquire) != 1 {
            return 0;
        }
        let beat = page.heartbeat.load(Ordering::Acquire);
        let mut last = BEAT.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if last.0 != beat || last.1.is_none() {
            *last = (beat, Some(now));
        }
        if last.1.is_some_and(|t| now.duration_since(t) > Duration::from_secs(1)) {
            return 0;
        }
        MENU_BUTTONS
    }
}

#[cfg(test)]
mod create_tests {
    use super::create_tap;

    /// One test, in order: [`create_tap`] keeps its state in statics.
    #[test]
    fn create_alone_taps_at_release_and_a_chord_does_not() {
        // A tap: nothing while held, the switch when let go, nothing after.
        assert!(!create_tap(true, false));
        assert!(!create_tap(true, false));
        assert!(create_tap(false, false));
        assert!(!create_tap(false, false));
        // Create + Options: the menu's chord, no switch when let go, even if Options goes first.
        assert!(!create_tap(true, false));
        assert!(!create_tap(true, true));
        assert!(!create_tap(true, false));
        assert!(!create_tap(false, false));
        // The next tap switches again.
        assert!(!create_tap(true, false));
        assert!(create_tap(false, false));
    }
}

#[cfg(test)]
mod guide_tests {
    use super::*;

    /// [nvfix] Our buttons as XInput's; Guide only after the hold.
    #[test]
    fn pad_buttons_are_xinputs() {
        assert_eq!(as_xinput(A | B | UP | LEFT_SHOULDER | MENU | VIEW), 0x1000 | 0x2000 | 0x0001 | 0x0100 | 0x0010 | 0x0020);
        assert_eq!(as_xinput(GUIDE | CREATE), 0, "the host's own buttons are not XInput's");
    }

    #[test]
    fn the_hosts_media_keys_are_not_the_titles() {
        // Play/Pause, volume up, Browser Back.
        assert!([0xB3, 0xAF, 0xA6].into_iter().all(host::host_key));
        // Right Alt, ";" and the letters are.
        assert!(![0xA5, 0xBA, b'W', 0x1B].into_iter().any(host::host_key));
    }

    /// One test, in order: [`guide_hold`] keeps its state in statics. A tap is the mods' (nothing
    /// is closed); held for half a second, the others' lists are closed once, until let go.
    #[test]
    fn a_tap_is_the_mods_and_a_hold_is_homesteads() {
        assert!(!guide_hold(true));
        assert!(!guide_hold(false), "a quick tap closes nothing");
        assert!(!guide_hold(true));
        std::thread::sleep(GUIDE_HOLD + Duration::from_millis(50));
        assert!(guide_hold(true), "held half a second: a hold");
        assert!(!guide_hold(true), "once a press");
        assert!(!guide_hold(false));
        assert!(!GUIDE_LONG.load(Ordering::Relaxed));
    }

    /// With Homestead: the touchpad is a tap of View for the title however long it is held, and
    /// the PS button is View once held a moment.
    #[test]
    fn homestead_s_view_is_the_ps_button_held_and_the_touchpad_a_tap() {
        let ms = Duration::from_millis;
        assert!(homestead_title_view(Some(ms(0)), None), "the touchpad's press: View");
        assert!(!homestead_title_view(Some(ms(400)), None), "held on: no more View, no wheel");
        assert!(!homestead_title_view(None, Some(ms(100))), "a PS tap is the mods'");
        assert!(homestead_title_view(None, Some(ms(300))), "PS held: View, the wheel");
        assert!(!homestead_title_view(None, None));
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;

    /// [nvfix] Asked to close the mods' overlays, their XInput shows B for a moment, then not.
    #[test]
    fn closing_presses_b_until_the_mod_says_closed() {
        let step = CLOSE_PRESS + Duration::from_millis(40);
        // Unknown (no mod log): two presses, then nothing.
        modlist::set_for_test(modlist::State::Unknown);
        close_mod_overlays();
        assert!(xinput_close_press(), "pressed");
        std::thread::sleep(step);
        assert!(!xinput_close_press(), "let go between");
        std::thread::sleep(CLOSE_PRESS);
        assert!(xinput_close_press(), "pressed again");
        std::thread::sleep(CLOSE_PRESS);
        assert!(!xinput_close_press(), "let go");
        // Open: pressed again and again until the log says closed.
        modlist::set_for_test(modlist::State::Open);
        close_mod_overlays();
        for n in 0..3 {
            assert!(xinput_close_press(), "press {n}");
            std::thread::sleep(step);
            assert!(!xinput_close_press(), "let go {n}");
            std::thread::sleep(CLOSE_PRESS - Duration::from_millis(40) + Duration::from_millis(10));
        }
        modlist::set_for_test(modlist::State::Closed);
        assert!(!xinput_close_press(), "closed: no more presses");
        // Closed: nothing is sent.
        close_mod_overlays();
        assert!(!xinput_close_press(), "nothing to close");
    }
}
