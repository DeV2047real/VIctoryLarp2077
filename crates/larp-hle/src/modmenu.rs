//! [nvfix] The mods' own menu pages, shown in a "Mods" tab of the runner's F10 menu (the new look,
//! `settings::look`): what VISE's menu (`vise-menu`) shows as "Extensions & Custom Menus". A Luau
//! script publishes its pages with `vise.menu.sync` (VISE's `scripts/lib/menu_bridge.luau` writes
//! them), and a row pressed here becomes the command its `vise.menu.poll_cmd` reads, in VISE's
//! words (`{"session":..,"seq":..,"menu_id":..,"item_id":..,"type":..,"value":..}`). After VISE
//! 1.2.1 (MIT, letilav0), `plugins/luau/src/plugin.cpp` `menu_sync` / `menu_poll_cmd`.

use std::sync::{Mutex, PoisonError};

/// One row of a page: an action, or a switch with its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub label: String,
    pub description: String,
    /// `Some(on)` for a switch.
    pub toggle: Option<bool>,
}

/// One mod's page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The script that published it.
    pub owner: String,
    pub id: String,
    pub title: String,
    pub description: String,
    pub items: Vec<Item>,
}

struct Store {
    pages: Vec<Page>,
    /// The last command, as the scripts read it, and the page it is for.
    command: Option<(String, String)>,
    seq: u64,
    /// Bumped on every change, so the menu knows to look again.
    generation: u64,
}

static STORE: Mutex<Store> = Mutex::new(Store { pages: Vec::new(), command: None, seq: 0, generation: 0 });

fn store() -> std::sync::MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The most pages kept, and rows on one page.
pub const MOST_PAGES: usize = 64;
pub const MOST_ITEMS: usize = 128;

/// `owner`'s pages are now `pages` (none: taken away).
pub fn publish(owner: &str, mut pages: Vec<Page>) {
    pages.truncate(MOST_PAGES);
    for p in &mut pages {
        p.owner = owner.to_owned();
        p.items.truncate(MOST_ITEMS);
    }
    let mut s = store();
    let before: Vec<Page> = s.pages.iter().filter(|p| p.owner == owner).cloned().collect();
    if before == pages {
        return;
    }
    // A page id belongs to the first script that published it.
    let taken: Vec<String> = s.pages.iter().filter(|p| p.owner != owner).map(|p| p.id.clone()).collect();
    pages.retain(|p| !taken.contains(&p.id));
    let at = s.pages.iter().position(|p| p.owner == owner).unwrap_or(s.pages.len());
    s.pages.retain(|p| p.owner != owner);
    let at = at.min(s.pages.len());
    s.pages.splice(at..at, pages);
    s.pages.truncate(MOST_PAGES);
    s.generation += 1;
}

/// The pages there are, in the order they came.
pub fn pages() -> Vec<Page> {
    store().pages.clone()
}

/// Bumped whenever the pages change.
pub fn generation() -> u64 {
    store().generation
}

/// Whether `owner` published page `menu_id`.
pub fn owns(owner: &str, menu_id: &str) -> bool {
    store().pages.iter().any(|p| p.owner == owner && p.id == menu_id)
}

/// The session of this run, as VISE's commands carry one (a script restarted mid-run must not
/// take an old command for a new one).
fn session() -> &'static str {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        format!("larp-{:x}-{:x}", std::process::id(), t & 0xFFFF_FFFF_FFFF)
    })
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Row `item_id` of page `menu_id` pressed: an action, or a switch set to `toggle`. The switch's
/// value is kept here at once, so the menu shows it before the script syncs again.
pub fn press(menu_id: &str, item_id: &str, toggle: Option<bool>) {
    let mut s = store();
    s.seq += 1;
    let (kind, value) = match toggle {
        Some(v) => ("toggle", v),
        None => ("action", false),
    };
    let raw = format!(
        r#"{{"session":"{}","seq":{},"menu_id":"{}","item_id":"{}","type":"{kind}","value":{value}}}"#,
        session(),
        s.seq,
        escape(menu_id),
        escape(item_id)
    );
    if let Some(v) = toggle
        && let Some(item) = s.pages.iter_mut().filter(|p| p.id == menu_id).flat_map(|p| p.items.iter_mut()).find(|i| i.id == item_id)
    {
        item.toggle = Some(v);
    }
    s.command = Some((raw, menu_id.to_owned()));
    s.generation += 1;
    tracing::info!(menu = menu_id, item = item_id, "mod menu: row pressed");
}

/// The last command and the page it is for.
pub fn command() -> Option<(String, String)> {
    store().command.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str) -> Page {
        Page {
            owner: String::new(),
            id: id.into(),
            title: id.into(),
            description: String::new(),
            items: vec![Item { id: "go".into(), label: "Go".into(), description: String::new(), toggle: None }],
        }
    }

    #[test]
    fn pages_commands_and_owners() {
        publish("a.luau", vec![page("one")]);
        publish("b.luau", vec![page("one"), page("two")]);
        let ids: Vec<String> = pages().iter().map(|p| p.id.clone()).collect();
        assert!(ids.contains(&"one".to_string()) && ids.contains(&"two".to_string()));
        assert!(owns("a.luau", "one") && !owns("b.luau", "one") && owns("b.luau", "two"));
        press("two", "go", None);
        let (raw, menu) = command().unwrap();
        assert_eq!(menu, "two");
        assert!(raw.contains(r#""item_id":"go","type":"action","value":false}"#), "{raw}");
        publish("a.luau", Vec::new());
        assert!(!owns("a.luau", "one"));
    }
}
