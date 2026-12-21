# VIctoryLarp2077

larp is a compatibility layer that runs Xbox Series titles natively on Windows, from files you supply.
**VIctoryLarp2077** is a fork of [larp-amd](https://github.com/iceboerg00/larp-amd) 4.6, which keeps
larp-amd's steady frame pacing and adds the lighting fixes NVIDIA cards need. It also ports the stability
fixes of larp v1.2.5 and v1.2.6-rc.1, and has a DualSense-friendly settings menu in Darner's style.
Since the VODKA rebase its engine is [VODKA](https://github.com/skuza-oss/vodka)'s, now 0.9.0-rc.4 (pipeline warm-up,
deferred command lists, HDR, ray reconstruction, crowd and traffic density, built-in ultrawide), with this
fork's menu, pause-menu rows, PlayStation buttons and launcher support on top.

This repository contains no game files, code or assets. You supply your own. VIctoryLarp2077 is not
affiliated with or endorsed by any game developer or publisher.

**⬇ Download the latest release** from this repository's Releases page: one zip, ready to run.

## Quick start

1. Unpack the zip into a new, empty folder. Updating? Use a new folder too and copy your old `data\`
   folder into it (your saves and settings).
2. Open `launcher.cmd`.
3. On the **Start** tab: **Browse...** to the folder with your files, then press **Use the recommended
   settings for this PC**.
4. Press **Start game**.

The first start builds the shaders for your card once. That takes 10–30 minutes, and the panel at the top
counts it; nothing is frozen. Later starts take seconds.

**While running:** F10, or the **PS button** held for half a second, opens the settings menu, F9 shows the frame rate and memory use.
Alt+Enter switches between a window and borderless fullscreen, and the choice is kept for the next start.

| Your card | Console the launcher picks |
|---|---|
| 12 GB or more | Xbox Series X: the full picture |
| 8–10 GB | Xbox Series S: lower detail, textures one level down |

Laptops and PCs with a CPU's built-in graphics: in Windows Settings → System → Display → Graphics, set
`bin\victorylarp2077.exe` to High performance.

## VI Launcher or Americas Launcher

1. Add `https://github.com/DeV2047real/VIctoryLarp2077` as a build (VI Launcher: Add a build) or as a Custom
   Runner (Americas Launcher: then **Update Source**, **Build** and **Launch Game**). The mirror
   `https://git.gtahub.st/DeV2047/VIctoryLarp2077` works the same.
2. The first start downloads the newest release's zip from GitHub (about 120 MB; the mirror if GitHub cannot be reached),
   checks it against the SHA-256 in its release notes and unpacks it into `%LOCALAPPDATA%\larp`. Your saves,
   settings and shader cache live there too (`data\`, `cache\`), not in the launcher's Pipeline Cache folder.
   Coming from another larp folder? Copy its `data\` and `cache\` into `%LOCALAPPDATA%\larp` first.

The build also makes `victory.exe`, which the launcher starts with `play`. It puts the fresh build into
`%LOCALAPPDATA%\larp\bin` and starts the game through that folder's `launch.ps1`, so `options.ini` and the
F10 menu work as always. The launcher's Series S choice is used; its other options are ignored (set them
in `options.ini`, `launcher.cmd` or F10). `LARP_HOME` names another package folder.

## What is different from larp-amd

| | |
|---|---|
| **NVIDIA lighting** | No more blocky "mosaic" in the sun's shadows, dark faces or jumping window reflections on later starts: the samplers are made in a fixed order and the pipeline cache is named by them. |
| **Settings menu** | Darner's look (dark purple panel, pink-to-cyan accent, smooth text with shadows) that scales with your screen. Long values no longer run into the next column. |
| **DualSense** | PS button held for half a second opens and closes the menu (as F10); a tap is left to mods. The touchpad press opens the map. A tap of Create switches the first-person view (as F7). Create + Options still opens the menu. |
| **Exit game** | Last line of the F10 Display tab: press A/Enter twice to close the game. The shaders are kept. |
| **Window icon** | The game window and its taskbar button show `xbs_logo_480.ico` from your game folder, if you put one there (`LARP_WINDOW_ICON` names another). A build on your PC also builds it in as the program's own icon (`LARP_ICON` names another, `LARP_NO_ICON=1` skips it). |
| **Start splash** | Off unless `LARP_SPLASH=1`: the game's own `xbs_splash.png` from your game folder covers the screen while the game starts, then fades out. |
| **Mods and the PS button** | A tap of PS is the mods': Meritline's achievements open on it (Meritline 1.4 reads the PS button itself). Holding PS for half a second opens the settings menu instead, and the menu, F9 or Options close the achievements list. Mod overlays are drawn sharp at any display scale. |
| **No screen sleep** | The display and PC stay on while the game runs, as with a video player (pad input alone did not count as activity). |
| **Fullscreen remembered** | Alt+Enter is saved to the Borderless fullscreen setting, so the game opens the way you left it. |
| **Stability** | 24 fixes from larp v1.2.5 / v1.2.6-rc.1 (GPU queue fences, readbacks, sparse memory, barriers, audio, loader). |

## The launcher

| Tab | What is there |
|---|---|
| Start | Folder with your files, recommended settings for your PC, console, language |
| Graphics | Resolution (ultrawide included), display, frame-rate cap, upscaler, frame generation, low latency, detail |
| Controls | Mouse and keyboard, button prompts (key caps, PlayStation, Xbox), your keys |
| Problems | One fix per symptom, expert settings apart, one button back to the defaults |

Every setting says what it does under it. Options that do nothing on your card are hidden.

**Frame generation:** off by default. "Use the recommended settings" picks DLSS 2x on RTX 40/50, Intel
XeSS 2x on other cards with 12 GB or more (RTX 20/30 have no DLSS frame generation), and none below that.
XeSS's first start downloads Intel's XeSS SDK once (77 MB) into `bin\xess`.

## The settings menu (F10 / PS)

| Pad | Keyboard | What it does |
|---|---|---|
| PS (or Create + Options) | F10 | Open / close |
| D-pad, left stick | Arrows | Move |
| L1 / R1 | Page Up / Page Down, Tab, Q / E | Tab |
| Square (X on Xbox) | Space | New look: this row back to its default |
| Triangle (Y on Xbox) | F | New look: every row of the tab back to its default (asks first) |
| Hold Create (PlayStation) | PrtScn | Screenshot (any time, menu open or not) |
| Cross | Enter | Change |
| Circle | Esc | Back / close |

The settings are on tabs, as Americas Launcher lays out the CNF runner's: Display, Controls, Upscaling,
Frames, then the untested ones: Quality, Shadows, Textures, Water (and volumetrics).

**Menu style, export and import** (Display tab, Menu): *Menu style* switches between VODKA 0.9.0's F10 menu (classic)
and the new full-screen look ported from LarpCity v1.3.0 (see-through background and text size set beside it).
*Export settings* writes every F10 setting to `larp-settings-export.ini` beside `settings.ini` and shows it in
Explorer; *Import settings* reads such a file, from this build or from LarpCity (its texture options are read
by this build's names; its own extras are skipped). Folders, paths and memory budgets are never in it.

**Screenshots:** PrtScn, or holding Create on a DualSense, saves the game's picture at full size to
Pictures\Screenshots\VIctoryLarp2077 and copies it to the clipboard; a note at the top says where. The F10 menu and the
runner's own panels are not in it. Windows' own PrtScn (Snipping Tool) may still open as well.
The new look is the default (solid background; Display > Menu changes the style and see-through). Its buttons
follow the pad last used: PlayStation shapes and L1 / R1 for a DualSense or DualShock 4, Xbox letters for others,
keys for the keyboard; Controls > Button prompts fixes them to PlayStation or Xbox instead.

**Tip:** where a row shows `title (...)` or `default (...)`, picking the value itself (for example `high`
instead of `default (high)`) makes sure it is applied.

## Your Spotify on the radio wheel (the Bluetooth station)

The source of [GTA VI Spotify Radio](https://github.com/c4k3ss/GTA-VI-Spotify-Radio) 0.3.2-rc.1 (MIT, by c4k3ss)
is in `third_party/vi_radio`: a station on the game's radio wheel, here called **Bluetooth**, that plays what the
Spotify app on this PC plays, through the game's own audio. Build and install it once (it needs the Spotify desktop app; game build 1.0.2.1):

```powershell
.\tools\build-spotify-radio.ps1
```

It goes to `%LOCALAPPDATA%\larp\mods\vi_radio.asi`, which the runner loads at every start (VI Launcher too).
The release zip carries a built copy in its `mods` folder, so a downloaded release has the station without building
it; that copy reads its settings from `%LOCALAPPDATA%\larp\mods\vi_radio.toml` when none are beside it.
This copy is built without the mod's self-update: it never downloads or replaces itself. Delete the file to
remove the station; `LARP_NO_MODS=1` turns all mods off.

It plays 4 dB louder than the game's own stations. `louder_db = 6` in a text file `vi_radio.toml` beside it sets
another value (0 to 12; 0 is as loud as the game's).

With the radio wheel open (hold d-pad left), **B** and **X** skip to the next and previous song of this station, and
**Y** and **A** turn the radio up and down, on every station (up / down arrow on the keyboard).

### Your music folders as On Demand shows

The same mod adds your own music folders to the radio's **ON DEMAND** row, after the game's shows. Each folder
is a show and each song in it an episode: the game's own Play, View Episodes, scrubbing (L2/R2) and next episode
work with them, and On Demand opens on the show you picked last (or on the one playing). Add one line per folder
to `%LOCALAPPDATA%\larp\mods\vi_radio.toml` (a text file; make it if it is not there) and start the game again:

```
od_playlist = C:\Users\You\Music\WayBack Radio
od_playlist = C:\Users\You\Music\Blade Runner Blues
```

* The show's name is the folder's name; its picture is the folder's first `.jpg`, `.jpeg` or `.png` (square
  pictures look best).
* Songs, in file-name order, titled by their file names: `.mp3` (tested); `.wav`, `.flac`, `.m4a`, `.wma` and
  `.ogg` go through Windows' own decoders and play where Windows has one.
* A folder of more than 52 songs becomes "*name* Vol. 1", "Vol. 2", ... of about the same size: the game's
  episode list crashed with 113 songs in one show.
* The shows appear about a minute after the game has loaded (the mod waits for the radio to be ready).

## Something goes wrong?

| Symptom | What to do |
|---|---|
| Blocky shadows or skin on an NVIDIA card | Keep `game_taa = auto` in `options.ini` (the default here). |
| PS button opens Steam instead of the menu | Steam takes the PS button first: turn off PlayStation controller support for this game in Steam, or use Create + Options. |
| Crash right after the shaders, or later: exit -2005270523 (the graphics card lost) | Keep Problems → GPU crash data on: larp learns from the crash and the next start avoids it. On NVIDIA, also Problems → NVIDIA shader heap → Raise to 2048 MB (one Windows prompt, once), or start the game once as Administrator (it sets it itself). Still happening? Send the logs. |
| Props or pictures flicker black indoors (NVIDIA) | Graphics → Low latency → NVIDIA Reflex, not Reflex + Boost (F10: NVIDIA Reflex → on) |
| Short stutters while driving | Problems → Pipeline wait → 8 ms |
| FSR frame generation stutters | Problems → Frame generation pacing → AMD swap chain (larp paces it by default) |
| Low fps with XeSS frame generation on an 8–10 GB card | Graphics → Frame generation → Off |
| "memory allocation of ... bytes failed" | Set Windows' page file to "System managed" (larp needs about 11 GB) |
| RX 5000, Vega or GTX 10 cards | Not supported: mesh shaders are needed (RX 6000 / RTX 2000 or newer) |

**Reporting a bug:** in the launcher press "Zip logs for a report" (your Windows user name is taken out)
and attach the zip to an issue, with your card, driver version, CPU, RAM and the console you play as.

⚠️ **Never run commands or scripts posted in issue comments**, especially lines with `iex`, `irm` or
`powershell`. Real fixes come in a release.

## Building from source

Windows 10/11 x64, Rust (`rust-toolchain.toml` picks the version), Visual Studio 2022 C++ build tools and
the Windows SDK (`dxc.exe`).

```
cargo build --release -p larp
```

Copy `target\release\victorylarp2077.exe` into the `bin\` folder of a release package. Every `LARP_*` switch is listed
in `docs/environment-variables.md`.

## Credits and license

- [larp](https://github.com/larpcity/larp) and the [gamingwithhomie/larp](https://github.com/gamingwithhomie/larp)
  fork, with their contributors; the fixes ported from larp v1.2.4, v1.2.5 and v1.2.6-rc.1 keep their
  authors in the history. The F10 menu's new look, export and import are ported from LarpCity v1.3.0; the
  save recovery, DLL-loading and memory-mapping fixes from Valhalla Build 1.0 (bulacha2); the descriptor-table
  and vertex-range fixes from LarpCity v1.3.0.
- [larp-amd](https://github.com/iceboerg00/larp-amd) by iceboerg00 and contributors, the base of this fork.
- VIctory by Marvisak and contributors, the base of larp.
- [Darner](https://github.com/tyr0nsur/Darner) (the settings menu's theme, DualSense, button prompts, mouse camera) and MrEikka/jaxe
  (RX 6000 fixes).
- [VODKA](https://github.com/skuza-oss/vodka) 0.5.5 (GPL-3.0-or-later) by skuza-oss and contributors: the
  engine this fork now builds on (its renderer, pipeline warm-up, fence wait, side-by-side archive reads,
  input, display modes and settings).
- [MiniXS](https://github.com/Androtim/MiniXS) 2.1.1 by Androtim and contributors: the side-by-side archive reads
  (from upstream larp #3951) and the title fence wait by address, in this fork before the VODKA rebase.
- [GTA VI Spotify Radio](https://github.com/c4k3ss/GTA-VI-Spotify-Radio) 0.3.2-rc.1 (MIT) by c4k3ss: the Spotify
  station in `third_party/vi_radio` (its LICENSE is beside it).
- [VISE](https://github.com/letilav0/VISE) 0.3.2 (MIT) by letilav0, 5TXdYWK and contributors: the pause menu's
  layout, widget and text-label addresses behind the Runner Options and Exit Game rows.
- Neon Weapon Wheel 1.1.0 (MIT) by its contributors: the weapon wheel's ring, cards and colours (its licence is in
  `crates/larp-hle/src/wheelshapes.rs`).

Licensed under GPL-3.0-or-later. See [LICENSE](LICENSE).
