//! [nvfix] Export and import of the F10 menu's settings, to share them as one `.ini`. Ported
//! from LarpCity v1.3.0 (GPL-3.0-or-later; `crates/larp-hle/src/settings/share.rs`), in its format, so
//! that a file exported by either imports into the other.
//!
//! The file names every setting the menu has by its stable key, in two
//! sections: `[settings]` (the options of `settings.ini`) and `[menu]` (the
//! menu's own file: style, see-through, text size). It is self-describing:
//! `[larp-settings]` has a `format` and a `version`. LarpCity's `[controls]`
//! (its `controls.ini`) and its start options are passed over: this build has
//! neither. LarpCity's new names of the texture options are read as this
//! build's (`texture_distance_all` is `tex_lod_scale_global`).
//!
//! Nothing machine-specific goes in: no folder, no path, no DLL, nothing that
//! names a device, and no memory budget. On import an unknown key is ignored,
//! a value the option does not take is skipped, and so is an excluded key or
//! a value that is a path, even if a hand-made file has them. Every value goes
//! through the same save path the menu's own changes use.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use larp_game::settings::{SETTINGS, When};

use super::{Pick, State, look, menu, parse as parse_choice};

/// The columns a note has in the classic panel's one line.
const NOTE_COLUMNS: usize = 74;

/// The file the export writes, beside `settings.ini`.
pub(super) const FILE_NAME: &str = "larp-settings-export.ini";
/// The format's name and version, in `[larp-settings]`.
const FORMAT: &str = "larp-settings";
const VERSION: u32 = 1;
/// A file larger than this is not a settings file.
const MAX_BYTES: u64 = 1 << 20;

const HEADER: &str = "larp-settings";
const SETTINGS_SECTION: &str = "settings";
const MENU_SECTION: &str = "menu";

/// Keys that are never exported and never imported: the memory budgets,
/// which depend on the machine's card and memory.
const EXCLUDED: &[&str] = &["stream_budget", "card_budget"];

/// LarpCity's names of options this build still calls by their first names (its
/// `RENAMED_KEYS`, the other way round): LarpCity's name, then ours.
const LARPCITY_NAMES: &[(&str, &str)] = &[
    ("object_detail_distance", "lod_scale"),
    ("texture_distance_all", "tex_lod_scale_global"),
    ("texture_distance_high_mat", "tex_lod_scale_mat_high"),
    ("texture_distance_medium_mat", "tex_lod_scale_mat_med"),
    ("texture_distance_low_mat", "tex_lod_scale_mat_low"),
    ("texture_distance_buildings", "tex_lod_scale_buildings"),
    ("texture_distance_objects", "tex_lod_scale_objects"),
    ("texture_distance_hd_models", "tex_lod_scale_hd"),
    ("texture_distance_lone_hd", "tex_lod_scale_orphan_hd"),
    ("texture_distance_distant", "tex_lod_scale_lod"),
    ("texture_distance_far_1", "tex_lod_scale_slod1"),
    ("texture_distance_far_2", "tex_lod_scale_slod2"),
    ("texture_distance_far_3", "tex_lod_scale_slod3"),
    ("texture_distance_far_4", "tex_lod_scale_slod4"),
    ("texture_upgrades_a_frame", "max_tex_upgrades_per_frame"),
    ("decoration_texture_shift", "decoration_resolution_shift"),
    ("texture_level_bias", "manual_mip_bias"),
    ("people_texture_limit", "ped_max_texture_quality"),
    ("people_props_texture_limit", "ped_prop_max_texture_quality"),
    ("vehicle_texture_limit", "vehicle_max_texture_quality"),
    ("weapon_texture_limit", "weapon_max_texture_quality"),
];

/// This build's key for `key`, which may be LarpCity's name of it.
fn our_key(key: &str) -> &str {
    LARPCITY_NAMES.iter().find(|(theirs, _)| *theirs == key).map_or(key, |&(_, ours)| ours)
}

/// Whether `key` is machine-specific: by name, or by looking like a folder,
/// a path, a library or a device.
pub(super) fn excluded(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    EXCLUDED.contains(&k.as_str())
        || k.ends_with("_dir")
        || k.ends_with("_id")
        || ["path", "folder", "dll", "device", "guid", "serial"].iter().any(|w| k.contains(w))
}

/// Whether `value` is a path (a drive, a UNC path or a slash).
fn looks_like_path(value: &str) -> bool {
    value.contains(":\\") || value.contains(":/") || value.starts_with("\\\\") || value.starts_with('/') || value.contains('\\')
}

/// One `key = value` of the export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) section: &'static str,
    pub(super) key: String,
    pub(super) value: String,
}

fn entry(section: &'static str, key: &str, value: impl Into<String>) -> Entry {
    Entry { section, key: key.to_owned(), value: value.into() }
}

/// What the F10 menu has now, as entries, every excluded key left out.
pub(super) fn snapshot(s: &State) -> Vec<Entry> {
    let mut out = Vec::new();
    for o in &s.opts {
        let text = o.wanted.map_or("default", |i| o.def.choices[i].text);
        out.push(entry(SETTINGS_SECTION, o.def.key, text));
    }
    out.push(entry(MENU_SECTION, "style", if menu::classic(s) { "classic" } else { "new" }));
    out.push(entry(MENU_SECTION, "see", menu::see(s).to_string()));
    out.push(entry(MENU_SECTION, "text", look::text_name(s)));
    out.push(entry(MENU_SECTION, "prompts", menu::PROMPTS[menu::prompts(s)].0));
    out.retain(|e| !excluded(&e.key));
    out
}

/// The export's text.
pub(super) fn render(entries: &[Entry]) -> String {
    let mut out = String::from(
        "; VIctoryLarp2077 settings export (F10 menu), in LarpCity's format. Share this\n\
         ; file and import it with F10 > Import settings (Display tab).\n\
         ; Never in it: folders, paths, DLLs, device names, memory budgets.\n\
         ; Unknown keys are ignored and invalid values skipped.\n\n",
    );
    out.push_str(&format!("[{HEADER}]\nformat = {FORMAT}\nversion = {VERSION}\n"));
    for section in [SETTINGS_SECTION, MENU_SECTION] {
        let mut any = false;
        for e in entries.iter().filter(|e| e.section == section) {
            if !any {
                out.push_str(&format!("\n[{section}]\n"));
                any = true;
            }
            out.push_str(&format!("{} = {}\n", e.key, e.value));
        }
    }
    out
}

/// A line of an import file: its number, section, key and value.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Line {
    pub(super) number: usize,
    pub(super) section: String,
    pub(super) key: String,
    pub(super) value: String,
}

/// The lines of an import file, or why it is not a settings file.
pub(super) fn parse(text: &str) -> Result<Vec<Line>, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut section = String::new();
    let mut lines = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let t = raw.split([';', '#']).next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        if let Some(name) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            section = name.trim().to_ascii_lowercase();
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            lines.push(Line { number: i + 1, section: section.clone(), key: k.trim().to_ascii_lowercase(), value: v.trim().to_owned() });
        }
    }
    let header = |key: &str| lines.iter().rev().find(|l| l.section == HEADER && l.key == key).map(|l| l.value.as_str());
    let version = header("version")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|_| header("format").is_none_or(|f| f.eq_ignore_ascii_case(FORMAT)))
        .ok_or_else(|| "not a settings file made by the export (no [larp-settings] version)".to_owned())?;
    if version == 0 || version > VERSION {
        return Err(format!("version {version} is not one this build reads (it reads up to {VERSION})"));
    }
    Ok(lines)
}

/// A value of the menu's own file to set.
#[derive(Debug, PartialEq)]
pub(super) enum MenuSet {
    Style { classic: bool },
    See(u8),
    Text(&'static str),
    Prompts(usize),
}

/// What an import will do, checked: nothing here is applied yet.
#[derive(Default)]
pub(super) struct Plan {
    /// An option of `SETTINGS` (its index) and the pick.
    pub(super) settings: Vec<(usize, Pick)>,
    pub(super) menu: Vec<MenuSet>,
    /// Keys skipped and why.
    pub(super) skipped: Vec<(String, String)>,
    /// Keys this build does not know (not a failure: a newer file's, or LarpCity's own).
    pub(super) ignored: Vec<String>,
}

fn not_a_value(plan: &mut Plan, name: &str, value: &str) {
    plan.skipped.push((name.to_owned(), format!("`{value}` is not a value it takes")));
}

/// The lines with a key that comes again later left out: of a key written
/// twice (a hand-edited file) the last line counts.
fn last_line_wins(lines: &[Line]) -> Vec<&Line> {
    let mut seen = std::collections::HashSet::new();
    let mut kept: Vec<&Line> = lines.iter().rev().filter(|l| seen.insert((l.section.as_str(), l.key.as_str()))).collect();
    kept.reverse();
    kept
}

/// Checks every line of an import file against what the menu has.
pub(super) fn plan(lines: &[Line]) -> Plan {
    let mut plan = Plan::default();
    for l in last_line_wins(lines) {
        if l.section == HEADER {
            continue;
        }
        let name = format!("{}.{}", l.section, l.key);
        if excluded(&l.key) {
            plan.skipped.push((name, "machine-specific, never imported".to_owned()));
            continue;
        }
        if looks_like_path(&l.value) {
            plan.skipped.push((name, "a path, never imported".to_owned()));
            continue;
        }
        match l.section.as_str() {
            SETTINGS_SECTION => match SETTINGS.iter().position(|d| d.key == our_key(&l.key)) {
                None => plan.ignored.push(name),
                Some(i) => match parse_choice(&SETTINGS[i], &l.value) {
                    Some(pick) => plan.settings.push((i, pick)),
                    None => not_a_value(&mut plan, &name, &l.value),
                },
            },
            MENU_SECTION => match l.key.as_str() {
                "style" => match l.value.to_ascii_lowercase().as_str() {
                    "classic" => plan.menu.push(MenuSet::Style { classic: true }),
                    "new" => plan.menu.push(MenuSet::Style { classic: false }),
                    _ => not_a_value(&mut plan, &name, &l.value),
                },
                "see" => match l.value.parse::<u8>().ok().filter(|v| menu::SEES.contains(v)) {
                    Some(v) => plan.menu.push(MenuSet::See(v)),
                    None => not_a_value(&mut plan, &name, &l.value),
                },
                "text" => match look::text_names().into_iter().find(|t| t.eq_ignore_ascii_case(&l.value)) {
                    Some(t) => plan.menu.push(MenuSet::Text(t)),
                    None => not_a_value(&mut plan, &name, &l.value),
                },
                "prompts" => match menu::PROMPTS.iter().position(|p| p.0.eq_ignore_ascii_case(&l.value)) {
                    Some(i) => plan.menu.push(MenuSet::Prompts(i)),
                    None => not_a_value(&mut plan, &name, &l.value),
                },
                _ => plan.ignored.push(name),
            },
            _ => plan.ignored.push(name),
        }
    }
    plan
}

/// The result of an import, for the menu's note and the log.
pub(super) struct Outcome {
    pub(super) applied: usize,
    pub(super) skipped: Vec<(String, String)>,
    pub(super) ignored: usize,
    /// Something waits for the next start.
    pub(super) restart: bool,
}

impl Outcome {
    pub(super) fn note(&self) -> String {
        let mut note = larp_core::i18n::format("share.imported", &[&self.applied, &self.skipped.len(), &self.ignored]);
        if self.restart {
            note.push(' ');
            note.push_str(larp_core::i18n::text("share.restart"));
        }
        note
    }
}

/// Puts a checked plan into the menu: every value through the menu's own
/// way of changing it (so it is saved where the menu saves it).
pub(super) fn apply(s: &mut State, mut plan: Plan) -> Outcome {
    let mut applied = 0;
    let mut restart = false;
    for (i, pick) in std::mem::take(&mut plan.settings) {
        let key = SETTINGS[i].key;
        let Some(o) = s.opts.iter().position(|o| o.def.key == key) else {
            plan.ignored.push(format!("{SETTINGS_SECTION}.{key}"));
            continue;
        };
        if let Some(var) = s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
            plan.skipped.push((format!("{SETTINGS_SECTION}.{key}"), format!("fixed by {var} in the environment")));
            continue;
        }
        if s.opts[o].wanted != pick && matches!(s.opts[o].when(s.live), When::Start(_)) {
            restart = true;
        }
        menu::change(s, o, pick);
        applied += 1;
    }
    for set in std::mem::take(&mut plan.menu) {
        match set {
            MenuSet::Style { classic } => {
                if menu::classic(s) != classic {
                    menu::switch_style(s);
                }
            }
            MenuSet::See(v) => menu::set_see(s, v),
            MenuSet::Text(name) => menu::set_value(s, "text", (name != look::text_names()[0]).then_some(name)),
            MenuSet::Prompts(i) => menu::set_prompts(s, i),
        }
        applied += 1;
    }
    for (key, why) in &plan.skipped {
        println!("settings       import: skipped {key}: {why}");
    }
    for key in &plan.ignored {
        println!("settings       import: ignored unknown key {key}");
    }
    Outcome { applied, skipped: plan.skipped, ignored: plan.ignored.len(), restart }
}

/// A settings file's text: UTF-16 by its byte order mark, else UTF-8 with
/// any byte that is not replaced, without a leading byte order mark.
fn decode(bytes: &[u8]) -> String {
    let wide = |le: bool| {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, ..] => wide(true),
        [0xFE, 0xFF, ..] => wide(false),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Reads `path` as an export and applies it; the note says what happened.
pub(super) fn import_file(s: &mut State, path: &Path) -> String {
    let result = (|| -> Result<Outcome, String> {
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        if meta.len() > MAX_BYTES {
            return Err("the file is too large to be a settings file".to_owned());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let lines = parse(&decode(&bytes))?;
        Ok(apply(s, plan(&lines)))
    })();
    match result {
        Ok(outcome) => {
            println!(
                "settings       import: {}: {} applied, {} skipped, {} ignored{}",
                path.display(),
                outcome.applied,
                outcome.skipped.len(),
                outcome.ignored,
                if outcome.restart { ", some at the next start" } else { "" }
            );
            outcome.note()
        }
        Err(e) => {
            println!("settings       import: {} not imported ({e})", path.display());
            larp_core::i18n::format("share.import_failed", &[&e])
        }
    }
}

/// `path` as an absolute path Explorer and the Shell take: made absolute
/// against the working folder (an empty one is the working folder itself),
/// slashes and `..` as the OS normalises them, and without the `\\?\` prefix.
pub(super) fn absolute_clean(path: &Path) -> PathBuf {
    let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    PathBuf::from(strip_verbatim(&abs.to_string_lossy()))
}

/// `text` without a verbatim prefix: `\\?\C:\x` is `C:\x`, `\\?\UNC\h\s` is `\\h\s`.
fn strip_verbatim(text: &str) -> String {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.to_owned()
    }
}

/// `text` in at most `width` columns, its end kept (`...` before it).
fn shorten_tail(text: &str, width: usize) -> String {
    let n = text.chars().count();
    if n <= width {
        return text.to_owned();
    }
    let keep = width.saturating_sub(3);
    let tail: String = text.chars().skip(n - keep).collect();
    format!("...{tail}")
}

/// Where the export is written: beside `settings.ini`.
pub(super) fn export_path(s: &State) -> PathBuf {
    s.path.with_file_name(FILE_NAME)
}

/// Writes the export and shows it in Explorer; the note says where.
pub(super) fn export(s: &State) -> String {
    let entries = snapshot(s);
    let path = export_path(s);
    match super::write_file(&path, &render(&entries)) {
        Ok(()) => {
            let full = absolute_clean(&path);
            println!("settings       export: {} values written to {}", entries.len(), full.display());
            show_in_explorer(&full);
            // One line of the classic panel: the path's end if it does not fit.
            let room = NOTE_COLUMNS
                .saturating_sub(larp_core::i18n::display_width(&larp_core::i18n::format("share.exported", &[&entries.len(), &""])));
            larp_core::i18n::format("share.exported", &[&entries.len(), &shorten_tail(&full.to_string_lossy(), room)])
        }
        Err(e) => {
            println!("settings       export: {} not written ({e})", path.display());
            larp_core::i18n::format("share.export_failed", &[&e])
        }
    }
}

/// Selects `file` in Explorer, from a thread of its own (nothing waits).
#[cfg(windows)]
fn show_in_explorer(file: &Path) {
    use std::os::windows::process::CommandExt;
    let arg = format!("/select,\"{}\"", file.display());
    let _ = std::thread::Builder::new().name("larp-show-export".into()).spawn(move || {
        // Explorer's exit code is 1 on success: only a failure to start counts.
        if let Err(e) = std::process::Command::new("explorer.exe").raw_arg(arg).spawn() {
            tracing::warn!("settings: explorer.exe did not open the export ({e})");
        }
    });
}

#[cfg(not(windows))]
fn show_in_explorer(_file: &Path) {}

// ------------------------------------------------------------------ dialog

/// The open-file dialog's state: it runs on a thread of its own, so that the
/// title's and the renderer's threads never wait for it.
#[derive(Default)]
enum Dialog {
    #[default]
    Idle,
    Running,
    /// The file chosen, none if cancelled, or why not.
    Done(Result<Option<PathBuf>, String>),
}

static DIALOG: Mutex<Dialog> = Mutex::new(Dialog::Idle);

fn dialog() -> std::sync::MutexGuard<'static, Dialog> {
    DIALOG.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the dialog is open. The menu takes all input meanwhile.
pub(super) fn picking() -> bool {
    matches!(*dialog(), Dialog::Running)
}

/// The dialog's result, once, if it has ended.
pub(super) fn take_picked() -> Option<Result<Option<PathBuf>, String>> {
    let mut state = dialog();
    if matches!(*state, Dialog::Done(_)) {
        match std::mem::take(&mut *state) {
            Dialog::Done(result) => Some(result),
            _ => None,
        }
    } else {
        None
    }
}

/// Opens the dialog (in `start`'s folder) on its own thread. False if a
/// dialog is open already or the thread cannot start.
pub(super) fn start_picker(start: Option<PathBuf>) -> bool {
    {
        let mut state = dialog();
        if !matches!(*state, Dialog::Idle) {
            return false;
        }
        *state = Dialog::Running;
    }
    let owner = game_window();
    let spawned = std::thread::Builder::new().name("larp-import-dialog".into()).spawn(move || {
        let result = std::panic::catch_unwind(|| pick_file(owner, start.as_deref()))
            .unwrap_or_else(|_| Err("the file dialog failed".to_owned()));
        *dialog() = Dialog::Done(result);
    });
    if spawned.is_err() {
        *dialog() = Dialog::Idle;
        return false;
    }
    true
}

/// The window the dialog belongs to: the foreground window if it is ours (the
/// menu was just used in it), else none.
#[cfg(windows)]
fn game_window() -> isize {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: plain queries; the handle is only passed on.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return 0;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() { hwnd as isize } else { 0 }
    }
}

#[cfg(not(windows))]
fn game_window() -> isize {
    0
}

/// The native open-file dialog (`IFileOpenDialog`): the `.ini` chosen, none
/// if cancelled.
#[cfg(windows)]
fn pick_file(owner: isize, start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FileOpenDialog, IFileOpenDialog, IShellItem,
        SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, PCWSTR, w};

    const ERROR_CANCELLED: u32 = 1223;
    // SAFETY: COM on a thread of its own, initialised and uninitialised here;
    // every interface is released before `CoUninitialize`.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init.is_err() {
            return Err(format!("COM did not start ({init:?})"));
        }
        let result = (|| -> windows::core::Result<Option<PathBuf>> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let options = dialog.GetOptions()?;
            dialog.SetOptions(options | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST | FOS_NOCHANGEDIR)?;
            dialog.SetTitle(w!("Import F10 settings (.ini)"))?;
            let types = [
                COMDLG_FILTERSPEC { pszName: w!("Settings (*.ini)"), pszSpec: w!("*.ini") },
                COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
            ];
            dialog.SetFileTypes(&types)?;
            if let Some(start) = start {
                let wide: Vec<u16> = start.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
                if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None) {
                    let _ = dialog.SetFolder(&item);
                }
            }
            let parent = (owner != 0).then(|| HWND(owner as *mut core::ffi::c_void));
            if let Err(e) = dialog.Show(parent) {
                if e.code() == HRESULT::from_win32(ERROR_CANCELLED) {
                    return Ok(None);
                }
                return Err(e);
            }
            let item = dialog.GetResult()?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(OsString::from_wide(name.as_wide()));
            CoTaskMemFree(Some(name.0 as *const core::ffi::c_void));
            Ok(Some(path))
        })();
        CoUninitialize();
        result.map_err(|e| e.to_string())
    }
}

#[cfg(not(windows))]
fn pick_file(_owner: isize, _start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    Err("no file dialog on this host".to_owned())
}

/// What the file dialog gave: imported, or why not.
pub(super) fn finish_pick(s: &mut State, result: Result<Option<PathBuf>, String>) -> String {
    match result {
        Ok(None) => larp_core::i18n::text("share.cancelled").to_owned(),
        Err(e) => larp_core::i18n::format("share.dialog_failed", &[&e]),
        Ok(Some(path)) => import_file(s, &path),
    }
}

/// Starts the import's dialog; the note says what to do or why not.
pub(super) fn start_import(s: &State) -> String {
    // The dialog's start folder must be absolute (`SHCreateItemFromParsingName`);
    // a bare `settings.ini` has the working folder.
    let start = Some(absolute_clean(s.path.parent().unwrap_or(Path::new(""))));
    if start_picker(start) {
        larp_core::i18n::text("share.choose").to_owned()
    } else {
        larp_core::i18n::text("share.dialog_busy").to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_exported_is_imported_as_it_was() {
        let entries = vec![
            entry(SETTINGS_SECTION, "gamma", "default"),
            entry(SETTINGS_SECTION, "upscaler", "default"),
            entry(MENU_SECTION, "style", "new"),
            entry(MENU_SECTION, "see", "30"),
            entry(MENU_SECTION, "text", "large"),
        ];
        let text = render(&entries);
        assert!(text.contains("[larp-settings]\nformat = larp-settings\nversion = 1"), "{text}");
        let plan = plan(&parse(&text).expect("our own export parses"));
        assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
        assert!(plan.ignored.is_empty(), "{:?}", plan.ignored);
        let keys: Vec<&str> = plan.settings.iter().map(|&(i, _)| SETTINGS[i].key).collect();
        assert_eq!(keys, ["gamma", "upscaler"]);
        assert_eq!(plan.menu, [MenuSet::Style { classic: false }, MenuSet::See(30), MenuSet::Text("large")]);
    }

    #[test]
    fn a_larpcity_export_imports_by_our_names() {
        let text = "[larp-settings]\nversion = 1\n[settings]\ntexture_distance_buildings = 4\nhud_scale = 75%\n\
                    stream_budget = 3000\n[controls]\nsensitivity = 1.5\n[menu]\nconsole = series-s\n";
        let plan = plan(&parse(text).unwrap());
        let keys: Vec<&str> = plan.settings.iter().map(|&(i, _)| SETTINGS[i].key).collect();
        assert_eq!(keys, ["tex_lod_scale_buildings"]);
        // LarpCity's own options, its controls and its console are not this build's.
        assert_eq!(plan.ignored, ["settings.hud_scale", "controls.sensitivity", "menu.console"]);
        assert_eq!(plan.skipped.len(), 1, "the budget is machine-specific");
    }

    #[test]
    fn a_file_without_the_header_is_refused() {
        assert!(parse("[settings]\ngamma = 15\n").is_err());
        assert!(parse("[larp-settings]\nversion = 9\n").is_err());
    }

    #[test]
    fn paths_are_never_imported() {
        let plan = plan(&parse("[larp-settings]\nversion = 1\n[settings]\nlanguage = C:\\x\n").unwrap());
        assert!(plan.settings.is_empty());
        assert_eq!(plan.skipped.len(), 1);
    }
}
