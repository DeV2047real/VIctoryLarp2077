//! [nvfix] `vise.input`, after VISE 1.2.1 (`plugins/luau/src/input_keys.cpp`, `input_pad.cpp`;
//! MIT, letilav0): the keyboard and mouse while the game is in front, the first pad always (the
//! runner's own pad reading, `larp_hle::modules::gameinput`, which sees a DualSense too). A press
//! is new once per script tick, for each script.

use std::ffi::c_void;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
}
#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn GetForegroundWindow() -> *mut c_void;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
}

/// What one script saw held at its last tick: keys (0..256) and pad buttons (by [`PadButton`]).
#[derive(Default)]
pub(crate) struct Edges {
    keys: Vec<u8>,
    pad: u32,
    /// Keys asked about this tick (only they are remembered for the next).
    asked: Vec<u8>,
    pad_now: u32,
    pad_asked: u32,
    pub(crate) warned: Vec<String>,
}

impl Edges {
    /// The tick ended: what was held is what the next tick's presses are new against.
    pub(crate) fn end_tick(&mut self) {
        self.keys = std::mem::take(&mut self.asked);
        self.pad = self.pad_now & self.pad_asked;
        self.pad_asked = 0;
    }

    pub(crate) fn key_pressed(&mut self, vk: u8) -> bool {
        let down = key_down(vk);
        if down && !self.asked.contains(&vk) {
            self.asked.push(vk);
        }
        down && !self.keys.contains(&vk)
    }

    pub(crate) fn pad_pressed(&mut self, b: PadButton) -> bool {
        let bit = 1u32 << b as u32;
        let down = pad_down(b);
        self.pad_asked |= bit;
        if down {
            self.pad_now |= bit;
        } else {
            self.pad_now &= !bit;
        }
        down && self.pad & bit == 0
    }
}

fn game_in_front() -> bool {
    // SAFETY: plain queries of the foreground window.
    unsafe {
        let w = GetForegroundWindow();
        let mut pid = 0;
        !w.is_null() && GetWindowThreadProcessId(w, &mut pid) != 0 && pid == GetCurrentProcessId()
    }
}

/// A key (VK 0..255) held now, while the game is in front.
pub(crate) fn key_down(vk: u8) -> bool {
    // SAFETY: a plain key query.
    vk != 0 && game_in_front() && unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000 != 0
}

/// VISE's friendly key names (`input_keys.cpp`), upper case.
pub(crate) fn key_code(name: &str) -> Option<u8> {
    let n = name.trim().to_ascii_uppercase();
    let b = n.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
        return Some(b[0]);
    }
    if let Some(f) = n.strip_prefix('F')
        && let Ok(k) = f.parse::<u8>()
        && (1..=24).contains(&k)
    {
        return Some(0x6F + k);
    }
    for prefix in ["NUMPAD", "NUM"] {
        if let Some(d) = n.strip_prefix(prefix)
            && let Ok(k) = d.parse::<u8>()
            && k <= 9
        {
            return Some(0x60 + k);
        }
    }
    Some(match n.as_str() {
        "SPACE" | "SPACEBAR" => 0x20,
        "SHIFT" => 0x10,
        "LSHIFT" => 0xA0,
        "RSHIFT" => 0xA1,
        "CTRL" | "CONTROL" => 0x11,
        "LCTRL" | "LCONTROL" => 0xA2,
        "RCTRL" | "RCONTROL" => 0xA3,
        "ALT" | "MENU" => 0x12,
        "LALT" | "LMENU" => 0xA4,
        "RALT" | "RMENU" => 0xA5,
        "ENTER" | "RETURN" => 0x0D,
        "ESC" | "ESCAPE" => 0x1B,
        "TAB" => 0x09,
        "BACKSPACE" | "BACK" => 0x08,
        "PAUSE" => 0x13,
        "CAPSLOCK" | "CAPS" => 0x14,
        "UP" => 0x26,
        "DOWN" => 0x28,
        "LEFT" => 0x25,
        "RIGHT" => 0x27,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" | "PGUP" => 0x21,
        "PAGEDOWN" | "PGDN" => 0x22,
        "INSERT" | "INS" => 0x2D,
        "DELETE" | "DEL" => 0x2E,
        "MULTIPLY" => 0x6A,
        "ADD" => 0x6B,
        "SUBTRACT" => 0x6D,
        "DECIMAL" => 0x6E,
        "DIVIDE" => 0x6F,
        "LMB" | "MOUSE1" => 0x01,
        "RMB" | "MOUSE2" => 0x02,
        "MMB" | "MOUSE3" => 0x04,
        "XBUTTON1" | "MOUSE4" => 0x05,
        "XBUTTON2" | "MOUSE5" => 0x06,
        "SEMICOLON" | ";" => 0xBA,
        "EQUALS" | "PLUS" | "=" => 0xBB,
        "COMMA" | "," => 0xBC,
        "MINUS" | "-" => 0xBD,
        "PERIOD" | "." => 0xBE,
        "SLASH" | "/" => 0xBF,
        "GRAVE" | "TILDE" | "`" => 0xC0,
        "LBRACKET" | "[" => 0xDB,
        "BACKSLASH" | "\\" => 0xDC,
        "RBRACKET" | "]" => 0xDD,
        "APOSTROPHE" | "'" => 0xDE,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PadButton {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    Ls,
    Rs,
    Start,
    Back,
    Guide,
    Touchpad,
    Up,
    Down,
    Left,
    Right,
}

/// VISE's pad button names, Xbox and PlayStation alike (`input_pad.cpp`).
pub(crate) fn pad_button(name: &str) -> Option<PadButton> {
    use PadButton::*;
    Some(match name.trim().to_ascii_uppercase().as_str() {
        "A" | "CROSS" => A,
        "B" | "CIRCLE" => B,
        "X" | "SQUARE" => X,
        "Y" | "TRIANGLE" => Y,
        "LB" | "L1" | "LEFT_SHOULDER" => Lb,
        "RB" | "R1" | "RIGHT_SHOULDER" => Rb,
        "LT" | "L2" | "LEFT_TRIGGER" => Lt,
        "RT" | "R2" | "RIGHT_TRIGGER" => Rt,
        "LS" | "L3" | "LEFT_STICK" => Ls,
        "RS" | "R3" | "RIGHT_STICK" => Rs,
        "START" | "OPTIONS" | "MENU" => Start,
        "BACK" | "VIEW" | "SELECT" | "SHARE" | "CREATE" => Back,
        "GUIDE" | "PS" | "HOME" => Guide,
        "TOUCHPAD" => Touchpad,
        "DPAD_UP" => Up,
        "DPAD_DOWN" => Down,
        "DPAD_LEFT" => Left,
        "DPAD_RIGHT" => Right,
        _ => return None,
    })
}

/// A trigger counts as held past this (of 255), as VISE's threshold.
const TRIGGER_HELD: u8 = 30;

pub(crate) fn pad_down(b: PadButton) -> bool {
    use PadButton::*;
    use larp_hle::modules::gameinput as gi;
    let Some(buttons) = gi::xinput_buttons() else { return false };
    let bit = match b {
        Up => 0x0001,
        Down => 0x0002,
        Left => 0x0004,
        Right => 0x0008,
        Start => 0x0010,
        Back => 0x0020,
        Ls => 0x0040,
        Rs => 0x0080,
        Lb => 0x0100,
        Rb => 0x0200,
        A => 0x1000,
        B => 0x2000,
        X => 0x4000,
        Y => 0x8000,
        Lt => return gi::xinput_triggers().0 > TRIGGER_HELD,
        Rt => return gi::xinput_triggers().1 > TRIGGER_HELD,
        // The runner keeps these for itself (its PS button and touchpad).
        Guide | Touchpad => return false,
    };
    buttons & bit != 0
}

/// XInput's stick dead zones (left 7849, right 8689), as VISE removes them.
fn stick(v: i16, dead: f32) -> f64 {
    let v = f32::from(v);
    let m = v.abs();
    if m <= dead {
        return 0.0;
    }
    f64::from(v.signum() * ((m - dead) / (32767.0 - dead)).min(1.0))
}

/// `pad_axis`: sticks -1..1 (up and right positive), triggers 0..1. `None` for an unknown name.
pub(crate) fn pad_axis(name: &str) -> Option<f64> {
    use larp_hle::modules::gameinput as gi;
    let n = name.trim().to_ascii_uppercase();
    if !matches!(n.as_str(), "LX" | "LY" | "RX" | "RY" | "LT" | "RT") {
        return None;
    }
    if gi::xinput_buttons().is_none() {
        return Some(0.0);
    }
    let s = gi::xinput_sticks();
    let (lt, rt) = gi::xinput_triggers();
    Some(match n.as_str() {
        "LX" => stick(s[0], 7849.0),
        "LY" => stick(s[1], 7849.0),
        "RX" => stick(s[2], 8689.0),
        "RY" => stick(s[3], 8689.0),
        "LT" => f64::from(lt) / 255.0,
        _ => f64::from(rt) / 255.0,
    })
}

pub(crate) fn pad_connected() -> bool {
    larp_hle::modules::gameinput::xinput_buttons().is_some()
}

/// `pad_type`: "dualsense" when the pad last used is a PlayStation pad, else "xbox"; "none".
pub(crate) fn pad_type() -> &'static str {
    if !pad_connected() {
        "none"
    } else if larp_hle::modules::gameinput::playstation_pad_last() {
        "dualsense"
    } else {
        "xbox"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_are_vise_s() {
        assert_eq!(key_code("r"), Some(b'R'));
        assert_eq!(key_code("7"), Some(b'7'));
        assert_eq!(key_code("F7"), Some(0x76));
        assert_eq!(key_code("f24"), Some(0x87));
        assert_eq!(key_code("NUMPAD5"), Some(0x65));
        assert_eq!(key_code("num0"), Some(0x60));
        assert_eq!(key_code("Enter"), Some(0x0D));
        assert_eq!(key_code("["), Some(0xDB));
        assert_eq!(key_code("F25"), None);
        assert_eq!(key_code("nope"), None);
    }

    #[test]
    fn pad_names_are_either_family_s() {
        assert_eq!(pad_button("cross"), Some(PadButton::A));
        assert_eq!(pad_button("A"), Some(PadButton::A));
        assert_eq!(pad_button("R2"), Some(PadButton::Rt));
        assert_eq!(pad_button("dpad_left"), Some(PadButton::Left));
        assert_eq!(pad_button("options"), Some(PadButton::Start));
        assert_eq!(pad_button("Z"), None);
        assert_eq!(stick(0, 7849.0), 0.0);
        assert_eq!(stick(32767, 7849.0), 1.0);
        assert!(stick(-20000, 7849.0) < 0.0);
        assert!(pad_axis("QQ").is_none());
    }
}
