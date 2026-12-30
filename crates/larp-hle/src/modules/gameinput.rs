//! `gameinput.dll`: input devices from the host. The title gets two: one
//! gamepad and the keyboard, both connected from the start to the end.
//!
//! The host's pads (host slots 0-3) come from SDL3 when its DLL is there
//! and starts (`sdl`: XInput's pads and the DualShock 4 and DualSense
//! too), else from XInput (`host`). Every poll they are joined into the one
//! gamepad ([`merged`]), with the keyboard's and mouse's stand-in presses
//! on top (`FALLBACK_BUTTONS`, or `mnk` with a bindings file). The title
//! is one player's: which host slot a pad sits in, what else the host lists
//! as a pad ahead of it (a keyboard's analog-joystick interface, a virtual
//! pad), and a pad that sleeps, goes and comes back in another slot are
//! then nothing the title has to follow: its device never changes.
//!
//! A poll thread turns host state into readings (a new one per change).
//! `LARP_INPUT_SCRIPT` plays a script of presses on host slot 0 (`script`).
#![allow(non_snake_case)]
// Title code calls these through the objects, passing pointers the real API
// would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::xasync::{E_INVALIDARG, E_NOTIMPL};
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleExport, HleModule};

mod feedback;
mod haptics;
pub(crate) mod menumouse;
pub mod mnk;
pub mod homestead;
mod modlist;
pub mod playstation;
mod ps5_trigger;
pub(crate) mod sticks;
mod taps;
mod touchpad;
pub(crate) use feedback::set_feedback_strength;
use feedback::{Feedback, Motors};
pub(crate) use mnk::aim_settings;

/// The F10 settings menu has the input.
pub(crate) fn f10_open() -> bool {
    mnk::MENU_OPEN.load(Ordering::Relaxed)
}
mod script;
mod sdl;
mod stats;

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
const BUMPERS: u32 = LEFT_SHOULDER | RIGHT_SHOULDER;
const AIRCRAFT_STYLE_BUTTONS: u32 = BUMPERS | X | A;
const LEFT_STICK: u32 = 0x1000;
const RIGHT_STICK: u32 = 0x2000;
/// [nvfix] The PS button: the host's only, never given to the title, whose pad has no such button
/// ([`menu_input`] takes it off). Held, it is Homestead's View ([`ps_held`]), which opens its wheel.
const GUIDE: u32 = 0x8000_0000;
/// [nvfix] A PlayStation pad's Create button: the host's only, never given to the title (its map
/// is the touchpad's press, View). Tapped, it switches the first-person view; held with Options, or
/// with both bumpers, it is View in the menu's chords ([`menu_input`]).
const CREATE: u32 = 0x4000_0000;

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


/// Host pad slots: what the host's source lists, joined into [`PAD`].
const PADS: usize = 4;
/// The title's devices: the gamepad, the keyboard.
const PAD: usize = 0;
const KEYBOARD: usize = 1;
const DEVICES: usize = 2;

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

/// The kind of device the player used last, for live auto-switching prompts
/// (`LARP_PROMPTS=auto`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastInput {
    /// A key, a mouse button/wheel, or deliberate mouse movement.
    KeyboardMouse,
    /// An Xbox / generic host pad read through XInput or SDL.
    Pad,
    /// A DualSense / DualSense Edge / DualShock 4 read over native HID or SDL.
    PlayStationPad,
}

/// [`LastInput`] encoded as a u8; 0 until any input is seen.
static LAST_INPUT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

impl LastInput {
    const fn code(self) -> u8 {
        match self {
            Self::KeyboardMouse => 1,
            Self::Pad => 2,
            Self::PlayStationPad => 3,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::KeyboardMouse),
            2 => Some(Self::Pad),
            3 => Some(Self::PlayStationPad),
            _ => None,
        }
    }
}

/// Returns `true` if any XInput controller (Xbox / XInput-compatible pad) is
/// currently connected on slots 0..4. Used at startup so auto-switching prompts
/// pick Xbox icons as the base icon movie instead of keyboard key caps.
pub fn xinput_connected() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
        for slot in 0..4u32 {
            // SAFETY: plain-data struct zeroed and filled by XInputGetState.
            let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
            if unsafe { XInputGetState(slot, &mut state) } == 0 {
                return true;
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Installs the DualSense adaptive-trigger, R2 vehicle notch, PS5 rumble curve,
/// dynamic light bar and USB PadHaptics hooks (ported from larpcity/larp
/// #1525/#1380/#1672). Call once the title is mapped, before it runs.
pub fn install_dualsense_triggers() {
    #[cfg(windows)]
    {
        playstation::install_hook();
        haptics::install();
    }
}

/// Stops rumble and releases DualSense adaptive triggers on all open
/// PlayStation pads (larpcity/larp#875); `true` when a pad was told to.
pub fn stop_playstation_rumble() -> bool {
    #[cfg(windows)]
    {
        playstation::stop_rumble()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Releases DualSense adaptive triggers, stops rumble on PlayStation pads and
/// stops USB PadHaptics. Safe from any exit path, more than once.
pub fn shutdown() {
    #[cfg(windows)]
    {
        haptics::stop();
        playstation::stop_rumble();
    }
}

pub(crate) fn note_input(input: LastInput) {
    LAST_INPUT.store(input.code(), Ordering::Relaxed);
}

/// The kind of device the player used last; `None` until any input is seen.
pub fn last_input() -> Option<LastInput> {
    LastInput::from_code(LAST_INPUT.load(Ordering::Relaxed))
}

/// [nvfix] The last thing used was a PlayStation pad (a mod's prompts show its buttons).
pub fn playstation_pad_last() -> bool {
    last_input() == Some(LastInput::PlayStationPad)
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

/// Raw host diagnostics for either source. A packet can belong to a pad
/// excluded by input selection, so it must never change the active device.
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
    /// changes) and what is down (in [`Packets::down`]'s layout).
    fn read(&mut self, slot: usize, packet: u32, down: u32) {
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
    /// State and connection ID from the same sample. XInput only identifies the slot.
    fn pad(&mut self, slot: usize) -> Option<(PadState, u32)>;
    /// Whether the pad in host slot `slot` is a PlayStation controller.
    fn pad_is_playstation(&self, _slot: usize) -> bool {
        false
    }
    /// Overlay the script after sampling host activity. Report its own B even during overlap.
    fn apply_script(&mut self, _slot_zero: &mut Option<PadState>) -> bool {
        false
    }
    /// Keys held down; none while the title's window lacks focus.
    fn keys(&mut self) -> Vec<KeyState>;
    /// Whether F10 may listen. A script drives it in a hidden window too.
    fn focused(&self) -> bool {
        true
    }
    /// What sets a pad's motor speeds on the host (slot; low frequency,
    /// left; high frequency, right). Apart from the source: the host's call
    /// can block, and must not hold up the readings.
    fn rumbler(&self) -> Rumbler;
}

type Rumbler = Box<dyn FnMut(usize, Motors) + Send>;

fn fallback(keys: &[KeyState]) -> PadState {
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

/// The host's pads as one: every button held on any of them, each trigger
/// its furthest press, each stick the one pushed furthest. It is how the
/// title itself joins the devices of one player, so a second pad in the
/// player's hands, or lying on the desk, acts as it would there.
fn merged(pads: &[Option<PadState>]) -> PadState {
    let reach = |x: f32, y: f32| x * x + y * y;
    let mut all = PadState::default();
    for pad in pads.iter().flatten() {
        all.buttons |= pad.buttons;
        all.left_trigger = all.left_trigger.max(pad.left_trigger);
        all.right_trigger = all.right_trigger.max(pad.right_trigger);
        if reach(pad.left_x, pad.left_y) > reach(all.left_x, all.left_y) {
            (all.left_x, all.left_y) = (pad.left_x, pad.left_y);
        }
        if reach(pad.right_x, pad.right_y) > reach(all.right_x, all.right_y) {
            (all.right_x, all.right_y) = (pad.right_x, pad.right_y);
        }
    }
    all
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

/// Virtual key for the performance overlay. Zero leaves every key to the game.
static PERF_KEY: AtomicU8 = AtomicU8::new(0x78);

pub(crate) fn is_perf_key(vk: u8) -> bool {
    vk != 0 && vk == PERF_KEY.load(Ordering::Relaxed)
}

pub(crate) fn set_perf_key(vk: u8) {
    larp_gpu::overlay::advisor::set_dismiss_overridden(vk == ALERT_KEY);
    if PERF_KEY.swap(vk, Ordering::Relaxed) != vk {
        mnk::refresh_flight_keys();
    }
}

/// Track physical edges on the poll thread, even while disabled or capturing.
/// A key held across a live change must be released before it can toggle.
/// While F10 is open, keep Page Up / Page Down working as its tab keys.
fn perf_key(mut keys: Vec<KeyState>, toggle: impl FnOnce()) -> Vec<KeyState> {
    thread_local! {
        static HELD: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let key = PERF_KEY.load(Ordering::Relaxed);
    let was_held = HELD.with_borrow_mut(|held| {
        let previous = held.contains(&key);
        held.clear();
        held.extend(keys.iter().map(|k| k.virtual_key));
        previous
    });
    let menu_tab_key = mnk::menu_open() && matches!(key, 0x21 | 0x22);
    if key != 0 && !mnk::capturing_rebind() && !menu_tab_key {
        let before = keys.len();
        keys.retain(|k| k.virtual_key != key);
        if keys.len() != before && !was_held {
            toggle();
        }
    }
    keys
}

/// The performance advisor's key (`larp_gpu::overlay::advisor::hotkey`):
/// a press dismisses the alert shown for the rest of the session, or with
/// `perf_alerts = always` hides and shows the limiter bar. F11, because F8
/// cycles the vehicle auto-center (`mnk`, and the pass recorder in
/// diagnostics builds) and F5, F6, F7, F9 and F10 are taken too. The title
/// keeps the key when the press did nothing (no alert shown). Only keys the
/// settings menu left reach it ([`hotkeys_and_menu`]).
const ALERT_KEY: u8 = 0x7A;

/// The layer's keys, then the settings menu, then the advisor's key: F10's
/// key rebinding hears F11 first (the advisor shows nothing over the menu
/// anyway), and the advisor only gets it with the menu closed.
fn hotkeys_and_menu(
    pad: PadState,
    keys: Vec<KeyState>,
    back: crate::settings::BackPads,
    any_pad: bool,
) -> (Option<PadState>, Vec<KeyState>, u32) {
    // [nvfix] the menu's own chords (Create with Options, the bumpers with View) are in `menu_input`
    let keys = perf_key(keys, larp_gpu::overlay::perf::toggle);
    let (pad, keys, menu_block) = menu_input(pad, keys, any_pad, back);
    (pad, alert_key(keys), menu_block)
}

fn alert_key(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let held = keys.iter().any(|k| k.virtual_key == ALERT_KEY);
    if HELD.swap(held, Ordering::Relaxed) != held && held {
        TAKEN.store(larp_gpu::overlay::advisor::hotkey(), Ordering::Relaxed);
    }
    if held && TAKEN.load(Ordering::Relaxed) {
        keys.retain(|k| k.virtual_key != ALERT_KEY);
    }
    keys
}

#[test]
fn the_alert_key_is_the_one_the_alerts_name_and_no_other_hotkey() {
    assert_eq!(mnk::vk_name(ALERT_KEY), larp_gpu::overlay::advisor::DISMISS_KEY);
    // The default overlay key and the fixed shortcuts do not conflict with F11.
    assert!(!(0x74..=0x79).contains(&ALERT_KEY));
    // With no alert shown the title keeps the key.
    let key = |virtual_key| KeyState { virtual_key, ..Default::default() };
    let kept = alert_key(vec![key(ALERT_KEY), key(b'W')]);
    assert_eq!(kept.iter().map(|k| k.virtual_key).collect::<Vec<_>>(), [ALERT_KEY, b'W']);
    assert_eq!(alert_key(Vec::new()).len(), 0);
}

// Settings, bindings and hotkeys are process-wide.
#[cfg(test)]
fn isolated_hotkeys() -> bool {
    const CHILD: &str = "LARP_TEST_HOTKEYS";
    if std::env::var(CHILD).is_err() {
        let path = std::env::temp_dir().join(format!("larp-bindings-{}-{:?}.ini", std::process::id(), std::thread::current().id()));
        std::fs::File::create_new(&path).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env(CHILD, "1")
            .env_remove("LARP_PANEL_KEY")
            .env("LARP_MNK", "1")
            .env("LARP_MNK_BINDINGS", &path)
            .output();
        std::fs::remove_file(path).unwrap();
        let output = output.unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed;"),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return false;
    }
    true
}

#[test]
fn performance_key_loads_from_picture_and_falls_back_to_f9() {
    if !isolated_hotkeys() { return }
    let path = std::env::temp_dir().join(format!("larp-panel-boot-{}.ini", std::process::id()));
    for (value, key) in [("F12", 0x7b), ("disabled", 0), ("f10", 0x78), ("PgUp", 0x21), ("default", 0x78)] {
        std::fs::write(&path, format!("[picture]\npanel_key = {value}\n")).unwrap();
        crate::settings::load(path.clone());
        assert_eq!(PERF_KEY.load(Ordering::Relaxed), key, "{value}");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn performance_key_tracks_edges_across_live_changes_and_capture() {
    if !isolated_hotkeys() { return }
    let poll = |keys: &[u8]| {
        let mut toggled = false;
        let keys = keys.iter().map(|&virtual_key| KeyState { virtual_key, ..Default::default() }).collect();
        let left = perf_key(keys, || toggled = true);
        (toggled, left.into_iter().map(|k| k.virtual_key).collect::<Vec<_>>())
    };
    let (f9, f10, f12) = (0x78, 0x79, 0x7b);
    assert_eq!(poll(&[f9, f10]), (true, vec![f10]));
    assert_eq!(poll(&[f9, f12]), (false, vec![f12]));
    set_perf_key(f12);
    assert_eq!(poll(&[f9, f12]), (false, vec![f9]));
    assert_eq!(poll(&[f9]), (false, vec![f9]));
    assert_eq!(poll(&[f9, f12]), (true, vec![f9]));
    set_perf_key(0);
    assert_eq!(poll(&[f9, f12]), (false, vec![f9, f12]));
    poll(&[]);
    assert_eq!(poll(&[f9]), (false, vec![f9]));
    set_perf_key(f9);
    assert_eq!(poll(&[f9]), (false, vec![]));
    poll(&[]);
    mnk::set_capturing_rebind(true);
    assert_eq!(poll(&[f9]), (false, vec![f9]));
    mnk::set_capturing_rebind(false);
    assert_eq!(poll(&[f9]), (false, vec![]));
    poll(&[]);
    assert_eq!(poll(&[f9]), (true, vec![]));
}

#[test]
fn alert_key_waits_for_the_settings_menu() {
    use larp_gpu::overlay::advisor;

    if !isolated_hotkeys() { return }
    // Every press the advisor hears hides or shows its bar in Always mode.
    // [nvfix] In a folder of its own, with the classic menu, whose rows the keys walk.
    let dir = std::env::temp_dir().join(format!("larp-alert-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("menu_style.ini"), "style = classic\n").unwrap();
    let path = dir.join("settings.ini");
    std::fs::write(&path, "[picture]\nperf_alerts = always\n").unwrap();
    crate::settings::load(path.clone());
    assert_eq!(advisor::mode(), advisor::Mode::Always);
    let key = |virtual_key| KeyState { virtual_key, ..Default::default() };
    let poll = |keys: &[u8]| {
        let keys = keys.iter().map(|&vk| key(vk)).collect();
        let (_, left, _) = hotkeys_and_menu(PadState::default(), keys, Default::default(), false);
        left.into_iter().map(|k| k.virtual_key).collect::<Vec<_>>()
    };
    let press = |keys: &[u8]| {
        let left = poll(keys);
        poll(&[]);
        left
    };
    // F10 open: the menu hears F11 before the advisor or the title.
    assert_eq!(press(&[0x79]), Vec::<u8>::new());
    // Tab three times to Key bindings, then move to the first binding and press Enter.
    let downs = std::iter::repeat_n(0x28, crate::settings::first_binding_row());
    for vk in [0x09; 3].into_iter().chain(downs).chain([0x0d]) {
        assert!(press(&[vk]).is_empty());
    }
    // Capture refuses the active overlay key so players cannot create a dead
    // M&K binding, leaving the existing key intact.
    let before_binding = mnk::format_binding(mnk::CONTROLS[0].key);
    assert!(mnk::capturing_rebind());
    assert!(press(&[0x78]).is_empty());
    assert!(!mnk::capturing_rebind());
    assert_eq!(mnk::format_binding(mnk::CONTROLS[0].key), before_binding);
    // Start capture again, then verify Alt+Enter fullscreen leaves capture listening for F11.
    assert!(press(&[0x0d]).is_empty());
    assert!(mnk::capturing_rebind());
    // Fullscreen must leave the rebind listening for F11 even if Alt lifts first.
    assert!(poll(&[0xA4]).is_empty());
    assert!(poll(&[0xA4, 0x0D]).is_empty());
    assert!(press(&[0x0D]).is_empty());
    assert_eq!(press(&[ALERT_KEY]), Vec::<u8>::new());
    assert_eq!(advisor::status(), "");
    // While F10 is open, Page Up / Page Down stay available to F10 even if set as overlay key.
    set_perf_key(0x22);
    let mut toggled = false;
    let kept = perf_key(vec![key(0x22)], || toggled = true);
    assert!(!toggled && kept.len() == 1 && kept[0].virtual_key == 0x22);
    assert_eq!(press(&[0x79]), Vec::<u8>::new());
    // The overlay takes F11 before the advisor, and gives F9 back immediately.
    set_perf_key(ALERT_KEY);
    assert_eq!(press(&[ALERT_KEY, 0x78]), [0x78]);
    assert_eq!(advisor::status(), "");
    set_perf_key(0);
    assert_eq!(press(&[0x78]), [0x78]);
    assert_eq!(press(&[ALERT_KEY, b'W']), [b'W']);
    assert!(advisor::status().contains("hidden"), "{}", advisor::status());
    std::fs::remove_file(path).unwrap();
}

/// Diagnostics: F6 captures the next frame with its targets
/// (`larp_gpu::capture::key`); F8, while the pass recorder is on
/// (`larp_gpu::passrec`), starts or stops its continuous recording. The
/// title is not given a key taken here.
#[cfg(feature = "diagnostics")]
fn record_keys(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    const KEYS: [u8; 2] = [0x75, 0x77];
    static HELD: [std::sync::atomic::AtomicBool; 2] = [const { std::sync::atomic::AtomicBool::new(false) }; 2];
    let taken = [!is_perf_key(KEYS[0]), !is_perf_key(KEYS[1]) && larp_gpu::passrec::on()];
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
/// [nvfix] The host pads' triggers for the mods' XInput: left in the low byte, right above (0..=255).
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

/// A trigger's 0..1 as XInput's 0..=255.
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

// Adapted from readmet3xt-lab/Beer-by-Foxhound 58ac30e (GPL-3.0-or-later).
// Require both buttons on one routed pad. Report the held action just like
// F10 so the menu owns the rising edge and the hold after closing.
#[cfg_attr(not(test), allow(dead_code))]
fn menu_chord(pads: &[Option<PadState>; PADS], hid: Option<PadState>) -> bool {
    pads.iter().chain([&hid]).flatten().any(|pad| pad.buttons & (VIEW | MENU) == (VIEW | MENU))
}

pub(crate) fn is_alt(vk: u8) -> bool {
    matches!(vk, 0x12 | 0xA4 | 0xA5)
}

/// Menu inputs held on the host's pads (joined) and keyboard.
fn menu_held(pad: &PadState, keys: &[KeyState], back: u32, chord: bool) -> u32 {
    use crate::settings as menu;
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
        (0x2E, menu::RESET),
        (0x21, menu::PREV_PAGE),
        (0x22, menu::NEXT_PAGE),
        (0x51, menu::PREV_PAGE),
        (0x45, menu::NEXT_PAGE),
        (0x20, menu::RESET),
        (0x46, menu::RESET_ALL),
    ];
    // B is a back source of its own pad (`menu_back`).
    const BUTTONS: [(u32, u32); 9] = [
        (UP, menu::UP),
        (DOWN, menu::DOWN),
        (LEFT, menu::LEFT),
        (RIGHT, menu::RIGHT),
        (A, menu::CONFIRM),
        (LEFT_SHOULDER, menu::PREV_PAGE),
        (RIGHT_SHOULDER, menu::NEXT_PAGE),
        (X, menu::RESET),
        (Y, menu::RESET_ALL),
    ];
    let mut held = KEYS
        .iter()
        .filter(|(vk, _)| keys.iter().any(|k| k.virtual_key == *vk))
        .fold(0, |all, (_, action)| all | action);
    // Fullscreen owns Enter until it lifts. Mask only keyboard confirmation,
    // before joining the controller buttons below.
    thread_local! { static FULLSCREEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    let alt = keys.iter().any(|k| is_alt(k.virtual_key));
    FULLSCREEN.set(held & menu::CONFIRM != 0 && (alt || FULLSCREEN.get()));
    if FULLSCREEN.get() {
        held &= !menu::CONFIRM;
    }
    // Latch the direction (or no action for Alt+Tab) until Tab is released.
    // Releasing Shift or Alt first must not create another page change.
    thread_local! { static TAB: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) }; }
    if !keys.iter().any(|k| k.virtual_key == 0x09) {
        TAB.set(None);
    } else if alt {
        TAB.set(Some(0));
    } else if TAB.get().is_none() {
        let shift = keys.iter().any(|k| matches!(k.virtual_key, 0x10 | 0xA0 | 0xA1));
        TAB.set(Some(if shift { menu::PREV_PAGE } else { menu::NEXT_PAGE }));
    }
    held |= TAB.get().unwrap_or_default();
    held |= BUTTONS.iter().filter(|(bit, _)| pad.buttons & bit != 0).fold(0, |all, (_, action)| all | action);
    // The left stick as a d-pad.
    for (on, action) in [(pad.left_y > 0.5, menu::UP), (pad.left_y < -0.5, menu::DOWN), (pad.left_x < -0.5, menu::LEFT), (pad.left_x > 0.5, menu::RIGHT)] {
        if on {
            held |= action;
        }
    }
    if chord {
        held |= menu::TOGGLE;
    }
    held | back
}

/// The settings menu's share of a poll (`crate::settings`): the actions
/// held on the host's pads (joined) and keyboard. None blocks gameplay input for the entire
/// poll. During startup the advisor can still receive hotkeys that the settings menu left over.
fn menu_input(
    mut pad: PadState,
    mut keys: Vec<KeyState>,
    any_pad: bool,
    back: crate::settings::BackPads,
) -> (Option<PadState>, Vec<KeyState>, u32) {
    use crate::settings as menu;
    // [nvfix] The PS button opens and closes the menu, as F10 does; the title never sees it.
    // A PlayStation pad's Create is the host's too (`CREATE`): the chords below take it as View,
    // and tapped alone it switches the first-person view (F7). Both are taken off here, before the
    // title, whose map is the touchpad's press (View).
    let guide = pad.buttons & GUIDE != 0;
    let create = pad.buttons & CREATE != 0;
    let mut seen = pad.buttons & !(GUIDE | CREATE);
    let mut create_chord = false;
    if create {
        seen |= VIEW;
        // Options or both bumpers with it make it one of the menu's chords, not a tap.
        create_chord = pad.buttons & MENU != 0 || pad.buttons & BUMPERS == BUMPERS;
    }
    let first = pad.buttons;
    pad.buttons &= !(GUIDE | CREATE);
    let mut held = menu_held(&pad, &keys, back.held, false);
    // [nvfix] Held, the PS button is Homestead's View (its wheel), in its XInput and the title's
    // pad alike; the settings menu has the pause menu's row and the chords below. A tap is the
    // mods' (Meritline's achievements): held half a second, the list a tap opened is closed, with
    // B kept from Homestead so its wheel stays.
    let (touchpad_for, ps_for) = held_for(first);
    let homestead_pad = homestead::loaded() && last_input() == Some(LastInput::PlayStationPad);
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
        pad.buttons = (pad.buttons & !VIEW) | if homestead_title_view(touchpad_for, ps_for) { VIEW } else { 0 };
    }
    if guide_hold(guide) {
        close_mod_overlays_but_homestead();
    }
    // [nvfix] Options (the title's pause menu) or the touchpad's press (View: its map) pressed,
    // not in a chord with Create: it opens over a mod's overlay, which closes.
    {
        static PRESSED: AtomicU32 = AtomicU32::new(0);
        let now = if first & CREATE == 0 { first & (MENU | VIEW) } else { 0 };
        let before = PRESSED.swap(now, Ordering::Relaxed);
        if now & !before != 0 {
            close_mod_overlays();
        }
    }
    XINPUT_BUTTONS.store(if any_pad { 1 << 16 | u32::from(as_xinput(first)) } else { 0 }, Ordering::Relaxed);
    if any_pad && first != 0 {
        PAD_PRESSED_AT.store(EPOCH.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
    }
    XINPUT_TRIGGERS.store(
        if any_pad { trigger_byte(pad.left_trigger) | trigger_byte(pad.right_trigger) << 8 } else { 0 },
        Ordering::Relaxed,
    );
    XINPUT_STICKS.store(
        if any_pad {
            stick_word(pad.left_x) | stick_word(pad.left_y) << 16 | stick_word(pad.right_x) << 32 | stick_word(pad.right_y) << 48
        } else {
            0
        },
        Ordering::Relaxed,
    );
    if create_tap(create, create_chord) {
        held |= menu::FIRST_PERSON;
    }
    // Controller toggle for the F10 settings menu: View + Menu (Back+Start / Create+Options) or
    // LB + RB + View.
    const CHORD_VIEW_MENU: u32 = VIEW | MENU;
    const CHORD_BUMPERS_VIEW: u32 = LEFT_SHOULDER | RIGHT_SHOULDER | VIEW;
    let chord = (seen & CHORD_VIEW_MENU) == CHORD_VIEW_MENU || (seen & CHORD_BUMPERS_VIEW) == CHORD_BUMPERS_VIEW;
    if chord {
        held |= menu::TOGGLE;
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
    let pad_pressed = pad.pressed() || guide || create;
    let anything = !keys.is_empty() || pad_pressed;
    if pad_pressed && keys.is_empty() {
        pad_used();
    } else if !keys.is_empty() {
        mouse_or_keys_used();
    }
    if anything {
        // [nvfix] The new look shows the pad's buttons or the keys, by what was used last.
        let playstation = last_input() == Some(LastInput::PlayStationPad);
        menu::from_pad(pad_pressed && keys.is_empty(), playstation);
    }
    let raw_vks: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    let (taken, closing) = menu::input_with_pad_ids(held, anything, &raw_vks, back.ids);
    let pad_block = filter_menu_input(&mut pad, &mut keys, back.held, closing, chord);
    // [nvfix] The settings menu opening closes a mod's overlay.
    {
        static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let open = menu::is_open();
        if !OPEN.swap(open, Ordering::Relaxed) && open {
            close_mod_overlays();
        }
    }
    mnk::CLOSING_INPUTS.store(closing, Ordering::Release);
    mnk::set_menu_open(taken);
    if !taken {
        mnk::update_pad_cursor(pad.pressed(), !raw_vks.is_empty());
    }
    let holding = larp_gpu::pipeline::holding_input();
    larp_gpu::framewarp::set_menu_locked(taken || holding);
    if taken {
        // [nvfix] The new look just opened in play: the title sees its pause button (Options, or
        // Esc with no pad), so its pause menu is up when ours closes.
        if menu::pause_press() {
            if any_pad {
                return (Some(PadState { buttons: MENU, ..PadState::default() }), Vec::new(), 0);
            }
            let esc = KeyState { scan_code: 0x01, virtual_key: 0x1B, ..Default::default() };
            return (Some(PadState::default()), vec![esc], 0);
        }
        (None, Vec::new(), pad_block)
    } else {
        let (pad, keys) = browser_input(pad, keys);
        ((!holding).then_some(pad), keys, pad_block)
    }
}

/// [nvfix] The phone's browser (`crate::browser`): while it is up the pad and the keys are its
/// own, and the title gets its pause and map buttons, and Back where that closes the browser.
fn browser_input(pad: PadState, keys: Vec<KeyState>) -> (PadState, Vec<KeyState>) {
    use crate::browser as web;
    // A mod's app's screen (`crate::modapp`): while the mod holds and draws it, the mod reads the
    // pad itself; the title gets its pause and map buttons, and Back (the pad's B, the keyboard's
    // own Back keys) once the mod lets the screen go.
    if let Some(back) = crate::modapp::back_to_title() {
        let pad = PadState { buttons: (pad.buttons & (MENU | VIEW)) | if back { B } else { 0 }, ..Default::default() };
        let keys = if back { keys.into_iter().filter(|k| k.virtual_key == 0x1B || k.virtual_key == 0x08).collect() } else { Vec::new() };
        return (pad, keys);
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
    held |= BUTTONS.iter().filter(|(bit, _)| pad.buttons & bit != 0).fold(0, |all, (_, b)| all | b);
    if pad.right_trigger > 0.5 {
        held |= web::ENTER;
    }
    let sticks = [pad.left_x, pad.left_y, pad.right_x, pad.right_y];
    match web::pad(held, sticks) {
        web::Share::All => (pad, keys),
        web::Share::Little { back } => {
            let passed = MENU | VIEW | if back { B } else { 0 };
            (
                PadState { buttons: pad.buttons & passed, ..Default::default() },
                keys.into_iter().filter(|k| back && k.virtual_key == 0x1B).collect(),
            )
        }
    }
}

#[test]
fn menu_page_and_reset_shortcuts() {
    use crate::settings::{NEXT_PAGE, PREV_PAGE, RESET};
    let held = |buttons, vks: &[u8]| {
        let keys: Vec<_> = vks.iter().map(|&virtual_key| KeyState { virtual_key, ..Default::default() }).collect();
        menu_held(&PadState { buttons, ..Default::default() }, &keys, 0, false)
    };
    assert_eq!(held(0, &[0x09]), NEXT_PAGE);
    for shift in [0x10, 0xA0, 0xA1] {
        assert_eq!(held(0, &[shift]), 0);
        assert_eq!(held(0, &[shift, 0x09]), PREV_PAGE);
        assert_eq!(held(0, &[0x09]), PREV_PAGE);
    }
    for alt in [0x12, 0xA4, 0xA5] {
        assert_eq!(held(0, &[alt, 0x0D]), 0);
        assert_eq!(held(0, &[0x0D]), 0);
        assert_eq!(held(A, &[0x0D]), crate::settings::CONFIRM);
        assert_eq!(held(0, &[]), 0);
        assert_eq!(held(0, &[0x0D]), crate::settings::CONFIRM);
        assert_eq!(held(0, &[alt]), 0);
        assert_eq!(held(0, &[alt, 0x09]), 0);
        assert_eq!(held(0, &[0x09]), 0);
        assert_eq!(held(0, &[]), 0);
        assert_eq!(held(0, &[alt, 0x10, 0x09]), 0);
        assert_eq!(held(0, &[]), 0);
        assert_eq!(held(0, &[0x09]), NEXT_PAGE);
    }
    assert_eq!(held(0, &[0x2E]), RESET);
    assert_eq!(held(X, &[]), RESET);
}

#[test]
fn view_and_menu_have_the_same_toggle_edges_as_f10() {
    use crate::settings::TOGGLE;
    let pad = |buttons| Some(PadState { buttons, ..Default::default() });
    let mut pads = [None; PADS];
    pads[0] = pad(VIEW);
    assert!(!menu_chord(&pads, pad(MENU)));
    assert!(menu_chord(&pads, pad(VIEW | MENU)));
    let both = VIEW | MENU;
    let mut previous = 0;
    let edges = [VIEW, MENU, both, both, both, VIEW, both, 0, both].map(|buttons| {
        pads[0] = pad(buttons);
        let held = menu_held(&pads[0].unwrap(), &[], 0, menu_chord(&pads, None));
        let keys = [KeyState { virtual_key: 0x79, ..Default::default() }];
        let f10 = if buttons == both { &keys[..] } else { &[] };
        assert_eq!(held, menu_held(&PadState::default(), f10, 0, false));
        let pressed = held & !previous;
        previous = held;
        pressed
    });
    assert_eq!(edges, [0, 0, TOGGLE, 0, 0, 0, TOGGLE, 0, TOGGLE]);
}

fn menu_back_buttons(pads: &[Option<PadState>; PADS], hid: Option<PadState>) -> u32 {
    const { assert!(PADS + 1 == crate::settings::BACK_PADS) }
    pads.iter().chain([&hid]).enumerate().fold(0, |bits, (slot, pad)| {
        if pad.is_some_and(|p| p.buttons & B != 0) {
            bits | (crate::settings::PAD_BACK << slot)
        } else {
            bits
        }
    })
}

/// Use only sources visible after routing. The script shares slot zero for gameplay.
fn menu_back(
    pads: &[Option<PadState>; PADS],
    host_ids: [u32; PADS],
    hid: Option<(u64, PadState)>,
    physical_zero: Option<PadState>,
    script_b: bool,
) -> crate::settings::BackPads {
    use crate::settings as menu;
    let mut back = menu::BackPads {
        held: menu_back_buttons(pads, hid.map(|(_, pad)| pad)),
        ..Default::default()
    };
    if script_b && pads[0].is_some() {
        back.held |= menu::SCRIPT_BACK;
        if physical_zero.is_none_or(|pad| pad.buttons & B == 0) {
            back.held &= !menu::PAD_BACK;
        }
    }
    back.ids[..PADS].copy_from_slice(&host_ids.map(u64::from));
    back.ids[PADS] = hid.map_or(0, |(id, _)| id);
    back
}

#[cfg(test)]
pub(crate) fn back_sample(
    native: bool,
    host: Option<(u32, bool)>,
    script_b: bool,
    reports: &[(u64, bool)],
) -> crate::settings::BackPads {
    use playstation::Mode;
    let mode = if native { Mode::Native } else { Mode::Both };
    let pad = |down| PadState { buttons: if down { B } else { 0 }, ..Default::default() };
    let mut pads = [None; PADS];
    let mut ids = [0; PADS];
    ids[0] = host.map_or(0, |(id, _)| id);
    let physical_zero = host.map(|(_, down)| pad(down));
    pads[0] = physical_zero;
    let ps_slots = [false; PADS];
    let sampled = AutoHid::default().sample(mode, &pads, &ps_slots, |out| {
        out.extend(reports.iter().map(|&(id, down)| (id, pad(down))));
    });
    let hid = sampled.first().copied();
    let state = hid.map(|(_, pad)| pad);
    let activity = host_activity(&pads, &ps_slots);
    if script_b {
        pads[0] = Some(pad(true));
    }
    let _ = select_host_pads(mode, &mut pads, activity, state);
    let joined = joined_input(mode, &pads, state);
    let back = menu_back(&pads, ids, hid, physical_zero, script_b);
    assert_eq!(back.held != 0, joined.buttons & B != 0);
    back
}

#[test]
fn menu_back_sources_remain_distinct() {
    use crate::settings as menu;
    let esc = [KeyState { virtual_key: 0x1B, ..KeyState::default() }];
    let pad = PadState { buttons: B, ..PadState::default() };
    let mut pads = [None; PADS];
    assert_eq!(menu_held(&PadState::default(), &esc, menu_back_buttons(&pads, None), false), menu::BACK);
    pads[0] = Some(pad);
    assert_eq!(menu_held(&pad, &[], menu_back_buttons(&pads, None), false), menu::PAD_BACK);
    assert_eq!(menu_held(&pad, &esc, menu_back_buttons(&pads, None), false), menu::BACK | menu::PAD_BACK);
    pads[2] = Some(pad);
    assert_eq!(menu_back_buttons(&pads, Some(pad)), menu::PAD_BACK * 0b10101);
    pads[0] = None;
    assert_eq!(menu_back_buttons(&pads, None), menu::PAD_BACK << 2);
}

// B is joined across devices. Leave it down if any visible source is a
// fresh press, including a script sharing slot zero with a physical pad.
fn filter_menu_input(pad: &mut PadState, keys: &mut Vec<KeyState>, back: u32, closing: u32, chord: bool) -> u32 {
    keys.retain(|key| key.virtual_key != 0x76 && !mnk::closing_key(key.virtual_key, closing));
    let mut pad_block = if back != 0 && back & !closing == 0 { B } else { 0 };
    if chord && closing & crate::settings::TOGGLE != 0 {
        pad_block |= VIEW | MENU;
    }
    pad.buttons &= !pad_block;
    pad_block
}

#[test]
fn closing_menu_filters_only_continuous_closing_inputs() {
    use crate::settings::{BACK, PAD_BACK, SCRIPT_BACK, TOGGLE};
    let filter = |back, closing| {
        let mut keys = [0x79, 0x1b, b'W', 0x76].map(|virtual_key| KeyState {
            virtual_key, ..Default::default()
        }).to_vec();
        let mut pad = PadState { buttons: A | B, left_y: 0.8, ..Default::default() };
        let block = filter_menu_input(&mut pad, &mut keys, back, closing, false);
        assert_eq!(pad.left_y, 0.8);
        assert_eq!((A | B) & !block, pad.buttons);
        (pad.buttons, keys.into_iter().map(|key| key.virtual_key).collect::<Vec<_>>())
    };
    assert_eq!(filter(PAD_BACK, TOGGLE), (A | B, vec![0x1b, b'W']));
    assert_eq!(filter(PAD_BACK, BACK), (A | B, vec![0x79, b'W']));
    assert_eq!(filter(PAD_BACK, BACK | PAD_BACK), (A, vec![0x79, b'W']));
    for other in [PAD_BACK << 1, PAD_BACK << 4, SCRIPT_BACK] {
        assert_eq!(filter(PAD_BACK | other, PAD_BACK).0, A | B);
        assert_eq!(filter(PAD_BACK | other, PAD_BACK | other).0, A);
    }
    assert_eq!(filter(PAD_BACK, 0), (A | B, vec![0x79, 0x1b, b'W']));
    let mut pad = PadState { buttons: A | B | VIEW | MENU, ..Default::default() };
    let blocked = filter_menu_input(&mut pad, &mut Vec::new(), PAD_BACK, TOGGLE, true);
    assert_eq!(blocked, VIEW | MENU);
    assert_eq!(pad.buttons, A | B);
}

/// A virtual Xbox pad may translate A to B or to a trigger (#309). Keep
/// recent host edges even before the first HID report. A steady pedal or
/// stick is not evidence of a remap.
#[derive(Default)]
struct HostOverlap {
    previous: Option<PadState>,
    rest: [f32; 2],
    recent: u8,
}

impl HostOverlap {
    fn sample(&mut self, pad: PadState) -> bool {
        let previous = self.previous.replace(pad);
        // The first reading establishes the resting level (some pedals
        // report 1.0 at rest). Ignore jitter below the activity threshold.
        if previous.is_none() {
            self.rest = [pad.left_trigger, pad.right_trigger];
        }
        let trigger = |old: f32, new: f32| (new - old).abs() > 0.25 || (old <= 0.25 && new > 0.25);
        let pressed = pad.buttons & !previous.unwrap_or_default().buttons != 0
            || previous.is_some_and(|old| {
                trigger(old.left_trigger, pad.left_trigger) || trigger(old.right_trigger, pad.right_trigger)
            });
        self.recent = if pressed { 2 } else { self.recent.saturating_sub(1) };
        pressed
    }

    fn held(&self, pad: PadState) -> bool {
        pad.buttons != 0
            || pad.left_trigger - self.rest[0] > 0.25
            || pad.right_trigger - self.rest[1] > 0.25
    }
}

/// Wait two polls (normally 16 ms) for a host translation of a new
/// button or trigger press. A rejected edge cannot reappear until release.
/// Accepted holds track the live value. Sticks never enter this filter.
#[derive(Default)]
struct HidPresses {
    down: u32,
    held: u32,
    pending: [u32; 2],
    tap: u32,
    peaks: [f32; 2],
    output: [f32; 2],
}

impl HidPresses {
    // The two bits above the GameInput buttons track trigger edges.
    const L2: u32 = 1 << 14;
    const R2: u32 = 1 << 15;

    fn host_owns_trigger(&self) -> bool {
        let accepted_or_pending = self.held | self.pending[0] | self.pending[1];
        self.down & (Self::L2 | Self::R2) & !accepted_or_pending != 0
    }

    fn sample(&mut self, pad: &mut PadState, host: bool, overlap: bool) {
        let down = pad.buttons
            | if pad.left_trigger > 0.0 { Self::L2 } else { 0 }
            | if pad.right_trigger > 0.0 { Self::R2 } else { 0 };
        let previous = std::mem::replace(&mut self.down, down);
        let rising = down & !previous;
        // Slow squeezes can spend several polls below the activity threshold
        // before a remapper fires. Start the same two-poll check at the first
        // active sample. Never revive a press already claimed by the host.
        let mut activated = 0;
        if host {
            for (i, (bit, level)) in [(Self::L2, pad.left_trigger), (Self::R2, pad.right_trigger)].into_iter().enumerate() {
                if level > 0.25 && self.peaks[i] <= 0.25 {
                    activated |= bit;
                }
            }
            activated &= previous & (self.held | self.pending[0] | self.pending[1]);
            self.held &= !activated;
            self.pending[0] &= !activated;
            self.pending[1] &= !activated;
        }
        if overlap {
            self.pending = [0; 2];
        }
        let [mut ready, waiting] = self.pending;
        self.pending = [waiting, if overlap { 0 } else { rising | activated }];
        self.held = (self.held | (ready & previous)) & down;
        if !host {
            // Flush on disconnect, except where a second press needs
            // an intervening up poll after a released tap.
            let flush = !(self.tap | (ready & rising));
            self.held |= down & flush;
            ready |= waiting & flush;
            self.pending[0] &= !flush;
            self.pending[1] &= !flush;
        }
        self.tap = ready & !self.held;
        pad.buttons = (self.held | self.tap) & !(Self::L2 | Self::R2);
        let triggers = [(Self::L2, &mut pad.left_trigger), (Self::R2, &mut pad.right_trigger)];
        for (i, (bit, level)) in triggers.into_iter().enumerate() {
            let last = self.peaks[i];
            self.peaks[i] = if rising & bit != 0 { *level } else { last.max(*level) };
            // Publish the pending peak once even if a fast release is
            // still partway down. Subsequent held samples stay live.
            if ready & self.held & bit != 0 {
                *level = self.peaks[i];
            } else if self.held & bit == 0 {
                *level = if self.tap & bit != 0 {
                    last
                } else if previous & down & (self.pending[0] | self.pending[1]) & bit != 0 {
                    // Do not insert a false release while checking a slow squeeze.
                    self.output[i]
                } else {
                    0.0
                };
            }
            self.output[i] = if self.tap & bit == 0 { *level } else { 0.0 };
        }
    }
}

#[derive(Default)]
struct AutoHid {
    id: Option<u64>,
    presses: HidPresses,
    slots: [HostOverlap; PADS],
    /// Last active host for rumble, or None for the reporting HID pad.
    host: Option<usize>,
}

impl AutoHid {
    #[cfg(test)]
    fn sample(
        &mut self,
        mode: playstation::Mode,
        pads: &[Option<PadState>; PADS],
        ps_slots: &[bool; PADS],
        read: impl FnOnce(&mut Vec<(u64, PadState)>),
    ) -> Vec<(u64, PadState)> {
        let mut reports = Vec::new();
        self.sample_into(mode, pads, ps_slots, &mut reports, read);
        reports
    }

    /// Keep sampling beside idle hosts (#862). SDL can still list a PlayStation
    /// pad despite the exclusion hints (#4722). Native needs the first HID
    /// report before select_host_pads and motor_targets can switch away from SDL.
    fn sample_into(
        &mut self,
        mode: playstation::Mode,
        pads: &[Option<PadState>; PADS],
        ps_slots: &[bool; PADS],
        reports: &mut Vec<(u64, PadState)>,
        read: impl FnOnce(&mut Vec<(u64, PadState)>),
    ) {
        use playstation::Mode;
        reports.clear();
        let sample_hid = match mode {
            Mode::Off => false,
            Mode::Native => true,
            Mode::Auto | Mode::Both => !ps_slots.contains(&true),
        };
        if sample_hid {
            read(reports);
        }
        if mode == Mode::Auto {
            self.route(pads, reports.first_mut());
        } else {
            *self = Self::default();
        }
    }

    fn route(&mut self, pads: &[Option<PadState>; PADS], report: Option<&mut (u64, PadState)>) {
        let id = report.as_ref().map(|r| r.0);
        let changed = self.id != id;
        if changed {
            self.id = id;
            self.presses = HidPresses::default();
        }
        let mut overlap = false;
        let mut pressed = None;
        let mut moved = None;
        for (index, (slot, pad)) in self.slots.iter_mut().zip(pads).enumerate() {
            let Some(pad) = *pad else {
                *slot = HostOverlap::default();
                if self.host == Some(index) {
                    self.host = None;
                }
                continue;
            };
            if pad.pressed() && !slot.previous.is_some_and(|old| old.pressed()) {
                moved = Some(index);
            }
            overlap |= slot.recent != 0;
            // Discovery and recovery can miss the host edge entirely.
            // Only disqualify controls already down on that first report.
            if slot.sample(pad) || (changed && id.is_some() && slot.held(pad)) {
                overlap = true;
                pressed = Some(index);
            }
        }
        self.host = pressed.or(moved).or(self.host);
        if let Some((_, hid)) = report {
            self.presses.sample(hid, pads.iter().any(Option::is_some), overlap);
            if pressed.is_none()
                && !self.presses.host_owns_trigger()
                && (hid.buttons != 0 || (!overlap && hid.pressed()))
            {
                self.host = None;
            }
        }
    }
}

fn joined_input(mode: playstation::Mode, pads: &[Option<PadState>; PADS], hid: Option<PadState>) -> PadState {
    let physical = merged(pads);
    match (mode, hid) {
        (_, None) => physical,
        (playstation::Mode::Auto, Some(ps)) => merged(&[Some(physical), Some(ps)]),
        (_, Some(ps)) => with_keys(physical, &ps),
    }
}

/// The current physical-pad aircraft actions for the title's input-update thread.
/// Publish zero on every poll outside the remap, including disconnects.
static AIRCRAFT_PAD_ACTIONS: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
pub(crate) struct AircraftPadInput {
    pub yaw_left: bool,
    pub yaw_right: bool,
    pub fire: bool,
}

pub(crate) fn aircraft_pad_input() -> AircraftPadInput {
    let buttons = AIRCRAFT_PAD_ACTIONS.load(Ordering::Acquire);
    AircraftPadInput {
        yaw_left: buttons & LEFT_SHOULDER != 0,
        yaw_right: buttons & RIGHT_SHOULDER != 0,
        fire: buttons & A != 0,
    }
}

#[derive(Clone, Copy, Default)]
struct AircraftPadWheel {
    x_held: bool,
    wheel_held_by_x: bool,
    wheel_open: bool,
    rb_held: bool,
    rb_wait_release: bool,
}

impl AircraftPadWheel {
    /// GameInput uses the same positions for Xbox X/Y/RB and PlayStation
    /// Square/Triangle/R1. Keep the wheel opener held and require R1/RB to
    /// release before changing between yaw and the items tab.
    fn route(&mut self, pad: Option<&mut PadState>, fire_ready: bool, wheel_open: bool) -> u32 {
        let Some(pad) = pad else {
            *self = Self::default();
            return 0;
        };
        let x_held = pad.buttons & X != 0;
        self.wheel_held_by_x = x_held && (self.wheel_held_by_x || (!wheel_open && !self.x_held));
        self.x_held = x_held;

        if self.wheel_open != wheel_open {
            self.rb_wait_release |= self.rb_held;
        }
        self.rb_held = pad.buttons & RIGHT_SHOULDER != 0;
        self.rb_wait_release &= self.rb_held;
        self.wheel_open = wheel_open;
        if self.rb_wait_release {
            pad.buttons &= !RIGHT_SHOULDER;
        }

        let actions = if wheel_open {
            pad.buttons &= !LEFT_SHOULDER;
            0
        } else {
            let actions = pad.buttons & (BUMPERS | if fire_ready { A } else { 0 });
            pad.buttons &= !(BUMPERS | X);
            actions
        };
        if self.wheel_held_by_x {
            pad.buttons = (pad.buttons & !X) | LEFT_SHOULDER;
        }
        actions
    }
}

#[derive(Default)]
struct AircraftPadRouting {
    host: [AircraftPadWheel; PADS],
    hid: AircraftPadWheel,
    hid_id: Option<u64>,
}

impl AircraftPadRouting {
    /// Route each selected controller before combining its buttons with other
    /// devices. A hold on one controller cannot become the other's wheel hold.
    fn route(
        &mut self,
        pads: &mut [Option<PadState>; PADS],
        hid: &mut Option<(u64, PadState)>,
        fire_ready: bool,
        wheel_open: bool,
    ) -> u32 {
        let hid_id = hid.as_ref().map(|&(id, _)| id);
        if self.hid_id != hid_id {
            self.hid = AircraftPadWheel::default();
            self.hid_id = hid_id;
        }
        let mut actions = self.hid.route(hid.as_mut().map(|(_, pad)| pad), fire_ready, wheel_open);
        for (pad, wheel) in pads.iter_mut().zip(&mut self.host) {
            actions |= wheel.route(pad.as_mut(), fire_ready, wheel_open);
        }
        actions
    }
}

#[cfg(test)]
#[test]
fn aircraft_pad_can_fire_and_yaw_together_without_consuming_confirm_or_cancel() {
    let mut pads = [
        Some(PadState { buttons: LEFT_SHOULDER | X, left_x: 0.5, ..PadState::default() }),
        Some(PadState { buttons: RIGHT_SHOULDER, right_trigger: 0.75, ..PadState::default() }),
        Some(PadState { buttons: A | B | RIGHT_SHOULDER, ..PadState::default() }),
        Some(PadState { buttons: BUMPERS | A | X | B, ..PadState::default() }),
    ];
    let mut routing = AircraftPadRouting::default();
    assert_eq!(routing.route(&mut pads, &mut None, true, false), BUMPERS | A);
    assert_eq!(pads[0].unwrap().buttons, LEFT_SHOULDER);
    assert_eq!(pads[0].unwrap().left_x, 0.5);
    assert_eq!(pads[1].unwrap().buttons, 0);
    assert_eq!(pads[1].unwrap().right_trigger, 0.75);
    assert_eq!(pads[2].unwrap().buttons, A | B);
    assert_eq!(pads[3].unwrap().buttons, A | B | LEFT_SHOULDER);
    pads[2] = Some(PadState { buttons: B, ..PadState::default() });
    let mut pads = [None, None, pads[2], None];
    assert_eq!(routing.route(&mut pads, &mut None, true, false), 0);
    assert_eq!(pads[2].unwrap().buttons, B);
}

#[cfg(test)]
#[test]
fn aircraft_pad_keeps_confirm_and_cancel_when_native_fire_is_unavailable() {
    let sample = Some(PadState { buttons: A | X | B, ..PadState::default() });
    let mut pads = [sample, None, None, None];
    let mut routing = AircraftPadRouting::default();
    assert_eq!(routing.route(&mut pads, &mut None, false, false), 0);
    assert_eq!(pads[0].unwrap().buttons, A | B | LEFT_SHOULDER);
}

#[cfg(test)]
#[test]
fn dualsense_aircraft_routes_usb_bluetooth_and_sdl_button_positions() {
    use playstation::{Mode, Sony};

    for (transport, buttons, mode, direct) in [
        (false, 8, Mode::Native, true),
        (true, 9, Mode::Auto, true),
        (true, 9, Mode::Both, true),
        (false, 8, Mode::Auto, false), // a PlayStation pad delivered by SDL
    ] {
        let decode = |face: u8, shoulders: u8| {
            let mut report = [128; 16];
            report[0] = if transport { 0x31 } else { 0x01 };
            report[buttons] = face | 8; // neutral D-pad
            report[buttons + 1] = shoulders;
            report[buttons + 2] = 0;
            playstation::parse(Sony::DualSense, &report, transport).unwrap()
        };
        let mut routing = AircraftPadRouting::default();
        let mut poll = |face, shoulders, wheel_open| {
            let sample = decode(face, shoulders);
            let mut pads = [None; PADS];
            let mut hid = direct.then_some((42, sample));
            if !direct {
                pads[0] = Some(sample);
            }
            let activity = host_activity(&pads, &[true, false, false, false]);
            assert_eq!(select_host_pads(mode, &mut pads, activity, hid.map(|(_, pad)| pad)),
                Some(LastInput::PlayStationPad));
            let actions = routing.route(&mut pads, &mut hid, true, wheel_open);
            let output = joined_input(mode, &pads, hid.map(|(_, pad)| pad));
            assert_eq!(output.left_trigger, sample.left_trigger);
            assert_eq!(output.right_trigger, sample.right_trigger);
            (output.buttons, actions)
        };
        assert_eq!(poll(0x60, 3, false), (A | B, A | BUMPERS)); // Cross, Circle, L1, R1
        assert_eq!(poll(0x10, 0, false), (LEFT_SHOULDER, 0)); // Square opens the wheel
        assert_eq!(poll(0x90, 2, true), (LEFT_SHOULDER | Y | RIGHT_SHOULDER, 0));
        assert_eq!(poll(0, 3, true), (RIGHT_SHOULDER, 0)); // Square releases with L1 held
        assert_eq!(poll(0, 3, false), (0, LEFT_SHOULDER)); // old R1 hold cannot yaw yet
        assert_eq!(poll(0x10, 0, true), (X, 0)); // Square in a wheel opened from Tab
        assert_eq!(poll(0, 2, false), (0, RIGHT_SHOULDER));
    }
}

#[cfg(test)]
#[test]
fn aircraft_hid_wheel_hold_does_not_survive_a_new_controller() {
    let mut routing = AircraftPadRouting::default();
    let mut pads = [None; PADS];
    let square = PadState { buttons: X, ..PadState::default() };
    let mut hid = Some((1, square));
    assert_eq!(routing.route(&mut pads, &mut hid, true, false), 0);
    assert_eq!(hid.unwrap().1.buttons, LEFT_SHOULDER);
    hid = Some((2, square));
    assert_eq!(routing.route(&mut pads, &mut hid, true, true), 0);
    assert_eq!(hid.unwrap().1.buttons, X);
}

#[cfg(test)]
#[test]
fn aircraft_x_holds_and_releases_the_weapon_wheel_even_with_lb_down() {
    let mut poll = aircraft_wheel_test_poll();
    assert_eq!(poll(X, false), (LEFT_SHOULDER, 0));
    assert_eq!(poll(X | LEFT_SHOULDER | A | Y | RIGHT_SHOULDER, true), (LEFT_SHOULDER | A | Y | RIGHT_SHOULDER, 0));
    assert_eq!(poll(LEFT_SHOULDER, true), (0, 0));
    assert_eq!(poll(LEFT_SHOULDER, false), (0, LEFT_SHOULDER));
}

#[cfg(test)]
#[test]
fn aircraft_wheel_opened_by_tab_keeps_consumable_and_tab_inputs() {
    let mut poll = aircraft_wheel_test_poll();
    assert_eq!(poll(RIGHT_SHOULDER, false), (0, RIGHT_SHOULDER));
    assert_eq!(poll(X | Y | RIGHT_SHOULDER, true), (X | Y, 0));
    assert_eq!(poll(X | Y, true), (X | Y, 0));
    assert_eq!(poll(X | RIGHT_SHOULDER, true), (X | RIGHT_SHOULDER, 0));
    assert_eq!(poll(X | RIGHT_SHOULDER, false), (0, 0));
    assert_eq!(poll(0, false), (0, 0));
    assert_eq!(poll(X | RIGHT_SHOULDER, false), (LEFT_SHOULDER, RIGHT_SHOULDER));
}

#[cfg(test)]
fn aircraft_wheel_test_poll() -> impl FnMut(u32, bool) -> (u32, u32) {
    let mut wheel = AircraftPadWheel::default();
    move |buttons, wheel_open| {
        let mut pad = PadState { buttons, right_x: 0.6, ..PadState::default() };
        let actions = wheel.route(Some(&mut pad), true, wheel_open);
        assert_eq!(pad.right_x, 0.6);
        (pad.buttons, actions)
    }
}

fn aircraft_pad_in_context(pad: PadState, keys: &[KeyState], wheel_open: bool) -> bool {
    use crate::{mouselook, native_actions, vehicle::{self, Seat}};
    pad.buttons & AIRCRAFT_STYLE_BUTTONS != 0
        && pad.buttons & DOWN == 0
        && !f10_open()
        && !larp_gpu::pipeline::holding_input()
        && native_actions::aircraft_yaw_bound()
        && mnk::aircraft_bumper_yaw_requested(keys)
        && native_actions::our_window_in_front()
        && mouselook::menu_or_paused().is_none()
        && vehicle::seat() == Seat::AircraftPilot
        && !vehicle::is_cinematic_camera_active()
        && (wheel_open || native_actions::right_stick_context(|| Seat::AircraftPilot) != native_actions::StickContext::Minigame)
}

fn host_activity(pads: &[Option<PadState>; PADS], ps_slots: &[bool; PADS]) -> Option<LastInput> {
    let mut activity = None;
    for (pad, &is_ps) in pads.iter().zip(ps_slots) {
        if pad.is_some_and(|p| p.pressed()) {
            if is_ps {
                return Some(LastInput::PlayStationPad);
            }
            activity = Some(LastInput::Pad);
        }
    }
    activity
}

// Select both state and activity. An idle HID pad still owns input in
// Native mode, so a virtual counterpart cannot take over the menu cursor.
fn select_host_pads(
    mode: playstation::Mode,
    pads: &mut [Option<PadState>; PADS],
    mut activity: Option<LastInput>,
    hid: Option<PadState>,
) -> Option<LastInput> {
    if mode == playstation::Mode::Native && hid.is_some() {
        pads.fill(None);
        activity = None;
    }
    if hid.is_some_and(|pad| pad.pressed()) {
        return Some(LastInput::PlayStationPad);
    }
    activity
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MotorTarget {
    Host(usize),
    Hid(u64),
}

impl AutoHid {
    fn motor_targets(
        &self,
        mode: playstation::Mode,
        pads: &[Option<PadState>; PADS],
        reports: &[(u64, PadState)],
        targets: &mut Vec<MotorTarget>,
    ) {
        use playstation::Mode;
        targets.clear();
        if mode == Mode::Auto {
            // The first HID report supplies input. Do not also vibrate
            // a second HID pad, an idle host or the virtual counterpart.
            if let Some(slot) = self.host {
                targets.push(MotorTarget::Host(slot));
            } else if let Some(&(id, _)) = reports.first() {
                targets.push(MotorTarget::Hid(id));
            } else if let Some(slot) = pads.iter().position(Option::is_some) {
                targets.push(MotorTarget::Host(slot));
            }
            return;
        }
        if mode != Mode::Native || reports.is_empty() {
            targets.extend((0..PADS).map(MotorTarget::Host));
        }
        targets.extend(reports.iter().map(|&(id, _)| MotorTarget::Hid(id)));
    }
}

/// The output thread stops every departed target before starting any
/// replacement, even when the title has not submitted a new request.
fn motor_updates(
    previous: &[MotorTarget],
    current: &[MotorTarget],
    request: Option<Motors>,
    mut send: impl FnMut(MotorTarget, Motors),
) {
    for &target in previous {
        if !current.contains(&target) {
            send(target, Motors::default());
        }
    }
    if let Some(wanted) = request {
        for &target in current {
            send(target, wanted);
        }
    }
}

#[test]
fn only_explicit_native_samples_hid_beside_an_sdl_playstation_pad() {
    use playstation::Mode;
    let mut auto = AutoHid::default();
    let mut pads = [None; PADS];
    pads[PADS - 1] = Some(PadState::default());
    let mut sampled = |mode, ps_slots| {
        let mut read = false;
        auto.sample(mode, &pads, &ps_slots, |_| read = true);
        read
    };
    let mut ps_slots = [false; PADS];
    assert!(!sampled(Mode::Off, ps_slots));
    for mode in [Mode::Auto, Mode::Both, Mode::Native] {
        assert!(sampled(mode, ps_slots));
    }
    ps_slots[PADS - 1] = true;
    for mode in [Mode::Off, Mode::Auto, Mode::Both] {
        assert!(!sampled(mode, ps_slots));
    }
    assert!(sampled(Mode::Native, ps_slots));
}

#[cfg(test)]
mod auto_hid_tests {
    use super::playstation::Mode;
    use super::*;

    fn pad(buttons: u32) -> PadState {
        PadState { buttons, ..Default::default() }
    }

    #[test]
    fn native_with_sdl_playstation_falls_back_only_while_hid_is_silent() {
        use MotorTarget::{Hid, Host};
        let mut auto = AutoHid::default();
        let mut reports = Vec::new();
        let mut targets = Vec::new();
        let mut ps_slots = [false; PADS];
        ps_slots[0] = true;
        let mut read = |buttons: Option<u32>| {
            let mut pads = [None; PADS];
            pads[0] = Some(pad(B));
            auto.sample_into(Mode::Native, &pads, &ps_slots, &mut reports, |out| {
                out.extend(buttons.map(|bits| (42, pad(bits))));
            });
            auto.motor_targets(Mode::Native, &pads, &reports, &mut targets);
            let hid = reports.first().map(|&(_, state)| state);
            let activity = host_activity(&pads, &ps_slots);
            let prompt = select_host_pads(Mode::Native, &mut pads, activity, hid);
            let input = joined_input(Mode::Native, &pads, hid);
            (input.buttons, prompt, targets.clone())
        };
        let ps = Some(LastInput::PlayStationPad);
        let hosts = vec![Host(0), Host(1), Host(2), Host(3)];
        assert_eq!(read(None), (B, ps, hosts.clone()));
        assert_eq!(read(Some(VIEW)), (VIEW, ps, vec![Hid(42)]));
        assert_eq!(read(Some(0)), (0, None, vec![Hid(42)]));
        assert_eq!(read(None), (B, ps, hosts));
        assert_eq!(read(Some(VIEW)), (VIEW, ps, vec![Hid(42)]));
    }

    fn poll(auto: &mut AutoHid, host: Option<PadState>, hid: Option<(u64, PadState)>) -> Option<PadState> {
        let mut pads = [None; PADS];
        pads[PADS - 1] = host;
        let reports = auto.sample(Mode::Auto, &pads, &[false; PADS], |out| out.extend(hid));
        reports.first().map(|&(_, state)| state)
    }

    #[test]
    fn late_host_translation_cancels_a_released_tap() {
        let mut auto = AutoHid::default();
        let mut seen = Vec::new();
        for (host, hid) in [(0, A), (0, 0), (B, 0), (0, 0)] {
            let routed = poll(&mut auto, Some(pad(host)), Some((1, pad(hid))));
            seen.push(host | routed.unwrap_or_default().buttons);
        }
        assert_eq!(seen, [0, 0, B, 0]);
    }

    #[test]
    fn host_press_before_the_first_report_still_counts() {
        for gap in 0..=1 {
            let mut auto = AutoHid::default();
            poll(&mut auto, Some(pad(B)), None);
            for _ in 0..gap {
                poll(&mut auto, Some(pad(0)), None);
            }
            for hid in [A, 0, 0, 0] {
                let routed = poll(&mut auto, Some(pad(0)), Some((1, pad(hid))));
                assert_eq!(routed.unwrap_or_default().buttons, 0);
            }
        }
    }

    #[test]
    fn host_trigger_press_can_be_a_remap() {
        let mut auto = AutoHid::default();
        for (rt, hid) in [(0.0, 0), (0.0, A), (1.0, A), (1.0, A), (0.0, A), (0.0, 0)] {
            let host = PadState { right_trigger: rt, ..pad(0) };
            let routed = poll(&mut auto, Some(host), Some((1, pad(hid))));
            assert_eq!(routed.unwrap_or_default().buttons, 0);
        }
    }

    #[test]
    fn remapped_trigger_stays_with_host_until_physical_release() {
        for skew in -2..=2 {
            let mut auto = AutoHid::default();
            let mut pads = [None; PADS];
            let mut targets = Vec::new();
            let mut reports = Vec::new();
            for tick in 0..12 {
                let host = if (3 + skew..9).contains(&tick) { B } else { 0 };
                pads[2] = Some(pad(host));
                let rt = if (3..10).contains(&tick) { 0.8 } else { 0.0 };
                let hid = PadState { right_trigger: rt, ..pad(0) };
                auto.sample_into(Mode::Auto, &pads, &[false; PADS], &mut reports, |out| {
                    out.push((1, hid));
                });
                assert_eq!(reports.len(), 1);
                let input = joined_input(Mode::Auto, &pads, Some(reports[0].1));
                assert_eq!(input, pad(host), "skew {skew}, tick {tick}");
                auto.motor_targets(Mode::Auto, &pads, &reports, &mut targets);
                if host == B {
                    assert_eq!(targets, [MotorTarget::Host(2)], "skew {skew}, tick {tick}");
                }
            }
        }
    }

    #[test]
    fn held_remap_keeps_rumble_past_the_overlap_window() {
        let mut auto = AutoHid::default();
        let stick = PadState { right_x: 0.7, ..pad(0) };
        let hid = PadState { right_trigger: 1.0, ..stick };
        for tick in 0..6 {
            assert_eq!(poll(&mut auto, Some(pad(B)), Some((1, hid))), Some(stick));
            assert_eq!(auto.host, Some(PADS - 1), "tick {tick}");
        }
        assert_eq!(poll(&mut auto, Some(pad(0)), Some((1, stick))), Some(stick));
        assert_eq!(auto.host, None);
    }

    #[test]
    fn gradual_squeeze_yields_to_a_remap_near_the_activity_threshold() {
        for delay in 0..=2 {
            let mut auto = AutoHid::default();
            for (tick, rt) in [0.05, 0.15, 0.30, 0.60, 0.90, 1.0, 0.50, 0.0].into_iter().enumerate() {
                let host = if (2 + delay..6).contains(&tick) { B } else { 0 };
                let hid = PadState { right_trigger: rt, ..pad(0) };
                let routed = poll(&mut auto, Some(pad(host)), Some((1, hid))).unwrap();
                assert_eq!(routed.right_trigger, 0.0, "delay {delay}, tick {tick}");
                if tick >= 2 + delay {
                    assert_eq!(auto.host, Some(PADS - 1));
                }
            }
        }
    }

    #[test]
    fn accepted_trigger_keeps_a_peak_even_before_full_release() {
        for lead in 0..=5 {
            for fall in [0.0, 0.05, 0.3, 0.75] {
                let mut auto = AutoHid::default();
                let host = Some(pad(0));
                let mut sample = |rt| {
                    let hid = PadState { right_trigger: rt, ..pad(0) };
                    poll(&mut auto, host, Some((1, hid))).unwrap().right_trigger
                };
                for _ in 0..lead {
                    sample(0.05);
                }
                let seen = [1.0, fall, fall, fall, 0.0].map(sample);
                assert_eq!(seen[2..], [1.0, fall, 0.0], "lead {lead}, fall {fall}");
            }
        }
    }

    #[test]
    fn rapid_trigger_taps_keep_the_release_between_distinct_peaks() {
        let mut auto = AutoHid::default();
        let seen = [0.9, 0.0, 0.4, 0.35, 0.0].map(|rt| {
            let hid = PadState { right_trigger: rt, ..pad(0) };
            poll(&mut auto, Some(pad(0)), Some((1, hid))).unwrap().right_trigger
        });
        assert_eq!(seen, [0.0, 0.0, 0.9, 0.0, 0.4]);
    }

    #[test]
    fn independent_squeeze_rearms_once_and_tracks_the_live_hold() {
        let mut auto = AutoHid::default();
        let seen = [0.1, 0.2, 0.2, 0.4, 0.6, 0.8, 0.1, 0.9, 0.0].map(|rt| {
            let hid = PadState { right_trigger: rt, ..pad(0) };
            poll(&mut auto, Some(pad(0)), Some((1, hid))).unwrap().right_trigger
        });
        assert_eq!(seen, [0.0, 0.0, 0.2, 0.2, 0.2, 0.8, 0.1, 0.9, 0.0]);
    }

    #[test]
    fn quick_trigger_release_replays_peak_without_carrying_it_into_the_next_tap() {
        let mut auto = AutoHid::default();
        let seen = [1.0, 0.05, 0.0, 0.3, 0.0, 0.0].map(|lt| {
            let hid = PadState { left_trigger: lt, ..pad(0) };
            poll(&mut auto, Some(pad(0)), Some((1, hid))).unwrap().left_trigger
        });
        assert_eq!(seen, [0.0, 0.0, 1.0, 0.0, 0.0, 0.3]);
    }

    #[test]
    fn independent_triggers_keep_live_levels_and_short_taps() {
        let mut auto = AutoHid::default();
        let wheel = Some(PadState { left_trigger: 1.0, ..pad(0) });
        for (lt, rt, expected_lt, expected_rt) in [
            (0.1, 0.6, 0.0, 0.0),
            (0.4, 0.0, 0.0, 0.0),
            (0.7, 0.2, 0.0, 0.6), // LT crossed the activity threshold last poll.
            (0.3, 0.0, 0.7, 0.0), // First accepted LT sample retains its peak.
            (0.0, 0.0, 0.0, 0.2),
        ] {
            let hid = PadState { left_trigger: lt, right_trigger: rt, ..pad(0) };
            let routed = poll(&mut auto, wheel, Some((1, hid))).unwrap();
            assert_eq!((routed.left_trigger, routed.right_trigger), (expected_lt, expected_rt));
        }
        let lone = PadState { left_trigger: 0.1, right_trigger: 0.9, ..pad(A) };
        assert_eq!(poll(&mut auto, None, Some((2, lone))), Some(lone));
    }

    #[test]
    fn already_held_host_owns_first_report_after_discovery_or_silence() {
        for recovering in [true, false] {
            let mut auto = AutoHid::default();
            if recovering {
                poll(&mut auto, Some(pad(0)), Some((1, pad(0))));
            }
            for _ in 0..3 {
                poll(&mut auto, Some(pad(B)), None);
            }
            let seen = [B, B, B, 0, 0, 0].map(|host| {
                poll(&mut auto, Some(pad(host)), Some((1, pad(A)))).unwrap().buttons
            });
            assert_eq!(seen, [0; 6], "recovering {recovering}");
            poll(&mut auto, Some(pad(0)), Some((1, pad(0))));
            for buttons in [0, 0, A] {
                assert_eq!(poll(&mut auto, Some(pad(0)), Some((1, pad(A)))), Some(pad(buttons)));
            }
        }
    }

    #[test]
    fn known_host_trigger_hold_only_blocks_controls_down_at_discovery() {
        let mut auto = AutoHid::default();
        let host = Some(PadState { right_trigger: 0.8, ..pad(0) });
        poll(&mut auto, Some(pad(0)), None);
        for _ in 0..3 {
            poll(&mut auto, host, None);
        }
        let seen = [A, A | X, A | X, A | X].map(|buttons| {
            poll(&mut auto, host, Some((1, pad(buttons)))).unwrap().buttons
        });
        assert_eq!(seen, [0, 0, 0, X]);
    }

    #[test]
    fn unplugging_host_between_two_taps_keeps_the_release() {
        let mut auto = AutoHid::default();
        let seen = [(true, A), (true, 0), (false, A), (false, 0), (false, 0), (false, 0)]
            .map(|(connected, hid)| {
                poll(&mut auto, connected.then(|| pad(0)), Some((1, pad(hid)))).unwrap().buttons
            });
        assert_eq!(seen, [0, 0, A, 0, A, 0]);
    }

    #[test]
    fn auto_keeps_the_stronger_stick_pair() {
        let center = 1.0 / 255.0;
        let mut auto = AutoHid::default();
        for (lx, buttons) in [(0.6, A), (0.2, 0)] {
            let host = PadState { left_x: lx, ..pad(0) };
            let hid = PadState { left_x: center, left_y: -center, ..pad(buttons) };
            for _ in 0..3 {
                let routed = poll(&mut auto, Some(host), Some((1, hid)));
                let input = joined_input(Mode::Auto, &[Some(host); PADS], routed);
                assert_eq!((input.left_x, input.left_y), (lx, 0.0));
            }
        }
    }

    #[test]
    fn unplugging_host_flushes_a_short_tap_once() {
        let mut auto = AutoHid::default();
        let seen = [(Some(pad(0)), A), (None, 0), (None, 0), (None, 0)].map(|(host, hid)| {
            poll(&mut auto, host, Some((1, pad(hid)))).unwrap_or_default().buttons
        });
        assert_eq!(seen, [0, A, 0, 0]);
    }

    fn updates(old: &[MotorTarget], new: &[MotorTarget], request: Option<Motors>) -> Vec<(MotorTarget, Motors)> {
        let mut out = Vec::new();
        motor_updates(old, new, request, |target, command| out.push((target, command)));
        out
    }

    #[test]
    fn auto_hid_takeover_stops_host_instead_of_duplicating_rumble() {
        use MotorTarget::{Hid, Host};
        let running = Feedback::default().motors(12, 34);
        let stop = Motors::default();
        assert_eq!(updates(&[Host(2)], &[Hid(5)], Some(running)), [(Host(2), stop), (Hid(5), running)]);
        assert_eq!(updates(&[Hid(5)], &[Host(2)], Some(running)), [(Hid(5), stop), (Host(2), running)]);
        assert_eq!(updates(&[Hid(5)], &[Hid(7)], None), [(Hid(5), stop)]);
        assert!(updates(&[Hid(7)], &[Hid(7)], None).is_empty());
    }

    #[test]
    fn idle_host_allows_hid_taps_and_axes() {
        let mut auto = AutoHid::default();
        let idle = Some(pad(0));
        let moved = PadState { left_x: 0.8, ..pad(A) };
        let first = poll(&mut auto, idle, Some((1, moved))).unwrap();
        assert_eq!((first.left_x, first.buttons), (0.8, 0));
        assert_eq!(poll(&mut auto, idle, Some((1, pad(0)))), idle);
        assert_eq!(poll(&mut auto, idle, Some((1, pad(0)))), Some(pad(A)));
        assert_eq!(poll(&mut auto, idle, Some((1, pad(0)))), idle);
        let wheel = Some(PadState { left_trigger: 1.0, left_x: 0.4, ..pad(0) });
        let mut auto = AutoHid::default();
        for _ in 0..2 {
            assert_eq!(poll(&mut auto, wheel, Some((1, pad(A)))), idle);
        }
        assert_eq!(poll(&mut auto, wheel, Some((1, pad(A)))), Some(pad(A)));
        assert_eq!(poll(&mut auto, wheel, Some((1, pad(0)))), idle);
        assert_eq!(auto.host, None); // A steady pedal cannot take rumble back.
    }

    #[test]
    fn two_quick_presses_stay_separate_beside_a_held_host_button() {
        let mut auto = AutoHid::default();
        let host = Some(pad(B));
        for _ in 0..3 {
            poll(&mut auto, host, Some((1, pad(0))));
        }
        let seen = [A, 0, A, 0, 0, 0].map(|buttons| {
            poll(&mut auto, host, Some((1, pad(buttons)))).unwrap().buttons
        });
        assert_eq!(seen, [0, 0, A, 0, A, 0]);
    }

    #[test]
    fn remapped_press_wins_even_one_poll_apart_and_never_leaks_on_release() {
        for (host, hid) in [
            ([B, B, 0, 0, 0], [A, A, A, 0, 0]),
            ([0, B, B, 0, 0], [A, A, 0, 0, 0]),
            ([B, 0, 0, 0, 0], [0, A, 0, 0, 0]),
            ([0, B, 0, 0, 0], [A, 0, 0, 0, 0]),
        ] {
            let mut auto = AutoHid::default();
            for (host, hid) in host.into_iter().zip(hid) {
                let routed = poll(&mut auto, Some(pad(host)), Some((1, pad(hid))));
                assert_eq!(routed.unwrap_or_default().buttons, 0);
                if host != 0 {
                    assert_eq!(auto.host, Some(PADS - 1));
                }
            }
        }
    }

    #[test]
    fn unrelated_overlap_rearms_without_disconnect_or_releasing_other_buttons() {
        let mut auto = AutoHid::default();
        let idle = Some(pad(0));
        assert_eq!(poll(&mut auto, Some(pad(B)), Some((1, pad(A)))), idle);
        for _ in 0..2 {
            assert_eq!(poll(&mut auto, idle, Some((1, pad(A)))), idle);
        }
        for _ in 0..2 {
            assert_eq!(poll(&mut auto, idle, Some((1, pad(A | X)))), idle);
        }
        assert_eq!(poll(&mut auto, idle, Some((1, pad(A | X)))), Some(pad(X)));
        poll(&mut auto, idle, Some((1, pad(0))));
        for _ in 0..2 {
            assert_eq!(poll(&mut auto, idle, Some((1, pad(A)))), idle);
        }
        assert_eq!(poll(&mut auto, idle, Some((1, pad(A)))), Some(pad(A)));
    }

    #[test]
    fn a_later_host_press_does_not_interrupt_an_accepted_hold() {
        let mut auto = AutoHid::default();
        for host in [0, 0, 0, B, B, 0] {
            let hid = poll(&mut auto, Some(pad(host)), Some((1, pad(A))));
            if host == B {
                assert_eq!(hid, Some(pad(A)));
            }
        }
        assert_eq!(poll(&mut auto, Some(pad(0)), Some((1, pad(0)))), Some(pad(0)));
    }

    #[test]
    fn reconnect_silence_and_slot_reuse_discard_stale_buttons() {
        let mut auto = AutoHid::default();
        let idle = Some(pad(0));
        poll(&mut auto, idle, Some((1, pad(A))));
        for _ in 0..3 {
            assert_eq!(poll(&mut auto, idle, Some((2, pad(0)))), idle);
        }
        poll(&mut auto, idle, Some((2, pad(A))));
        assert_eq!(poll(&mut auto, idle, None), None);
        for _ in 0..3 {
            assert_eq!(poll(&mut auto, idle, Some((2, pad(0)))), idle);
        }
        assert_eq!(poll(&mut auto, Some(pad(B)), Some((2, pad(A)))), idle);
        assert_eq!(poll(&mut auto, None, Some((2, pad(A)))), Some(pad(A)));
        assert_eq!(poll(&mut auto, idle, Some((2, pad(A)))), Some(pad(A)));
        assert_eq!(poll(&mut auto, idle, Some((2, pad(A)))), Some(pad(A)));
    }

    #[test]
    fn host_keeps_rumble_at_rest_until_independent_hid_activity() {
        let mut auto = AutoHid::default();
        let mut pads = [None; PADS];
        pads[0] = Some(pad(0));
        pads[2] = Some(pad(B));
        use MotorTarget::{Hid, Host};
        let mut sample = |pads: &[_; PADS], state| {
            let reports = auto.sample(Mode::Auto, pads, &[false; PADS], |out| out.extend([(1, state), (2, pad(0))]));
            let mut targets = Vec::new();
            auto.motor_targets(Mode::Auto, pads, &reports, &mut targets);
            targets
        };
        assert_eq!(sample(&pads, pad(A)), [Host(2)]);
        pads[2] = Some(pad(0));
        assert_eq!(sample(&pads, pad(0)), [Host(2)]);
        assert_eq!(sample(&pads, pad(0)), [Host(2)]);
        assert_eq!(sample(&pads, PadState { right_x: 0.8, ..pad(0) }), [Hid(1)]);
        assert_eq!(sample(&pads, pad(0)), [Hid(1)]);
        pads[2] = Some(pad(B));
        assert_eq!(sample(&pads, pad(A)), [Host(2)]);
        pads[2] = None; // A different idle slot remains.
        assert_eq!(sample(&pads, pad(0)), [Hid(1)]);
    }

    #[test]
    fn explicit_modes_and_sdl_do_not_replay_auto_buttons() {
        let mut auto = AutoHid::default();
        let pads = [Some(pad(0)); PADS];
        for mode in [Mode::Native, Mode::Both, Mode::Off, Mode::Auto] {
            poll(&mut auto, Some(pad(0)), Some((1, pad(A))));
            let reports = auto.sample(mode, &pads, &[mode == Mode::Auto; PADS], |out| {
                out.extend([(1, pad(X)), (2, pad(Y))]);
            });
            if matches!(mode, Mode::Native | Mode::Both) {
                assert_eq!(reports, [(1, pad(X)), (2, pad(Y))]);
            } else {
                assert!(reports.is_empty());
            }
            for _ in 0..3 {
                assert_eq!(poll(&mut auto, Some(pad(0)), Some((1, pad(0)))), Some(pad(0)));
            }
        }
    }

    #[test]
    fn native_takeover_stops_host_motors_once_and_respects_mute_on_fallback() {
        use MotorTarget::{Hid, Host};
        let auto = AutoHid::default();
        let mut targets = Vec::new();
        let hosts = [Host(0), Host(1), Host(2), Host(3)];
        let pads = [Some(pad(0)); PADS];
        auto.motor_targets(Mode::Off, &pads, &[], &mut targets);
        assert_eq!(targets, hosts);
        auto.motor_targets(Mode::Native, &pads, &[(1, pad(0))], &mut targets);
        assert_eq!(targets, [Hid(1)]);
        let stop = Motors::default();
        assert_eq!(updates(&hosts, &targets, None), hosts.map(|host| (host, stop)));
        assert!(updates(&targets, &targets, None).is_empty());
        auto.motor_targets(Mode::Native, &pads, &[], &mut targets);
        assert_eq!(targets, hosts);
        let mut expected = vec![(Hid(1), stop)];
        expected.extend(hosts.map(|host| (host, stop)));
        assert_eq!(updates(&[Hid(1)], &targets, Some(stop)), expected);
        auto.motor_targets(Mode::Both, &pads, &[(1, pad(0)), (2, pad(0))], &mut targets);
        assert_eq!(targets, [Host(0), Host(1), Host(2), Host(3), Hid(1), Hid(2)]);
    }
}

#[test]
fn native_preference_waits_for_reports_then_excludes_the_virtual_pad_even_at_rest() {
    use playstation::Mode;
    let mut host = [None; PADS];
    host[2] = Some(PadState { buttons: B, ..Default::default() });
    let read = |mode, hid| {
        let mut pads = host;
        let activity = host_activity(&pads, &[false; PADS]);
        let selected = select_host_pads(mode, &mut pads, activity, hid);
        let input = joined_input(mode, &pads, hid);
        (input.buttons, selected)
    };
    let idle = Some(PadState::default());
    let pressed = Some(PadState { buttons: A, ..Default::default() });
    assert_eq!(read(Mode::Native, None), (B, Some(LastInput::Pad)));
    assert_eq!(read(Mode::Native, pressed), (A, Some(LastInput::PlayStationPad)));
    assert_eq!(read(Mode::Native, idle), (0, None));
    assert_eq!(read(Mode::Native, None), (B, Some(LastInput::Pad)));
    assert_eq!(read(Mode::Native, pressed), (A, Some(LastInput::PlayStationPad)));
    assert_eq!(read(Mode::Both, idle), (B, Some(LastInput::Pad)));
    assert_eq!(read(Mode::Both, pressed), (A | B, Some(LastInput::PlayStationPad)));
    assert_eq!(host_activity(&host, &[false, false, true, false]), Some(LastInput::PlayStationPad));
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
            // Low and high frequency, plus the trigger motors when the
            // DualSense hooks are on (their levels drive the trigger rumble
            // fallback; larpcity/larp#1525).
            rumble_motors: if index == PAD {
                if playstation::hooks_enabled() { 0xF } else { 0x3 }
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
    aircraft_pad: AircraftPadRouting,
    slots: [Slot; DEVICES],
    taps: taps::Taps,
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
    motor_targets: Mutex<Vec<MotorTarget>>,
    /// Newest pending motor request, packed by [`Feedback::motors`].
    rumble: AtomicU64,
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
            motor_targets: Mutex::new(Vec::new()),
            rumble: AtomicU64::new(0),
            source: Mutex::new(source),
            state: Mutex::new(State {
                aircraft_pad: Default::default(),
                slots: Default::default(),
                taps: Default::default(),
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
        let mut auto = AutoHid::default();
        let mut reports = Vec::new();
        hub.poll(&mut auto, &mut reports);
        std::thread::spawn(move || {
            larp_tracy::thread_name("gameinput: poll");
            super::placement::title_thread();
            loop {
                std::thread::sleep(POLL);
                hub.poll(&mut auto, &mut reports);
            }
        });
        std::thread::spawn(move || {
            larp_tracy::thread_name("gameinput: rumble");
            let mut last = Feedback::default();
            let mut previous = Vec::new();
            loop {
                std::thread::sleep(POLL);
                hub.rumble(&mut last, &mut previous);
            }
        });
        hub
    }

    /// Route the newest motor levels to the active input source.
    fn rumble(&self, last: &mut Feedback, previous: &mut Vec<MotorTarget>) {
        let wanted = Motors(self.rumble.swap(0, Ordering::Relaxed));
        let send = wanted.needs_send(last, Feedback::current());
        // Snapshot changes only. Never hold up a poll on slow host I/O.
        let changed = {
            let targets = lock(&self.motor_targets);
            (*targets != *previous).then(|| targets.clone())
        };
        if !send && changed.is_none() {
            return;
        }
        let current = changed.as_ref().unwrap_or(previous);
        let mut rumbler = lock(&self.rumbler);
        motor_updates(previous, current, send.then_some(wanted), |target, output| match target {
            MotorTarget::Host(slot) => rumbler(slot, output),
            MotorTarget::Hid(id) => playstation::rumble(id, output),
        });
        if let Some(targets) = changed {
            *previous = targets;
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Reads the host once; device callbacks run on the calling thread.
    fn poll(&self, auto: &mut AutoHid, reports: &mut Vec<(u64, PadState)>) {
        self.poll_with_gameplay(auto, reports, crate::mouselook::pad_gameplay);
    }

    fn poll_with_gameplay(
        &self,
        auto: &mut AutoHid,
        reports: &mut Vec<(u64, PadState)>,
        gameplay: impl FnOnce() -> bool,
    ) {
        stats::poll_begins();
        let mode = playstation::mode();
        let (mut pads, host_ids, ps_slots, keys, focused, scripted, script_b) = {
            let asked = Instant::now();
            let mut source = lock(&self.source);
            let wait = asked.elapsed();
            let samples: [_; PADS] = std::array::from_fn(|slot| source.pad(slot));
            let pads = samples.map(|sample| sample.map(|(pad, _)| pad));
            let host_ids = samples.map(|sample| sample.map_or(0, |(_, id)| id));
            let ps_slots: [bool; PADS] = std::array::from_fn(|slot| source.pad_is_playstation(slot));
            let mut scripted = pads[0];
            let script_b = source.apply_script(&mut scripted);
            let typed = Instant::now();
            let keys = source.keys();
            stats::poll_host(wait, typed.elapsed());
            (pads, host_ids, ps_slots, keys, source.focused(), scripted, script_b)
        };
        auto.sample_into(mode, &pads, &ps_slots, reports, playstation::pads_into);
        {
            let mut targets = lock(&self.motor_targets);
            if mode == playstation::Mode::Native {
                let was_native = matches!(targets.first(), Some(MotorTarget::Hid(_)));
                let active = !reports.is_empty();
                if was_native != active {
                    tracing::info!(active, "native PlayStation input");
                }
            }
            auto.motor_targets(mode, &pads, reports, &mut targets);
        }
        let activity = host_activity(&pads, &ps_slots);
        let physical_zero = pads[0];
        pads[0] = scripted;
        let mut hid = reports.first().copied();
        let hid_ps_pad = hid.map(|(_, pad)| pad);
        let activity = select_host_pads(mode, &mut pads, activity, hid_ps_pad);
        if let Some(input) = activity {
            note_input(input);
            menumouse::on_pad_activity();
            if !HOST_PAD_USED.load(Ordering::Relaxed) {
                HOST_PAD_USED.store(true, Ordering::Relaxed);
                tracing::debug!(?input, "input: a pad is in use, keyboard fallback disabled");
            }
        }
        stats::host_pads(&pads, now());
        #[cfg(feature = "diagnostics")]
        let keys = record_keys(keys);
        let mut host_pad = joined_input(mode, &pads, hid_ps_pad);
        // `LARP_TRAINER=1`: publish host pad buttons to Z-ROX's shared page and hold menu buttons while open.
        let held_by_trainer = menu_share::exchange(host_pad.buttons & !(GUIDE | CREATE));
        host_pad.buttons &= !held_by_trainer;
        let any_pad = pads.iter().any(Option::is_some) || hid_ps_pad.is_some();
        let back = if host_pad.buttons & B != 0 {
            menu_back(&pads, host_ids, hid, physical_zero, script_b)
        } else {
            Default::default()
        };
        let was_open = mnk::menu_open();
        let (mut pad, keys, menu_block) = if !focused && crate::settings::suspend() {
            (None, Vec::new(), 0)
        } else {
            hotkeys_and_menu(host_pad, keys, back, any_pad)
        };
        // A full push at 25% no longer clears pressed()'s threshold. Use
        // the original reading for prompt arbitration even with keys held.
        let pad_pressed = pad.is_some_and(|p| p.pressed());
        // F10 sees the original combined input. Route SDL, XInput and native
        // PlayStation buttons individually before merging them with keyboard input.
        let has_aircraft_buttons = host_pad.buttons & AIRCRAFT_STYLE_BUTTONS != 0 && !crate::browser::is_open();
        let wheel_open = has_aircraft_buttons && crate::mouselook::radial_wheel_active();
        let in_context = has_aircraft_buttons
            && pad.is_some_and(|pad| aircraft_pad_in_context(pad, &keys, wheel_open));
        let mut state = self.state();
        let actions = if in_context {
            let fire_ready = crate::native_actions::aircraft_fire_ready();
            let actions = state.aircraft_pad.route(&mut pads, &mut hid, fire_ready, wheel_open);
            let mut routed = joined_input(mode, &pads, hid.map(|(_, pad)| pad));
            // [nvfix] nor the host's own buttons, nor what a trainer's menu holds.
            routed.buttons &= !(menu_block | GUIDE | CREATE | held_by_trainer);
            pad = Some(routed);
            actions
        } else {
            state.aircraft_pad = Default::default();
            0
        };
        AIRCRAFT_PAD_ACTIONS.store(actions, Ordering::Release);
        let pad = pad.map(|raw| {
            let pad = sticks::shaped(raw, physical_zero, pads[0], gameplay);
            if larp_gpu::framewarp::active() {
                larp_gpu::framewarp::set_vehicle(!matches!(crate::vehicle::seat(), crate::vehicle::Seat::None));
            }
            larp_gpu::framewarp::record_stick(pad.right_x, pad.right_y);
            pad
        });
        let events = state.poll(&self.devices, pad, pad_pressed, keys);
        drop(state);
        if was_open != mnk::menu_open() {
            // The look has now released or reclaimed the mouse, even if it hasn't moved.
            mnk::refresh_cursor();
        }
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
    /// A poll's state for the two devices: `pad` the host's pads joined,
    /// `keys` the keyboard's.
    fn poll(
        &mut self,
        devices: &[Device; DEVICES],
        pad: Option<PadState>,
        pad_pressed: bool,
        keys: Vec<KeyState>,
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        // One hold decision covers the whole poll. Keep sampling the mouse to
        // track releases, but a menu click must not start the world while
        // the layer compiles pipelines, even on the last poll of the hold.
        let (pad, keys, holding) = match pad {
            Some(pad) if !larp_gpu::pipeline::holding_input() => (pad, keys, false),
            _ => (PadState::default(), Vec::new(), true),
        };
        // The keyboard's and mouse's presses on the pad: from bindings.ini
        // when it is on (`mnk`), with a host pad or without; else the fixed
        // table's keys until a host pad has pressed something (with a pad
        // in the user's hands the keyboard is a keyboard).
        let (typed, retain_taps) = match mnk::sample(&keys, &mut self.taps) {
            _ if holding => (PadState::default(), false),
            Some(sample) => (sample.pad, sample.retain_taps),
            None if HOST_PAD_USED.load(Ordering::Relaxed) => (PadState::default(), false),
            None => (fallback(&keys), false),
        };
        if !pad_pressed && (!keys.is_empty() || typed.pressed()) {
            note_input(LastInput::KeyboardMouse);
        }
        // Compare the title's keys after F10 and pipeline filtering, before
        // storing this poll. A retained virtual pad tap is not a new key.
        let previous = match self.slots[KEYBOARD].history.back().map(|r| &r.value) {
            Some(Value::Keys(keys)) => keys.as_slice(),
            _ => &[],
        };
        menumouse::on_keys(&keys, previous, crate::mouselook::ui_mode);
        let typed = self.taps.poll(typed, retain_taps, now);
        self.update(devices, PAD, Some(Value::Pad(with_keys(pad, &typed))), now, &mut events);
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
            if matches!(value, Value::Pad(_)) {
                stats::changed(index, slot.sequence, now);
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

/// Whether `LARP_SDL` (its value, if set) lets pads come from `SDL3.dll`:
/// `0`, `off`, `false` or `no` (any case) keep SDL unloaded, so a pad fault
/// can be ruled in or out of SDL without deleting files. Unset, empty or any
/// other value keeps SDL.
fn sdl_allowed(value: Option<&str>) -> bool {
    !value.is_some_and(|value| {
        matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
    })
}

/// The host's input: pads from SDL when it starts, else from XInput; the
/// keyboard either way.
fn host() -> Box<dyn Source> {
    let asked = std::env::var_os("LARP_SDL");
    let asked = asked.as_deref().map(|value| value.to_string_lossy());
    if !sdl_allowed(asked.as_deref()) {
        tracing::info!(
            "host pads: from XInput; LARP_SDL={} skips SDL3.dll (unset LARP_SDL to use SDL again)",
            asked.as_deref().unwrap_or_default().trim()
        );
        return Box::new(host::Host::default());
    }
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
    larp_gpu::on_window_input(mnk::window_message);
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
    let mut state = hub.state();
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
    let seen = found.and_then(|reading| match reading.value {
        Value::Pad(pad) => Some(pad),
        Value::Keys(_) => None,
    });
    let result = hand(out, found);
    if result == S_OK && let Some(pad) = seen {
        state.taps.read(pad);
    }
    result
}

#[test]
fn only_a_successful_current_pad_read_consumes_a_tap() {
    // Hub::new creates no polling thread. Supply both readings directly.
    let hub = Hub::new(Box::new(host::Host::default()));
    let rest = PadState::default();
    let pressed = PadState { buttons: A, ..rest };
    {
        let mut state = hub.state();
        state.taps.poll(pressed, true, 0);
        let held = state.taps.poll(rest, true, 8_000);
        state.update(&hub.devices, PAD, Some(Value::Pad(held)), 8_000, &mut Vec::new());
        state.update(&hub.devices, KEYBOARD, Some(Value::Keys(Vec::new())), 8_000, &mut Vec::new());
    }
    let pad = &hub.devices[PAD];
    let mut out = std::ptr::null();
    assert_eq!(current_reading(&hub.object, GAMEPAD_KIND, pad, std::ptr::null_mut()), E_INVALIDARG);
    assert_eq!(current_reading(&hub.object, KEYBOARD_KIND, &hub.devices[KEYBOARD], &mut out), S_OK);
    reading_release(out.cast());
    assert_eq!(hub.state().taps.poll(rest, true, 16_000), pressed);
    assert_eq!(current_reading(&hub.object, GAMEPAD_KIND, std::ptr::null(), &mut out), S_OK);
    assert!(matches!(reading(out.cast()).value, Value::Pad(p) if p == pressed));
    reading_release(out.cast());
    assert_eq!(hub.state().taps.poll(rest, true, 24_000), rest);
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
    if device.index != PAD {
        return;
    }
    let feedback = Feedback::current();
    if !feedback.enabled() {
        return;
    }
    let [low, high, left_trigger, right_trigger] = if params.is_null() {
        [0.0; 4]
    } else {
        // SAFETY: checked non-null; four motor levels.
        unsafe { *params }
    };
    if playstation::enabled() {
        playstation::set_levels(feedback, left_trigger, right_trigger);
    }
    let speed = |level: f32| (level.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    // The call returns at once, as the API's does: the levels are left for
    // the rumble thread, which sets the newest on the host. The title calls
    // this from its input update; the host's call can block, and under the
    // source's lock it held up the readings as well.
    let asked = Instant::now();
    let wanted = feedback.motors(speed(low), speed(high));
    device.hub().rumble.store(wanted.0, Ordering::Relaxed);
    stats::rumble(asked.elapsed());
}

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

    #[derive(Default)]
    pub(super) struct Host {
        packets: Packets,
    }

    impl Source for Host {
        fn pad(&mut self, slot: usize) -> Option<(PadState, u32)> {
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
            if !CONNECTED[slot].load(Ordering::Relaxed) {
                return None;
            }
            let mut state = XINPUT_STATE::default();
            let asked = Instant::now();
            // SAFETY: room for the state.
            let failed = unsafe { XInputGetState(slot as u32, &mut state) } != 0;
            stats::get_state(asked.elapsed(), !failed);
            if failed {
                CONNECTED[slot].store(false, Ordering::Relaxed);
                self.packets.gone(slot);
                return None;
            }
            let down = u32::from(state.Gamepad.wButtons)
                | (u32::from(state.Gamepad.bLeftTrigger >= TRIGGER_DOWN) << 16)
                | (u32::from(state.Gamepad.bRightTrigger >= TRIGGER_DOWN) << 17);
            let pad = convert(&state.Gamepad);
            self.packets.read(slot, state.dwPacketNumber, down);
            Some((pad, 0))
        }

        fn keys(&mut self) -> Vec<KeyState> {
            keys()
        }

        fn focused(&self) -> bool {
            focused()
        }

        fn rumbler(&self) -> Rumbler {
            Box::new(|slot, request| {
                // Every slot is asked to rumble; XInput is slow on an empty one.
                if !CONNECTED[slot].load(Ordering::Relaxed) {
                    return;
                }
                let (low, high) = request.speeds();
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
        if !focused() {
            return Vec::new();
        }
        // Left/right modifier keys only, as devices report them; no mouse buttons (below 0x08).
        let held = (0x08..=0xFE_u8)
            .filter(|vk| !(0x10..=0x12).contains(vk) && !host_key(*vk))
            // SAFETY: plain queries.
            .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0);
        key_states(held)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn key_states_preserve_order_and_virtual_keys() {
            let keys = key_states([b'A', b'B', b'Z'].into_iter());

            assert_eq!(
                keys.iter().map(|key| key.virtual_key).collect::<Vec<_>>(),
                [b'A', b'B', b'Z']
            );
            assert!(keys.iter().all(|key| key.code_point == 0 && !key.dead_key));
        }
    }

    fn key_states(held: impl Iterator<Item = u8>) -> Vec<KeyState> {
        held.map(|vk| KeyState {
            // SAFETY: plain query.
            scan_code: super::extended_scan_code(
                vk,
                unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) },
            ),
            virtual_key: vk,
            // shortcut: no characters (code point 0);
            // the title reads scan codes and virtual keys only.
            ..Default::default()
        })
        .collect()
    }

    /// The foreground window is one of ours (the title's or our fallback).
    pub(super) fn focused() -> bool {
        let mut process = 0;
        // SAFETY: plain queries; a null window gives process 0.
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
            process == GetCurrentProcessId()
        }
    }

}

/// Applies the `0xE000` extended-key scan-code prefix for navigation, arrow,
/// numpad-divide, Windows/Apps, and right-side modifier keys.
pub(super) fn extended_scan_code(vk: u8, raw_scan: u32) -> u32 {
    let extended = matches!(
        vk,
        0x21..=0x28 | 0x2D | 0x2E | 0x5B..=0x5D | 0x6F | 0xA3 | 0xA5
    );
    if extended {
        raw_scan | 0xE000
    } else {
        raw_scan
    }
}

#[cfg(test)]
mod extended_scan_tests {
    use super::extended_scan_code;

    #[test]
    fn extended_scan_code_flags_arrows_and_nav_keys() {
        for &(vk, raw) in &[
            (0x21u8, 0x49u32),
            (0x22, 0x51),
            (0x23, 0x4F),
            (0x24, 0x47),
            (0x25, 0x4B),
            (0x26, 0x48),
            (0x27, 0x4D),
            (0x28, 0x50),
            (0x2D, 0x52),
            (0x2E, 0x53),
            (0x5B, 0x5B),
            (0x5C, 0x5C),
            (0x5D, 0x5D),
            (0x6F, 0x35),
            (0xA3, 0x1D),
            (0xA5, 0x38),
        ] {
            assert_eq!(extended_scan_code(vk, raw), raw | 0xE000, "vk {vk:#x}");
        }
        for &(vk, raw) in &[
            (b'W', 0x11u32),
            (0x20, 0x39),
            (0x60, 0x52),
            (0x64, 0x4B),
            (0x68, 0x48),
            (0xA0, 0x2A),
            (0xA2, 0x1D),
            (0xA4, 0x38),
        ] {
            assert_eq!(extended_scan_code(vk, raw), raw, "vk {vk:#x}");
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

#[cfg(test)]
mod sdl_switch_tests {
    use super::sdl_allowed;

    #[test]
    fn larp_sdl_off_values_skip_sdl_and_anything_else_keeps_it() {
        for off in ["0", "off", "OFF", "false", "False", "no", "NO", " 0 ", "off\n"] {
            assert!(!sdl_allowed(Some(off)), "{off:?} keeps SDL");
        }
        for on in [None, Some(""), Some("1"), Some("on"), Some("true"), Some("yes"), Some("auto"), Some("00"), Some("nope")] {
            assert!(sdl_allowed(on), "{on:?} skips SDL");
        }
    }
}
