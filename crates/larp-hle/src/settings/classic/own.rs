//! [nvfix] The rows of this menu that are our runner's: the menu's style, the settings export and
//! import, and Exit game.

use super::*;
use crate::settings::{menu, share};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Own {
    Style,
    Export,
    Import,
    Exit,
}

pub(super) fn words(own: Own) -> (&'static str, &'static str) {
    match own {
        Own::Style => ("New menu", "Switches to this runner's own menu. Its Menu style row brings this one back."),
        Own::Export => ("Export settings", "Writes every setting to a file you can keep or share."),
        Own::Import => ("Import settings", "Reads a settings file, chosen in a window, and applies it."),
        Own::Exit => (
            "Exit game",
            "Closes the game and keeps the compiled shaders for the next start. Save first: unsaved progress is lost.",
        ),
    }
}

pub(super) fn button(own: Own, armed: bool) -> &'static str {
    match own {
        Own::Style => "Switch",
        Own::Export => "Export",
        Own::Import => "Choose file",
        Own::Exit if armed => "Press again to exit",
        Own::Exit => "Exit now",
    }
}

pub(super) fn press(s: &mut State, own: Own) {
    match own {
        Own::Style => menu::switch_style(s),
        Own::Export => {
            let text = share::export(s);
            s.classic.status = Some(Status { text, problem: false });
        }
        Own::Import => {
            let text = share::start_import(s);
            s.classic.status = Some(Status { text, problem: false });
        }
        Own::Exit if s.classic.armed => {
            println!("settings       menu: Exit game");
            s.classic.status = Some(Status { text: "Closing the game...".into(), problem: false });
            // Off the input thread: the shader cache is written, then the process ends.
            std::thread::spawn(crate::modules::lifecycle::exit_game);
        }
        Own::Exit => s.classic.armed = true,
    }
}
