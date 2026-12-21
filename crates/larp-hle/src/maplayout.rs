//! [nvfix] The pause map zooms out about twice as far.
//!
//! The big map's screens are binary layouts ([`crate::rbf`]) the title opens from memory as it
//! does the pause menu's, so `crate::pauselayout::swap` hands it our changed copy in the same
//! way. Three numbers of the map in them are changed ([`VALUES`]): how far it zooms out flat and
//! tilted, and the tilted view's angle, without which the tilted map would not show more. They
//! are those of Wider Pause Map by Detrix, which puts them into a copy of the title's archive.

use crate::rbf::{self, Element, Node};

/// Looked for before a file is read in full: only the map's screens have it.
pub const MARK: &[u8] = b"IsometricZoomMin";

/// Each value's name, what the title has and what it becomes.
const VALUES: [(&[u8], f64, f64); 3] =
    [(b"ZoomMin", 0.04, 0.02), (b"IsometricZoomMin", 0.04, 0.02), (b"IsometricCameraFoV", 14.0, 28.0)];

/// The type of a double in the title's files.
const DOUBLE: u8 = 4;

/// Off with `LARP_WIDE_MAP=0`: the map is the title's own.
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_WIDE_MAP").is_ok_and(|v| matches!(v.trim(), "0" | "off")))
}

/// Changes the values in `kids` and below, counting each in `done`; false where one is not what
/// the title has.
fn widen(kids: &mut [Node], done: &mut [usize; 3]) -> bool {
    kids.iter_mut().all(|k| {
        let Node::Element(e) = k else { return true };
        match VALUES.iter().position(|(name, ..)| *name == e.name.as_slice()) {
            Some(i) => {
                let (_, from, to) = VALUES[i];
                done[i] += 1;
                set(e, from, to)
            }
            None => widen(&mut e.kids, done),
        }
    })
}

fn set(e: &mut Element, from: f64, to: f64) -> bool {
    let is = <[u8; 8]>::try_from(e.value.as_slice()).map(f64::from_le_bytes);
    if e.kind != DOUBLE || !is.is_ok_and(|v| (v - from).abs() < 1e-6) {
        return false;
    }
    e.value = to.to_le_bytes().to_vec();
    true
}

/// A map screen zooming out further; `None` where it is not as expected: each value there, once
/// per map, and as the title has it.
pub fn edit(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut doc = rbf::parse(bytes)?;
    let mut done = [0; 3];
    if !widen(&mut doc.kids, &mut done) || done[0] == 0 || done != [done[0]; 3] {
        return None;
    }
    rbf::write(&doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbf::Doc;

    fn number(name: &str, value: f64) -> Node {
        let value = value.to_le_bytes().to_vec();
        Node::Element(Element { name: name.into(), kind: DOUBLE, value, a: 0, b: 0, attrs: Vec::new(), kids: Vec::new() })
    }

    fn screen(values: &[(&str, f64)]) -> Vec<u8> {
        let kids = values.iter().map(|&(n, v)| number(n, v)).collect();
        let map = Element { name: b"PauseMap".to_vec(), kind: 0, value: Vec::new(), a: 0, b: 0, attrs: Vec::new(), kids };
        rbf::write(&Doc { version: Some(1), kids: vec![Node::Element(map)] }).unwrap()
    }

    const TITLE: [(&str, f64); 4] = [("ZoomMin", 0.04), ("ZoomMax", 1.2), ("IsometricCameraFoV", 14.0), ("IsometricZoomMin", 0.04)];

    #[test]
    fn the_map_zooms_out_twice_as_far_and_nothing_else_changes() {
        let wide = [("ZoomMin", 0.02), ("ZoomMax", 1.2), ("IsometricCameraFoV", 28.0), ("IsometricZoomMin", 0.02)];
        assert_eq!(edit(&screen(&TITLE)), Some(screen(&wide)));
    }

    #[test]
    fn a_map_not_as_expected_is_left_alone() {
        let mut other = TITLE;
        other[0].1 = 0.05;
        assert_eq!(edit(&screen(&other)), None, "another value");
        assert_eq!(edit(&screen(&TITLE[..3])), None, "one missing");
        assert_eq!(edit(&screen(&[])), None);
    }

    /// The title's own map screen, captured by `crate::filelog` (`LARP_MAP_LAYOUT` names it; game
    /// data, so never in the repository).
    #[test]
    #[ignore = "needs a captured map screen"]
    fn the_title_s_map_takes_the_values() {
        let bytes = std::fs::read(std::env::var_os("LARP_MAP_LAYOUT").expect("LARP_MAP_LAYOUT")).unwrap();
        let out = edit(&bytes).unwrap();
        assert_eq!(out.len(), bytes.len());
        // Three doubles and nothing else.
        let changed: Vec<usize> = (0..out.len()).filter(|&i| out[i] != bytes[i]).collect();
        assert!((3..=24).contains(&changed.len()), "{changed:?}");
        assert_eq!(edit(&out), None, "already wide");
    }
}
