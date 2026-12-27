//! [nvfix] Real Florida Overhaul (github.com/ZBGC/Real-Florida-Overhaul, MIT for its scripts and
//! art), built into the runner instead of run by VISE. The pack's files stay the pack's: they are
//! installed under a mods folder as `real-florida\` (its `bin\` as it is: `scripts\`, `mods\`),
//! and the runner reads them.
//!
//! Done here (its Luau scripts' behaviour, read from their own data files with [`luau`]):
//! - `real_south_florida.luau`: place, street and store names on the map, in the game's language
//!   (`real_south_florida_places.luau`, `real_south_florida_i18n.luau`);
//! - `real_brands_vi.luau`: car makes and models, gun and clothing names (`real_brands_vi_config.luau`);
//! - `real_apps_vi.luau`: the phone's app names (`real_apps_vi_config.luau`, `real_apps_vi_i18n.luau`).
//!
//! Each `user_<script>.luau` beside them overrides `enabled` toggles and other settings, as in the
//! pack. Names go to `larp_hle::labels`, which has no slot limit, so VISE's store juggling
//! (native store, gameui store, late clothing names) is not needed: every name is set.
//!
//! Not done yet: the pack's pictures (`mods\textures\*.dgtex`, VISE's vise-textures), its models
//! (`mods\stream\*`, VISE's vise-vfs), map icons and logo pins, The Big W and the radio.

pub mod luau;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use luau::{Key, Value};

/// The folder the pack is installed as, in a mods folder.
pub const FOLDER: &str = "real-florida";

/// The pack's root (with `scripts\lib`), in the first mods folder that has it.
pub fn root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LARP_FLORIDA_DIR").map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()) {
        return dir.join("scripts").join("lib").is_dir().then_some(dir);
    }
    super::mod_dirs().into_iter().map(|d| d.join(FOLDER)).find(|d| d.join("scripts").join("lib").is_dir())
}

fn read_file(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.trim_start_matches('\u{feff}').to_owned())
}

/// A config file's returned table with its `user_` file applied as the pack's scripts apply it:
/// `enabled` merged key by key, `categories` ignored, anything else replaced.
fn config(lib: &Path, file: &str, user: &str) -> Option<Value> {
    let mut base = luau::returned(&read_file(&lib.join(file))?);
    let Value::Table(table) = &mut base else { return None };
    if let Some(Value::Table(over)) = read_file(&lib.join(user)).map(|s| luau::returned(&s)) {
        for (k, v) in over.named() {
            match (k, v) {
                ("categories", _) => {}
                ("enabled", Value::Table(on)) => {
                    let slot = table.fields.iter().rposition(|(key, _)| matches!(key, Key::Str(s) if s == "enabled"));
                    let slot = match slot {
                        Some(s) => s,
                        None => {
                            table.fields.push((Key::Str("enabled".into()), Value::Table(Default::default())));
                            table.fields.len() - 1
                        }
                    };
                    if let Value::Table(enabled) = &mut table.fields[slot].1 {
                        for (ek, ev) in on.named() {
                            enabled.fields.push((Key::Str(ek.to_owned()), ev.clone()));
                        }
                    }
                }
                (k, v) => table.fields.push((Key::Str(k.to_owned()), v.clone())),
            }
        }
        tracing::info!(file = user, "real florida: user settings applied");
    }
    Some(base)
}

/// A translation table (`local T = { lang = { [english] = text } }`) and the language ids
/// (`I18n.LANG_ID_MAP`) of an i18n file.
pub struct I18n {
    env: std::collections::BTreeMap<String, Value>,
}

impl I18n {
    fn load(lib: &Path, file: &str) -> Option<Self> {
        Some(Self { env: luau::read(&read_file(&lib.join(file))?) })
    }
    fn language(&self, id: i64) -> Option<String> {
        self.env.get("I18n")?.get("LANG_ID_MAP").as_table()?.get_num(id as f64).as_str().map(str::to_owned)
    }
    fn translate<'a>(&'a self, text: &'a str, lang: &str) -> &'a str {
        if lang == "en" {
            return text;
        }
        self.env.get("T").map(|t| t.get(lang).get(text)).and_then(Value::as_str).unwrap_or(text)
    }
}

/// The language a config's `language` setting means: itself when set, else the game's
/// (`game` from `LOCALIZATION::GET_CURRENT_LANGUAGE`) through the i18n file's ids, else English.
fn language(setting: &Value, i18n: Option<&I18n>, game: Option<i64>) -> String {
    match setting.as_str() {
        Some(s) if !s.is_empty() && s != "auto" => s.to_ascii_lowercase(),
        _ => game.and_then(|id| i18n.and_then(|i| i.language(id))).unwrap_or_else(|| "en".into()),
    }
}

fn enabled(cfg: &Value, name: &str) -> Value {
    cfg.get("enabled").get(name).clone()
}

fn hashes(item: &Value) -> Vec<u32> {
    item.get("hashes")
        .as_table()
        .map(|t| t.items.iter().filter_map(Value::as_num).map(|n| n as u64 as u32).filter(|&h| h != 0).collect())
        .unwrap_or_default()
}

fn good(text: &str) -> bool {
    !text.is_empty() && text.len() <= larp_hle::labels::MAX_TEXT
}

/// `real_south_florida.luau`'s names: the big ones first, then any other category in file order.
pub fn places(cfg: &Value, i18n: Option<&I18n>, lang: &str) -> Vec<(u32, String)> {
    const ORDER: [&str; 11] = [
        "state_and_waters", "counties", "vice_city", "keys_and_outer_islands", "beaches_and_islands", "towns",
        "parks_and_landmarks", "venues_and_nightlife", "streets_and_highways", "extra_streets", "map_store_pois",
    ];
    let Some(categories) = cfg.get("categories").as_table() else { return Vec::new() };
    let mut order: Vec<&str> = ORDER.to_vec();
    for (name, _) in categories.named() {
        if !order.contains(&name) {
            order.push(name);
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cat in order {
        if enabled(cfg, cat) == Value::Bool(false) {
            continue;
        }
        let Some(entries) = categories.get(cat).as_table() else { continue };
        for item in &entries.items {
            let Some(name) = item.get("name").as_str() else { continue };
            let text = i18n.map_or(name, |i| i.translate(name, lang));
            if !good(text) {
                continue;
            }
            for h in hashes(item) {
                if seen.insert(h) {
                    out.push((h, text.to_owned()));
                }
            }
        }
    }
    out
}

/// `real_brands_vi.luau`'s names, in its order and with its rules for which categories load.
pub fn brands(cfg: &Value) -> Vec<(u32, String)> {
    const ORDER: [&str; 14] = [
        "car_makes", "car_models_iconic", "car_models_expanded", "weapon_makes", "weapon_models", "car_makes_extra",
        "weapon_models_long", "car_makes_more", "weapon_desert_eagle", "weapon_models_more", "clothes_and_shops",
        "vehicle_names", "vehicle_info_names", "souvenir_clothes",
    ];
    let compact = cfg.get("compact_hud_only") == &Value::Bool(true);
    let on = |name: &str| enabled(cfg, name) == Value::Bool(true);
    let load = |cat: &str| match cat {
        "car_makes_extra" => !compact && on("car_makes") && enabled(cfg, "car_makes_extra") != Value::Bool(false),
        "weapon_models_long" => !compact && on("weapon_models") && enabled(cfg, "weapon_models_long") != Value::Bool(false),
        "car_makes_more" => on("car_makes"),
        "weapon_desert_eagle" | "weapon_models_more" => on("weapon_models"),
        "vehicle_names" | "vehicle_info_names" | "clothes_and_shops" => !compact && on(cat),
        _ => on(cat),
    };
    let Some(categories) = cfg.get("categories").as_table() else { return Vec::new() };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cat in ORDER {
        if !load(cat) {
            continue;
        }
        let Some(entries) = categories.get(cat).as_table() else { continue };
        for item in &entries.items {
            let Some(name) = item.get("name").as_str().filter(|n| good(n)) else { continue };
            for h in hashes(item) {
                if seen.insert(h) {
                    out.push((h, name.to_owned()));
                }
            }
        }
    }
    out
}

/// `real_apps_vi.luau`'s names: `apps`, then `extended_apps` unless `compact_labels`.
pub fn apps(cfg: &Value, i18n: Option<&I18n>, lang: &str) -> Vec<(u32, String)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut tables = vec!["apps"];
    if cfg.get("compact_labels") != &Value::Bool(true) {
        tables.push("extended_apps");
    }
    for table in tables {
        let Some(t) = cfg.get(table).as_table() else { continue };
        for (app, entries) in t.named() {
            if enabled(cfg, app) == Value::Bool(false) {
                continue;
            }
            let Some(entries) = entries.as_table() else { continue };
            for item in &entries.items {
                let (Some(h), Some(text)) = (item.get("hash").as_num(), item.get("text").as_str()) else { continue };
                let h = h as u64 as u32;
                let text = i18n.map_or(text, |i| i.translate(text, lang));
                if h != 0 && good(text) && seen.insert(h) {
                    out.push((h, text.to_owned()));
                }
            }
        }
    }
    out
}

/// What [`start`] read before the title runs; the names go in on the first script tick, once
/// the game's language is known.
struct Pack {
    places: Option<Value>,
    places_i18n: Option<I18n>,
    brands: Option<Value>,
    apps: Option<Value>,
    apps_i18n: Option<I18n>,
}

impl Pack {
    fn load(root: &Path) -> Self {
        let lib = root.join("scripts").join("lib");
        let has = |script: &str| root.join("scripts").join(script).is_file();
        Self {
            places: has("real_south_florida.luau").then(|| config(&lib, "real_south_florida_places.luau", "user_real_south_florida.luau")).flatten(),
            places_i18n: I18n::load(&lib, "real_south_florida_i18n.luau"),
            brands: has("real_brands_vi.luau").then(|| config(&lib, "real_brands_vi_config.luau", "user_real_brands_vi.luau")).flatten(),
            apps: has("real_apps_vi.luau").then(|| config(&lib, "real_apps_vi_config.luau", "user_real_apps_vi.luau")).flatten(),
            apps_i18n: I18n::load(&lib, "real_apps_vi_i18n.luau"),
        }
    }

    /// Every name, in the order VISE would leave them (its scripts run by file name, the later
    /// one's name winning a label both set): apps, brands, places.
    fn names(&self, game_language: Option<i64>) -> (Vec<(u32, String)>, String) {
        let mut all = Vec::new();
        let mut lang = "en".to_owned();
        if let Some(cfg) = &self.apps {
            let l = language(cfg.get("language"), self.apps_i18n.as_ref(), game_language);
            all.extend(apps(cfg, self.apps_i18n.as_ref(), &l));
        }
        if let Some(cfg) = &self.brands {
            all.extend(brands(cfg));
        }
        if let Some(cfg) = &self.places {
            lang = language(cfg.get("language"), self.places_i18n.as_ref(), game_language);
            all.extend(places(cfg, self.places_i18n.as_ref(), &lang));
        }
        (all, lang)
    }
}

/// Reads the installed pack, if there is one, and sets its names on the first script tick.
/// Call after `larp_hle::script::install`, before the title runs. `LARP_REAL_FLORIDA=0` turns it off.
pub fn start() {
    if std::env::var("LARP_REAL_FLORIDA").is_ok_and(|v| v.trim() == "0") {
        tracing::info!("real florida: off (LARP_REAL_FLORIDA=0)");
        return;
    }
    let Some(root) = root() else {
        tracing::debug!("real florida: not installed (no {FOLDER}\\scripts\\lib in a mods folder)");
        return;
    };
    let pack = Pack::load(&root);
    tracing::info!(root = %root.display(), places = pack.places.is_some(), brands = pack.brands.is_some(), apps = pack.apps.is_some(), "real florida: found");
    static DONE: AtomicBool = AtomicBool::new(false);
    let pack = std::sync::Mutex::new(Some(pack));
    larp_hle::script::on_tick(Arc::new(move |_| {
        if DONE.load(Ordering::Relaxed) {
            return;
        }
        let Some(pack) = pack.lock().ok().and_then(|mut p| p.take()) else { return };
        DONE.store(true, Ordering::Relaxed);
        let game = larp_hle::script::call_named("LOCALIZATION::GET_CURRENT_LANGUAGE", &[]).map(|r| r[0] as u32 as i32 as i64);
        let (names, lang) = pack.names(game);
        let set = names.iter().filter(|(h, t)| larp_hle::labels::set(*h, t)).count();
        tracing::info!(names = names.len(), set, lang = %lang, game_language = ?game, "real florida: names in");
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACES: &str = r#"local Config = {}
Config.language = "auto"
Config.enabled = { counties = true, towns = false, extra = true }
Config.categories = {
    extra = { { orig = "X", name = "Extra", hashes = { 0x10 } } },
    towns = { { orig = "T", name = "Town", hashes = { 0x20 } } },
    counties = { { orig = "C", name = "Miami-Dade County", hashes = { 0x30, 0x10 } } },
}
return Config
"#;
    const I18N: &str = r#"local I18n = {}
I18n.LANG_ID_MAP = { [0] = "en", [1] = "fr" }
local T: { [string]: { [string]: string } } = { fr = { ["Miami-Dade County"] = "Comté de Miami-Dade" } }
function I18n.translate(name: string, lang: string): string return name end
return I18n
"#;

    #[test]
    fn places_go_big_first_skip_disabled_and_translate() {
        let cfg = luau::returned(PLACES);
        let i18n = I18n { env: luau::read(I18N) };
        assert_eq!(language(cfg.get("language"), Some(&i18n), Some(1)), "fr");
        assert_eq!(language(&Value::Str("ES".into()), Some(&i18n), Some(1)), "es");
        let names = places(&cfg, Some(&i18n), "fr");
        // counties (in the fixed order) before `extra`; 0x10 taken by the county first.
        assert_eq!(names, vec![(0x30, "Comté de Miami-Dade".into()), (0x10, "Comté de Miami-Dade".into())]);
    }

    #[test]
    fn brands_follow_their_loading_rules() {
        let cfg = luau::returned(
            r#"local Config = {}
Config.compact_hud_only = false
Config.enabled = { car_makes = true, weapon_models = false, souvenir_clothes = false, clothes_and_shops = true }
Config.categories = {
    car_makes = { { name = "Toyota", hashes = { 1 } } },
    car_makes_more = { { name = "Lexus", hashes = { 2 } } },
    weapon_desert_eagle = { { name = "Desert Eagle", hashes = { 3 } } },
    clothes_and_shops = { { name = "Nike", hashes = { 4, 1 } } },
}
return Config
"#,
        );
        assert_eq!(brands(&cfg), vec![(1, "Toyota".into()), (2, "Lexus".into()), (4, "Nike".into())]);
    }

    #[test]
    fn apps_respect_toggles_and_compact_labels() {
        let cfg = luau::returned(
            r#"local Config = {}
Config.compact_labels = true
Config.enabled = { uber = true, cashapp = false }
Config.apps = {
    uber = { { hash = 0x2AA4BEB8, text = "Uber" } },
    cashapp = { { hash = 0x507D7316, text = "Cash App" } },
}
Config.extended_apps = { uber = { { hash = 0x99, text = "Uber Eats" } } }
return Config
"#,
        );
        assert_eq!(apps(&cfg, None, "en"), vec![(0x2AA4_BEB8, "Uber".into())]);
    }

    /// The pack itself, when it is beside the repository (not part of it): every file reads.
    #[test]
    fn the_real_pack_reads_when_present() {
        let Some(root) = std::env::var_os("LARP_FLORIDA_TEST_DIR").map(PathBuf::from) else { return };
        let pack = Pack::load(&root);
        let (names, lang) = pack.names(Some(0));
        assert_eq!(lang, "en");
        assert!(names.len() > 1000, "{}", names.len());
        let (fr, _) = pack.names(Some(1));
        assert!(fr.iter().zip(&names).any(|(a, b)| a.1 != b.1));
    }
}
