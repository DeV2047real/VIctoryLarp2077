# Changelog

Changes of VIctoryLarp2077 and of larp-amd (`iceboerg00/larp-amd`) on top of [gamingwithhomie/larp](https://github.com/gamingwithhomie/larp).
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Since VIctoryLarp2077 1.0 this file continues as the fork's changelog; earlier entries are larp-amd's.

## [Unreleased]

* **A logging probe for the phone grid and interaction prompts.** It changes nothing: it writes `probe:` lines to the
  play log. They show the UI list calls of the home grid's rebuild (four phone openings) and the interaction
  definitions the game registers, to find the grid's list and a square-button prompt for Refuel. `LARP_PROBE=0`
  turns it off.

* **VISE Luau scripts run (Glock 17).** The runner hosts the `.luau` scripts of a mod's `scripts\` folder as VISE
  1.2.1 does: its `vise` table (natives by name with VISE's signatures, hashes, storage, events, ticks), `require` of
  the folder's `lib\` and VISE's `menu_bridge` (MIT, letilav0, in `third-party/vise-1.2.1`). A script's menu pages
  show in a new **Mods** tab of the F10 settings menu. Two VISE natives are new: `VISE::_GIVE_ITEM_TO_PED` and
  `VISE::_TEXT_SET`. A plugin's events reach the scripts. `LARP_LUAU=0` turns the host off.
* **Plugins that link ViceHook.dll load (VIewpoint).** Where a mod imports ViceHook.dll and none is installed, the
  runner writes a small ViceHook.dll whose exports jump into the runner (`%LOCALAPPDATA%\larp\vicehook`) and loads it
  first. It runs `scriptRegister` scripts as fibers in the script tick and has natives by hash, key and pad-button
  events, `getPadState`, the overlay, notifications and the title's base. Raycasts, the camera view mode and input
  blocking are not there yet: a plugin sees them missing, as under an older ViceHook.

* **The phone's dock is Safari, the mod's app, then Spotify.** A VISE plugin's phone app now sits in the middle.

* **Meritline's achievements list takes the pad again.** The runner's watch on Meritline's own pad reads called
  kernel32 through the runner's imports, which Meritline's input lock hooks: with its list open, Meritline's own
  reads were blanked too, so the list could neither be moved in nor closed. They now call the functions Meritline's
  own imports held. Refuel's nozzle: `VISE::_CREATE_OBJECT` (after VISE 1.2.1, MIT, letilav0) is answered with the
  object spawn. The play log says once what each of VISE's own natives answered a plugin, and each native hash a
  plugin calls that the runner does not know, and which labels say "contact" (where the phone's Contacts comes from).

* **RealDeath's ambulance, crew and helicopter appear.** The runner answers VISE's tracked spawns
  (`VISE::_CREATE_PED_TRACKED`, `_CREATE_VEHICLE_TRACKED`, `_CREATE_OBJECT_TRACKED`, `_CREATE_RESULT`,
  `_CREATE_RELEASE`) and entity pool snapshots (`VISE::_POOL_SNAPSHOT`, `_POOL_SNAPSHOT_AT`), after VISE 1.2.1
  (MIT, letilav0), which plugins had been refused. A spawn is the title's own async create native, called with the
  running script program's task token and its task pinned in the script's collector until it ends; every title
  address it uses is checked by its bytes first, and if one does not match these natives are refused. As in VISE,
  the script tick now prefers the script thread whose program has the ped, object and vehicle task types.
* **A VISE plugin's phone app runs in the runner, in the phone's dock.** The runner now answers what such a plugin
  asks of VISE's core (`vise_core.dll`: its exports and its game UI table, VISE 1.2.1), so a phone app plugin such
  as Leonida Exchange runs without VISE. Its app is a third icon in the dock, drawn from a `larp-dock-icon.txt` in the
  mods folder (one shape a line: the title's colour, an alpha, a path in a 128 box) and named as the plugin registers
  it; the dock has only Safari and Spotify without that file. Its screen shows the frames the plugin draws for the
  phone in the player's hand (the phone, its render target and the sprites drawn into it are answered by the
  runner). The pad is the plugin's while it holds the screen; Back goes to the title once it lets the screen go.
  Script save data (`save_data_get` / `set`) goes in the story saves, written with each save and read at each load.
  The host table is ABI 1.11, takes event subscriptions, and calls any of the title's natives in VISE 1.2.1's map
  (6,829, before 106).
* **ViceHook's drawing for VISE plugins.** A plugin that asks for `ViceHook.dll` (`GetModuleHandleW`, then
  `GetProcAddress`) gets the runner's `drawRect`, `drawText` and `getTextWidth` when no ViceHook is loaded, after VISE
  1.2.1's ViceHook layer (MIT, letilav0): what it draws in a script tick is drawn over the game, under the runner's
  panels, so Refuel's fuel gauge shows. ViceHook's bone rotations are not there.
* **Homestead runs again, and Meritline's list closes with the PS button.** ViceHook's drawing goes to VISE plugins
  only: Homestead, which found a `ViceHook.dll` without its `scriptRegister`, had stopped, so a held PS button was
  the title's View (its map). While Meritline's list is open it reads the PS button as it is: its lock hides the
  pad from the runner, so the tap it was shown never came, the list stayed open and the game had no pad.
* **Meritline sees the PS button only as a tap.** Meritline reads the DualSense itself, so the reports it reads
  (its `ReadFile`, `ReadFileEx` and `GetOverlappedResult` on the pad's HID device) show the PS button up while it is
  down and down for a moment once a tap of it is let go: a tap opens the achievements, a hold is Homestead's wheel
  alone. Bluetooth reports get their CRC put right.
* **Prompts of the game UI table.** `prompt_show`, `prompt_show_for`, `prompt_pressed`, `prompt_hide` and
  `prompt_shown` make the title's prompt-manager prompts as VISE 1.2.1 does (its `game_ui.cpp`), so RealDeath's
  prompts show.
* **The phone's Contacts app is named Phone.** Where the title's text lookup gives the words "Contacts", it gives
  "Phone".
* **The play log names each title native a VISE plugin calls**, once, and an unknown native once, not each frame.
* **VISE's own natives for RealDeath and Refuel.** A VISE plugin can now call `VISE::_SHOW_OBJECTIVE`,
  `_CLEAR_OBJECTIVE`, `_SET_INTERACTION_PROMPT_TEXT`, `_REQUEST_MODEL_OUTFIT` and `_IS_MISSION_ACTIVE`, answered
  as VISE 1.2.1 answers them (MIT, letilav0): the title's functions they call are found by the bytes of VISE's
  1.0.2.1 profile, each step checked as VISE checks it, and called only in a tick on the title's script thread.
  The play log says which were found. `VISE::_CREATE_OBJECT` is not answered yet: VISE makes it safe with the
  script's task tokens and task pinning, which the runner does not have.
* **Homestead's quick wheel opens on the PS button held.** Holding PS for a moment is Homestead's View, in its
  XInput and in the title's pad alike (Homestead reads both, and its wheel shut at once when they differed), so
  the wheel opens as View held does on an Xbox pad. With Homestead and a PlayStation pad, the touchpad press is a
  tap of View for the title however long it is held: the map, never the wheel. The hold is also Homestead's key
  (H, through its `GetAsyncKeyState`), and a Meritline list that opens as the hold is let go is closed. The play
  log says when the hold starts and ends, and whether Homestead asks for its pad and its key. Holding PS no longer
  opens the settings menu, which has the pause menu's row (and F10, Create + Options). The hold still closes
  Meritline's achievements list a tap opened, without closing Homestead's wheel.
* **Homestead as its author ships it, without the pause menu row.** Homestead (0.5.3 on) opens from its own key or
  the touchpad hold, in play. The pause menu's Homestead row is gone, and with it everything the runner did for
  Homestead in the pause menu: the "not paused" answers to its calls, rc25's page and 0.4.0's rc25 look, the tab
  remap and Back handling of rc25's page, the wait for Homestead's pause hook and the draw recorder. What stays: its
  wheel takes the DualSense's sticks (the XInput bridge now gives a mod the host pad's sticks), its pages are drawn
  over a solid backdrop without the fade in, no mouse arrow while the pad is in use, and the DualSense icons in its
  prompts.
* **Numbered stream files no longer hide the asset they replace.** A file named `0x` plus 16 hex digits stands for
  the asset of that number. It was registered in that asset's place while the archives mounted, which registered
  it under its own name, so the stock asset went missing: with Real Brands' Nike shoes, people walked without
  feet. Like VISE, such a file is now only swapped in after mounting.
* **Replaced far models keep their textures, and Luau.** A mod's model dictionaries and fragments (`.zdd`,
  `.zft`: Real Florida Overhaul's far `slod` models and its signs) now keep the stock file's texture links, as single
  models (`.zdr`) did: the loose file the mount registers in their place has none, so the title never asked for their
  textures and drew them white until the near model came in (VISE's vise-vfs keeps them for drawables only). A file
  swapped in late keeps them too. Luau 0.748 (Roblox, MIT; the commit VISE pins, its tarball's SHA-256 checked) is in
  `third-party/luau-0.748`, built by the new `larp-luau` crate (compiler and VM), for running mods' Luau scripts such
  as Florida's The Big W; nothing runs scripts with it yet.

* **Mod models, added textures and the phone's square focus.** A mod's `mods\stream` folder (Real Florida
  Overhaul's 3D models: `.zdr`, `.zdd`, `.zft`, `.ztyp`) is streamed the way VISE's vise-vfs does it, without VISE:
  the title's streaming registration (1.0.2.1, its bytes checked) takes the loose file in place of the archive's entry
  of the same type and name, a model only with the stock one's hash and resource version and keeping its texture
  dependencies; on the script tick an asset not yet loaded is swapped, a new one is registered, and an added `.ztyp`
  gets its archetypes requested. Files in an `addon` folder are added at the first archive mount. Animations, maps
  and bounds are not taken. `.dgtex` files that add a texture are now served too: the pool's index gets the new key
  after its last one, and on the script tick the game's texture sets keep their base mips loaded. The phone's
  selected app is outlined by a rounded square, as the Florida app icons are, instead of a circle. Not yet: Florida's
  map icons and logo pins, The Big W. `LARP_MOD_STREAM=0` turns the stream folder off.
* **Real Florida Overhaul and VISE plugins without VISE.** The runner now hooks the title's script interpreter
  (1.0.2.1, its bytes checked) for a once-a-frame tick on the script thread, with native calls by hash. A VISE `.asi`
  in the mods folder that exports `vise_plugin_init` (the volumetric drift smoke, `fumee_drift.asi`) gets a VISE host
  with logging, the tick, natives and the game image; anything else it asks for is answered "not supported". Real
  Florida Overhaul installed as `mods\real-florida\` (its `scripts\` and `mods\textures\`) gets its place, street,
  store, brand and phone app names in the game's language, with its `user_*.luau` settings. Its texture changes
  (`.dgtex`, also `mods\textures\`) are served by the runner's own DirectStorage: each changed pool is read in a new
  layout whose texture data comes from the mod's files as the game asks (no copy in memory), and the pool's head
  from a small file in `cache\mod-textures`.
  `LARP_REAL_FLORIDA=0` and `LARP_MOD_TEXTURES=0` turn them off.
* **Homestead 0.4.0 with rc25's look.** With Homestead 0.4.0 installed, its menu is drawn the way rc25 drew its page:
  the HOMESTEAD header with Listings, My homes, Garages, Vehicles and Settings, the listing cards, a home's page over
  its picture, the settings sections and rows with their pills, arrows and key boxes, Back and the key hints. 0.4.0
  still does everything behind it. An empty file `larp-homestead-040-look` in the mods folder keeps 0.4.0's own look.
* **rc25's pad over Homestead 0.4.0.** The header shows Homestead's logo (`larp-homestead-logo.png` in the mods
  folder) between the L1 and R1 icons. L1 and R1 go left and right along all five tabs, round from Settings to
  Listings. On the listing cards the D-pad goes along the row in order, up moves to the sort button (A sorts) and down
  comes back. L2 and R2 change the section in Settings. The quick wheel is 0.4.0's own: hold both sticks and push the
  left one toward a choice.
* **Homestead's drawing recorded on request.** With an empty file `larp-record-draws` in the mods folder, every
  GDI+ call Homestead makes into its pictures is written to `mods\larp-draws\<run>\NNNN.txt`, with the finished
  picture as `NNNN.png`, each different picture once (at most 600 a run). For rebuilding one version's page in
  another's look.
* **Pause rows: the title's dark grey, its sound and rumble.** The icons of the added rows are the title's dark text
  colour on the picked row (COLOR_TEXT_DARK_EMPHASIS_HIGH, as its own rows' #20202C), not black. A press on Options,
  Exit Game or Achievements now also reaches the game, which plays its select sound and the pad's rumble as for its
  own rows (the rows have no link, so it goes nowhere else).
* **Homestead's tabs on L1 and R1.** On Homestead's page R1 is the next tab and L1 the previous; R2 no longer
  switches tabs, and L1 / R1 no longer page lists or Settings' sections. Opened from the pad, the page shows the pad's
  prompts at once (the runner gives it a page on and back, which changes nothing, as its first pad input).
* **Homestead's row is always in the pause menu.** Homestead puts it there only if it hooks the pause menu before
  the runner does; on a slow start the runner was first and the row was missing. The runner now waits for Homestead
  (at most 8 s), then hooks in front of it.
* **Car headlight shadows without rings.** The title's 16-bit depth is drawn as 24-bit depth here, and its depth
  bias is now scaled to match (256 host steps a step), which removes the concentric rings in headlight shadows. From
  larp-more-better 0.8.1 (Beer's D16_S8 depth-bias scaling); `LARP_D16_BIAS=0` turns it off. Those shadow
  pipelines are made again once.
* **No start-up crash with mods (stack overflow, 0xc00000fd).** A mod's import hooked twice kept the hook as the
  real function, which then called itself (the radio mod asks for the window in front every 10 ms).
* **DualSense icons in Homestead's prompts.** With a PlayStation pad used last, the runner draws the button icons
  from `larp-prompts` beside `homestead.dll` (Cross.png, Circle.png, ...) where Homestead writes A, B, X, LB / RB or
  D-pad, in the text's colour; without them the text stays. While Homestead's page is up, Circle takes it back to the
  pause menu without the game closing the pause menu too, and R2 switches its tabs (as Square does).
* **L2 and R2 reach the mods with a DualSense.** The XInput the mods see had the triggers at rest: the radio's volume
  and Meritline's tabs now get them.
* **Homestead's row gets a house icon.** The icons of the added rows stay black on the picked row.
* **Homestead opens again from its pause row.** It opens its page only while the game's window is in front, and after
  its page first closed another of the runner's windows was: a window of the runner's own in front now counts as the
  game's for it.
* **The radio triggers leave ON DEMAND alone**: with the radio on ON DEMAND, L2 and R2 seek in the episode as the
  game has them, and turn no volume.
* **Achievements row in the pause menu**, above Settings, with a trophy icon, while Meritline's merged
  build (`Achievements.dll` exporting `meritline_open_hub`) is loaded: pressing it opens Meritline's full page.
* **Homestead works with a DualSense.** A mod that links XInput itself now sees the host's pad too, as mods that
  look XInput up already did; Homestead then shows its controller prompts and takes the D-pad, A, B and X.
* **The weapon wheel has no white frame around the picked slot** (it came out square around the ring's slices).
* **The radio triggers stop at 10 %** (L2 is also the brake), and the mod's own stations follow the volume against the
  value the station started with, as the game takes the volume when a station starts.
* **The runner's pause rows, phone apps and weapon wheel work beside Homestead.** Homestead hooks the same pause
  menu function first; the runner gave up all of its pause hooks then. Its hook now goes before another mod's. The
  runner's rows come after the rows other mods put below Settings (Settings, Homestead, Runner Options, Exit).
* **The radio volume is heard on the mod's own stations.** The game does not take the volume the triggers set while it
  runs; Spotify, On Demand and local files now follow it (against the settings value).
* **A new look for the weapon wheel**: a ring of rounded slices, with a neon pink edge on the picked one and soft marks for
  the weapon in hand, rare and personal ones; the trunk's wheel too. Controls, tabs and counts are the game's own, and no
  game file is changed. `LARP_WEAPON_WHEEL=cards` keeps the game's cards in the same colours, `0` its own look. From Neon
  Weapon Wheel 1.1.0 (MIT), without VISE.
* **Release builds no longer carry the folder names of the PC they were built on.** `tools/build-for-release.ps1`
  builds the runner and the radio mod without them and checks both files.
* **The pause menu's map zooms out about twice as far**, flat and tilted (the values of Wider Pause Map by Detrix, put
  in as the map opens: no copy of the game's archive). `LARP_WIDE_MAP=0` turns it off.
* **A district's logo shows each time you enter it**, not only the first time (after the idea of Show Me The Logos);
  not again within a minute of its last one. `LARP_DISTRICT_LOGOS=0` turns it off.
* **Radio volume from the radio wheel**: with the wheel open, R2 and L2 (up and down arrow) turn the radio up and down on
  every station, and the wheel shows the volume for a moment. `volume_buttons = false` in `vi_radio.toml` turns it off.
* **Holding PS closes the list of Meritline 1.7 too.** It words the opening and closing of its list differently in its
  log, so the runner took the list for closed and left it open under Runner Options.
* **VODKA 0.9.0-rc.4** (skuza-oss/vodka; a release candidate, not VODKA's final 0.9.0), with everything since 0.7.6:
  * **Smooth frame pacing** (F10, on by default): even gaps between frames when the game runs below the frame limit.
    With it a high-resolution frame timer, triple buffering and Reflex fixes.
  * **Fewer hitches when driving**: one texture that is not ready no longer holds the others back, and used graphics
    memory is let go of outside the drawing's own locks.
  * **Picture fixes**: flickering clothes on NVIDIA, shimmering fabric and bridges, bright specks in headlights on
    roads, flashing windows at night, grey flashes of hair, shine and local shadows, and Ray Reconstruction at cuts.
  * **New settings**: a less yellow picture, stick sensitivity and curves, DLSS 5's live controls, the performance
    overlay's key, corner and opacity. **Rain Fix is on by default** (free roam only).
  * Photo mode's pictures are tone mapped when HDR is on.
* **Kept from this build**: the painted Runner Options menu (the new settings are in it), Reflex 2 Frame Warp
  build 21 with its draw ahead, 5x and 6x frame generation, screenshots, the phone's browser, live pictures,
  adaptive triggers and the PS button. VODKA 0.9.0 pauses Frame Warp where the game draws its HUD into
  the picture (it does at 4K); this build does not, unless `LARP_FRAME_WARP_HUD_GUARD=1` is set.
* **Menu style: classic is now VODKA 0.9.0's new F10 menu**, with this build's rows (menu style, export, import,
  exit) at the end of its Advanced tab.
* **The painted menu's see-through setting shows the game behind it.**
* **A build brings its own replacement shaders.** A launcher's build used those of the release unpacked in
  `%LOCALAPPDATA%\larp`, which can be older than the build (0.9.0 refuses to start with 0.7.6's). It now uses the
  ones built with it, and `play` puts them into the package with the program.
* **First start after this update**: NVIDIA cards rebuild 10,872 graphics programs once.
* **Loading a save no longer crashes with the radio mod.** The Bluetooth station's wheel icon was our texture put in
  The Vault's picture slot; when the game unloaded that picture (loading a save does) it freed what was in the slot,
  ours and our pixels, and the mod went on using the freed texture: crashes in the texture streaming afterwards, in
  different places each time. The wheel icon now works as the On Demand logos do: the
  game's own texture stays in the slot and only the descriptor of its view shows our picture, so there is nothing of
  ours for the game to free.
* **An older save no longer stops the game while it loads.** Loading one, the game set a texture's smallest level
  before the texture's view was made, and read through the missing view (in its own code, or in the runner's view
  rewrite it passes on to). Such a call is now left for the view, and said once in the log.
* **A tap of the PS button is the achievements' again; hold it to open Runner Options.** Meritline 1.4 reads the PS
  button from the pad itself, so a tap opened its list and the settings menu together, and the menu closed the list.
  The settings menu now opens and closes when PS is held for half a second (and closes a list the tap opened); a tap
  is left to the mods. The runner no longer gives mods a Guide press of its own on a DualSense, which with Meritline's
  own reading would have been the same press twice. F10, Options in the pause menu and Create + Options still open
  the menu.

## [1.4-vodka] - 2026-12-16

* **VODKA 0.7.6** (skuza-oss/vodka): the fast-driving texture-streaming and freeze fixes, an async logger,
  batched uploads, queries and GPU detiling, descriptor and VRAM hardening (DLSS Ray Reconstruction on 8 GB cards),
  NVIDIA shader-cache warm-up, split-lighting fixes, audio threads on fast cores, Perf Alerts (F11) and the HDR
  picture settings (peak brightness, black level, brightness, HUD brightness). Kept from this build: Reflex 2
  Frame Warp build 21, the F10 menu's new look (the new options show in it), and the one wait for world geometry
  that keeps cars from turning black. VODKA says 0.7.6 keeps shader caches from 0.7.2 on.
* **Your music folders as On Demand shows.** The radio mod adds each folder named on an `od_playlist = <folder>` line
  of `%LOCALAPPDATA%\larp\mods\vi_radio.toml` to the radio's ON DEMAND row, after the game's shows: the folder's name
  is the show's, its first picture the show's logo, each song an episode. The game's own Play, View Episodes,
  scrubbing (L2/R2), next episode and time bar work with them, and On Demand opens on the show picked last, or on
  the one playing. Folders of more than 52 songs become volumes ("Vol. 1", "Vol. 2", ...): the game's episode list
  crashed with 113 songs in one show.
* **The release zip carries the radio mod** (`mods\vi_radio.asi`, built without self-update). That copy reads its
  settings from `%LOCALAPPDATA%\larp\mods\vi_radio.toml` when none are beside it.
* **First start picks this runner's own release.** The main and VODKA-based runners are published in one
  repository; a first start downloads the newest release of its own kind (tags ending in `-vodka` for the
  VODKA-based one), never the other's.
* **`LARP_PAD_EFFECTS_LOG=1` logs each change of a DualSense trigger's effect**, as the xmem runner's
  `VICTORY_PAD_EFFECTS_LOG` does (it logged only the R2 notch before).
* **The Spotify icon is drawn after Spotify's own logo** (its three waves as they are, not hand-drawn ones).
* **Bluetooth station: steadier while driving.** Spotify runs above normal priority while the station plays (normal
  again when it stops), and the mod's capture of it runs above the game's busy threads. The mod's log now counts the
  times Windows says Spotify's own output came late ("Spotify's output: glitches"), to tell those from the game's.
* **A DualSense keeps its PlayStation prompts, and Create switches the view again.** With no `LARP_DUALSENSE` set (VI
  Launcher sets none), the pad is now read directly and alone while it is connected (`native`). A virtual Xbox copy
  of it (Steam Input, a pad bridge) put the Xbox prompts back at its presses and made Create the map's button.
  `LARP_DUALSENSE=auto` gives VODKA's old mixing back. An Xbox pad still works whenever no PlayStation pad is there.
* **Spotify on the game's phone**: an icon beside the Browser's opens Spotify's own page over the whole screen, with
  no browser bars. It uses the browser's program and sign-ins, so one sign-in does for both. It is a remote: pick the
  PC as the device in Spotify, and the Bluetooth station plays it. Y goes to the search; the rest of the pad is as in
  the browser. `LARP_PHONE_BROWSER=0` takes both icons away.
* **The phone's browser asks for the phone form of a tab's first page too** (it got the one for computers), and the
  keyboard comes up for fields a page shows only after the click, and stays when a page only changes its address.
* **The Spotify station is called Bluetooth**, with a picture of its own on the radio wheel: it plays what the
  Spotify app on this PC plays, as a car plays a phone's music. Build and install it again with
  `tools\build-spotify-radio.ps1`.
* **That station plays 4 dB louder** than the game's own. `louder_db` in `vi_radio.toml` (beside the mod) sets another
  value, 0 to 12. Peaks that would go over full scale are turned down in time instead of clipped.
* **A web browser on the game's phone**: a globe in a row of its own under the apps, reached with down, opens real
  web pages on the phone's screen: an address and search field and a bookmark star on top; back, forward, home,
  bookmarks and tabs at the foot; a keyboard picked key by key. Microsoft Edge (or Google Chrome), as installed,
  draws the pages with no window, on a profile of its own in `%LOCALAPPDATA%\larp\browser`, without the
  graphics card and below the game's priority; it starts when the browser is first opened. The picture is shown in
  place of a texture the phone already draws (`NOTIFICATION_HEADPHONES`), in memory only; no game file is written.
  Downloads are refused and only web addresses are opened. Pad: left stick pointer, right stick or cross scroll, A
  click, Y address, X reload, bumpers back and forward, B closes. Off with `LARP_PHONE_BROWSER=0`; the first page
  is `LARP_BROWSER_HOME`. Seen working in the game. (At first it stayed at "Opening Microsoft Edge", because VI Launcher ran as
  administrator, and Edge started with those rights starts itself again without them and drops its connection. It is
  now always started with the player's plain rights, and with the player's plain environment: the launcher's
  "run as administrator" setting otherwise reached Edge through the game in `__COMPAT_LAYER`. Should it still end at
  once, the next try writes what Edge says of it to the log.)
* **The pause menu no longer sticks after Runner Options closes.** The game got no input until every key and button
  was let go, and a media key left down by another program (Play/Pause, as seen) never was. The host's media, volume,
  browser and launch keys are no longer taken as input, and that wait ends after VODKA's 2 seconds whatever is held.
* **The phone's other apps no longer show over the open browser**, and there is one Back prompt (B or circle), not
  two.
* **Your own picture of the pad in the game's settings** (Control Scheme): with PlayStation prompts the game's Xbox
  controller is replaced by `pictures\dualsense.png` from `%LOCALAPPDATA%\larp` (or from the runner's folder, or
  the file `LARP_PAD_PICTURE` names). Any PNG with a clear ground does. It is written over the game's texture
  `CONTROLLER` as that is uploaded, in the texture's own format; no game file is touched, and no picture is shipped.
* **Black outlines in Runner Options**, as in the game's own settings: around the key badges beside the tabs, and
  around the words and buttons at the foot, which are now the size of the game's.
* **Options is now Runner Options**, in the pause menu and as the settings menu's title, in all seven languages.
* **Runner Options looks like the game's own settings**: their background fade and colours, framed tabs, the picked
  row fading out along a slant, row lines that thin out, and palm trees at the foot's right. The palms are drawn by
  the runner, not taken from the game.
* **The file log keeps every UI file** (`logs\files`): layouts and movies are now copied while the game loads too,
  each content once. The game's settings screen is read then, and was missing.
* **Reflex 2 Frame Warp, build 21** (tomk134/vodka-fw v0.7.3-fw21, from its source): each frame is drawn with the
  camera already turned ahead (`frame_warp_ahead`, 0.7), the warp turns up to `frame_warp_reach` degrees (1.9), a
  truekeys option, and frame generation up to 6x. All in F10 > Picture and on Runner Options' Frames tab. It needs
  NVIDIA's `nvngx_latewarp.dll` in `dlss\` or `streamline\`, which is not shipped here.
* **Rebased on VODKA 0.7.3** (from 0.5.5): its renderer, pipelines, Frame Warp, Neural Rendering, first-person
  FOV, panel scale, save files and input are VODKA's now. The runner's settings menu keeps its look and tabs, with
  VODKA's new options on them (Frame Warp, Neural Rendering and its scale, first-person FOV), and VODKA's handling of
  a closing press (each pad's B on its own, the title kept from the press that closed the menu for at most two
  seconds). VODKA's own audio-mix and spatial-audio fixes and its save files replace the copies this fork carried.
  Still not carried over: VODKA's mouse and keyboard page (key rebinding, sensitivity).
* **Blocks of old surface on cars, walls and pumps (the mosaic): the features that reorder the card's work are off
  by default.** In the blocks the colour is right and the surface detail is what was there before (the ground's on a
  petrol pump). VODKA's asynchronous compute, deferred lists, early sends and folded waits are what it has and
  `main`, which does not show the blocks on the same card, has not. Not yet confirmed in play, nor which of the four
  it is: `LARP_ASYNC_COMPUTE=1`, `LARP_DEFER_LISTS=1`, `LARP_SEND_AS_PREPARED=1` and `LARP_FOLD_BARRIERS=1` turn
  each back on. Waits the game states in a malformed way are widened again, as on `main`.
* **World geometry is not left out while its pipeline is made** (this did not cure the mosaic): geometry whose pipeline was not
  made yet was left out of the picture, and the request could wake a worker that may not make pipelines in play. It
  then waited with every worker idle ("0 now, 9 queued" on the F9 panel), for seconds, and the game lit what earlier
  frames had left there. Every worker is woken now, and a frame waits up to 100 ms, once, for new geometry
  (`LARP_PIPELINE_WAIT_MS`; VI Launcher's smoother shader loading makes it 8).
* **`nv-profile`** works as in the other builds (it was only there as `nvprofile`).
* **`nv-profile --mb 2048` says what is wrong**: where the NVIDIA shader heap is already set it says so and writes
  nothing (it failed with "NvAPI_DRS_SetSetting failed (-137)" without administrator rights even then). Where a
  write is needed and refused, it says to run it as administrator.
* **Icons of their own for Options and Exit Game** in the game's pause menu: a gear and a door, in place of
  copies of the Settings and Game icons. They are drawn by the game as vector shapes (its `UIPath`, which its
  weapon wheel uses), so they are sharp at any resolution and follow the row's colours.
* **No replacement shaders left over from another build**: the program runs every compiled replacement in
  `target\shader-replace`, and a build never took any out. After a build of another branch or version, its
  replacements ran beside this one's (21 of them after the VODKA test, tile classification and light gathering
  among them). The build now removes those whose source it does not have. The likely cause of a picture whose
  lower half stopped being lit and filled with pale bands.
* **DLSS, FSR, XeSS and SDL3 under VI Launcher 2.5.0**: the launcher now starts the built program with its own
  folders and without the package's `launch.ps1`, so the program found none of them (no upscaler, no frame
  generation, pads through XInput only). It now takes them from `%LOCALAPPDATA%\larp\bin` when its own folder has
  none, with `xess_fg` and `fg_proxy` from `options.ini`. The launcher's own settings stay in force.
* **The Spotify station plays**: the mod and the pause menu's rows hook the same function of the game (its text
  lookup). The mod gave up when it found ours, and never started its link to Spotify: silence, and the name of the
  game's song underneath. Its hook now goes in front of ours and both work.
* **No more starts that stop at a mod**: with two mods, about one start in ten stopped with no window. The runner
  took Windows' loader lock by hand while it loaded each mod, and a thread of an earlier mod loading a DLL of its
  own at that moment waited for it in turn. It no longer takes that lock: Windows tells it of the mod before the
  mod's code runs, and the controller bridge goes in there. Each mod's load is logged before it starts.
* **Orange performance panel**: the F9 panel and the panels at the top (pipelines being made, screenshots) have
  VODKA's Ember colours. What is over its limit is red. The settings menu keeps its own.
* **Spotify on the radio wheel**: GTA VI Spotify Radio 0.3.2-rc.1 (c4k3ss, MIT) in
  `third_party/vi_radio`, built by `tools/build-spotify-radio.ps1` into `%LOCALAPPDATA%\larp\mods`. Built
  with its self-update switched off at build time (feature `bundled`): it does not contact GitHub or
  replace itself.
* **Rebased on VODKA 0.5.5** (skuza-oss/vodka, GPL-3.0-or-later): the renderer, pipeline warm-up,
  deferred command lists, fence wait, archive reads, input and settings are VODKA's now, with this
  fork's own features carried over: the settings menu (new look, tabs, export and import, Exit game,
  language), the pause menu's Options and Exit Game rows, files.log, the PS and Create buttons, the
  mods' XInput bridge and MFG Unlocker, the trainer page, the splash, `play` and the launcher hand-off,
  zip-logs, the NVIDIA heap advisor, the audio-mix and spatial-audio fixes and the LarpCity 1.3.0
  draw-range fixes. VODKA's new options (display mode, HDR, ray reconstruction, sharpener, screen
  effects, draw scale, crowd and traffic density) are on the menu. Not carried over: the Darner mouse
  camera (VODKA's mouse look replaces it), the Exposure and Anti-Lag 2 options, VODKA's own menu page for mouse and keyboard (key
  rebinding, sensitivity, sprint and driving modes), and the menu's
  see-through background (the new look is drawn solid). The programs keep their names
  (`victorylarp2077.exe`, `victory.exe`). The version before the rebase is the `pre-vodka` tag.
* **Options and Exit Game in the game's pause menu**: two rows after Settings. Options opens the
  Larp settings menu over the paused game; closing it goes back to the pause menu. Exit Game closes
  the game at once, writing the shader cache first (as the settings menu's Exit game does).
  The pause menu is a layout file the game unpacks and opens from memory (`SCRN_PauseMenu`, in the
  game's binary layout format, read and written back byte for byte); when the game opens it, it is
  given a copy with two more rows, copies of the Settings row with our labels and icons and without
  its link to the Settings screen. Their text and their A press are ours (addresses from VISE 0.3.2
  for 1.0.2.1, each checked before a hook goes in). A pause menu not as expected is left as it was.
  Game build 1.0.2.1 only.
* **logs\\files.log**: every file the game opens by name, once each, with the time and whether
  the game was paused or on a menu then (the game's `fiDevice::GetDevice`, address from VISE 0.3.2).
  The unnamed in-memory files the game opens while paused or on a menu are also copied to
  `logs\\files\\` (up to 256 MB a run; the folder is emptied at each start). In the build's data
  folder (`LARP_DATA_DIR`, which VI Launcher sets per build), else `%LOCALAPPDATA%\\larp\\logs`.

* **The settings menu's new look pauses the game**: opened during play (not on a pause menu, the map
  or a loading screen), it holds the game's own pause button for 150 ms (Options on the pad, Esc
  without one), so the game is paused under it and its pause menu is up when the settings menu
  closes. Closing does not unpause. The classic panel leaves the game running, as before. Only for
  the game build the runner reads the pause state of.
* **Upscaler mode "ultra quality"**: renders each side at 0.75 of the output's, between native and
  quality: 1920x1088 at 2560x1440 (the title's render size is on a 16-pixel grid, so not 1080),
  2880x1616 at 3840x2160. Sharper than quality for about a third more pixels drawn; DLSS is given its
  quality setting for it, as many DLSS versions refuse their own ultra quality. Named in the menu and
  the performance panel in every language.
* **Texture archives read side by side** (from MiniXS 2.1.1; upstream larp #3951): the game's archives were
  read through one handle each, and Windows runs one read at a time on such a handle, so the texture
  loading threads queued behind each other. Each read now takes a handle of its own (kept for the next),
  on drives known not to seek (SSDs); a hard drive, or one Windows cannot tell, reads as before. The log
  says which at the first archive (`dstorage: archive reads each through a handle of their own`).
* **The game's fence wait no longer spins a core** (from MiniXS 2.1.1): where the game waits for the GPU to
  reach a fence it spun on the value; it now spins briefly, then sleeps until the value is set (woken at
  once, at most 1 ms later where the value changes without a wake). Supported build only, its code
  checked before the hook; counters in the log (`hook: title fence wait counters`). `LARP_OPT_FENCE_WAIT=0`
  turns it off.

## [VIctoryLarp2077 1.3.1] – 2026-12-09

* **VI Launcher with the release link: your options, upscaler and frame generation**: given the release
  link, VI Launcher unpacks the zip into its own folder and starts that `bin\victorylarp2077.exe` with
  `run`. The runner took a package's program as already set up by `launch.ps1`, so that start had no
  `options.ini` (XeSS frame generation and the rest), no DLSS and no FSR: no upscaler and no frame
  generation (about 17 frames a second shown instead of 30 and more). Such a start now goes through the
  package's `launch.ps1` in `%LOCALAPPDATA%\larp`, as a start from a source build does, and the game runs
  in the launcher's program. A start that `launch.ps1` made (`LARP_CACHE_DIR`) or the package's own
  program in `%LOCALAPPDATA%\larp\bin` is left as it is. Where no `launch.ps1` set them, DLSS and FSR are
  looked for in `dlss` and `fsr` beside the program.
* **The texture store is kept across builds**: the store of unpacked textures (`cache\dstorage`, up to
  several GB) is keyed by the texture decoder's source file. A source build from a checkout with Windows
  line ends (VI Launcher's clone) and the release program (built from one with Unix line ends) had two
  keys, and each switch between them emptied the store, so textures were unpacked again during play
  (10–19 ms of each frame). The key now reads the source with Unix line ends, the key release 1.3 had:
  a store filled by 1.3 is kept.

## [VIctoryLarp2077 1.3] – 2026-12-09

* **The achievements list closes every time**: the runner reads Meritline's own log (`achievements.log`),
  so it knows when the list is open. Opening the pause menu (Options), the map (the touchpad's press),
  F10 or F9 presses B for the mod until its log says the list closed (2.4 s at most), instead of one
  fixed pair of presses the mod could miss; a closed list gets none. Meritline's "native pause" sends
  Escape to the game when its list opens; `disable-native-pause.txt` in its folder
  (`%LOCALAPPDATA%\victory\Achievements`) turns that off.

* **VI Launcher starts the game once, and its splash fades**: VI Launcher asks `victory.exe play --help`
  before the first Play of a session, and the runner took that as a start of the game (the game that
  opened without a splash, then "relaunched" when closed). Help and version requests are answered now.
  Started by a launcher from a build folder (`run <game> --execute`), the runner still runs the package's
  `launch.ps1`, so `options.ini` applies as before, then runs the game in `victory.exe` itself instead
  of in `bin\victorylarp2077.exe`: VI Launcher watches its own program's window, so its splash fades once
  the game shows, and its Stop, full-screen option and in-game bar reach the game. The log is still
  `logs\play.log`. NVIDIA's driver gives `victory.exe` its own profile for a game of the same name, which already
  has a 2048 MiB shader heap; its own shader cache for the program fills over the first runs.

* **Cursor with a controller**: the mouse pointer (Windows' loading wheel at the start) is hidden over the
  game window once a controller button is pressed, and shows again when the mouse moves.

* **PS button, tap or hold**: a tap opens and closes F10 (now at the release); held for half a second it
  is the Xbox Guide button for mods that read XInput, so Meritline's achievements open on a DualSense.
* **Mods see the pad through XInput**: a mod that looks up `XInputGetState` or `XInputGetStateEx` gets
  the runner's; where XInput has no pad (a DualSense) it answers with the runner's first pad (buttons,
  PS held as Guide). An Xbox pad still answers as itself.
* **Sharp mod overlays**: the runner is per-monitor DPI aware, so a mod's window (Meritline's) is drawn at
  the screen's pixels instead of stretched by Windows' display scale. `LARP_DPI_AWARE=0` turns it off.
* **Start splash** (off unless `LARP_SPLASH=1`): the game's own splash picture (`SplashScreenImage` in `MicrosoftGame.config`,
  `xbs_splash.png`) covers the whole monitor from the start while the game starts, then fades out once it
  shows about a second of frames. It is read from the game folder.
* **Full screen by default**: with the borderless option at its default, the window goes borderless full
  screen (`LARP_DISPLAY_MODE=windowed` keeps a window; the option's off, or Alt+Enter, still switch).
* **The window is VIctoryLarp2077's**: the game names its own window "Americas" (its code name); once the
  game draws, the runner renames it and gives its class the player's icon, which it never had (the game
  makes the window). The icon is set from a thread of its own: set from the presenting thread, it waited
  for the game's window thread while that waited for it, until the game's watchdog ended it.
* **Achievements close with the menus**: F10, F9 and Options (the game's pause menu) close a mod's open
  overlay, by a short press of B in the mods' XInput only. Esc does not, since Meritline presses Esc itself
  to pause the game.
* **Program icon**: a build finds `xbs_logo_480.ico` in the game folder `%LOCALAPPDATA%\larp\game-dir.txt`
  names (or the `.ico` `LARP_ICON` names) and builds it in as the program's icon. Release builds
  (`LARP_RELEASE_VERSION`) and `LARP_NO_ICON=1` build none in; nothing of the game's is in the repository.
  `play.log` now says why the window has no icon when it has none.

## [VIctoryLarp2077 1.2] – 2026-12-08

Ported from Valhalla Build 1.0 (bulacha2/VALHALLA-Community-Port, GPL-3.0-or-later), with its tests:

* **Saves**: a newer save version folder that does not read (a stray, an empty folder, a broken manifest)
  no longer hides the committed save below it, is never deleted, and does not block the next save, which
  goes above it; `v01`-like folders are ignored. A kept file NTFS cannot link again (1024 links) is
  written anew. A test kills the process at every step of an update and of a deletion: the old save or
  the new one is left, never a mix.
* **A freeze at start**: a system DLL is no longer loaded while the runner's module cache is locked. Game
  code running under Windows' loader lock (a thread start, a TLS callback) could look a function up at
  that moment, and each waited for the other.
* **Memory mapping**: a page count or an end past the address space is refused, not wrapped into a
  mapping of the wrong size.

Ported from LarpCity v1.3.0, with its tests:

* **A crash after about 30 minutes of play** (LarpCity issue 3844): a descriptor table carried over from
  the list before is built whole when its sizes are not those of the table, instead of written past its end.
* **Huge rectangle draws** (LarpCity PR 3546): the vertex range is checked in 64 bits; added in 32 bits it
  wrapped, and a draw past 4 billion vertices could pass the check with a tiny range.

* The repository is on GitHub (`DeV2047real/VIctoryLarp2077`); git.gtahub.st stays a mirror. The first-start
  setup reads the newest release from GitHub, then from the mirror if GitHub cannot be reached.

* **Screenshots** in game: PrtScn or holding Create (PlayStation pad) saves the frame, full size, to
  `Pictures\Screenshots\VIctoryLarp2077` and puts it on the clipboard (HDR 10-bit outputs are saved as they are, not tone mapped).
* The new menu look draws its prompts as the game does: keys in white rounded badges with a dark edge, pad
  buttons as white discs with their mark (shape or letter) in dark.
* The new menu look is the default, with a solid background (0 % see-through). Controls > **Button prompts**:
  Automatic, PlayStation or Xbox (kept in `menu_style.ini` and in exports).
* The new menu look shows PlayStation shapes (Cross, Circle, Square, Triangle) and L1 / R1 when a PlayStation pad
  was used last (read through SDL or natively), Xbox letters for other pads.
* F10 menu, ported from LarpCity v1.3.0 (GPL-3.0-or-later): **Menu style** (the classic panel or LarpCity's new full-screen
  look, blended over the game, with its see-through and text size), **Export settings** and **Import settings**
  (`larp-settings-export.ini`, LarpCity's format, so files go both ways). New keys: Q / E switch tabs,
  Space / X resets a row, F / Y the tab. The style and sizes are kept in `menu_style.ini` beside `settings.ini`.
* Locales: every language has the menu's new words (the tab names added before were in English only, which
  failed the catalog test).
* F10 menu: the settings are on tabs laid out as Americas Launcher shows the CNF runner's (Display,
  Controls, Upscaling, Frames, Quality, Shadows, Textures, Water) in place of two long pages.
* Started as Administrator on an NVIDIA card whose shader heap is under 1024 MB, the game sets it to
  2048 MB itself (from the next start on); not elevated, the advisor still only points to the fix.
* Launcher, Problems tab (NVIDIA cards): "NVIDIA shader heap" shows the driver's shader heap for the
  game and raises it to 2048 MB with one Windows prompt, in place of the command from an Administrator
  PowerShell. Ships with the next release's zip (the launcher is part of the package).
* `nv-profile --mb`: an exe already in another driver profile with at least that much keeps its value
  (it lowered a 3072 MB profile to 2048).
* The game window and its taskbar button show `xbs_logo_480.ico` from the game folder if it is there
  (`LARP_WINDOW_ICON` names another `.ico`); nothing of the game's is in the repository.
* DualSense / DualShock 4: a tap of Create switches the first-person view (as F7); the touchpad press stays
  the map, and Create + Options (or L1 + R1 + Create) still opens the menu. Xbox pads keep View as before.
* NVIDIA Reflex: the menu and the launcher say that Boost made indoor props flicker black on an RTX 3090
  (paintings, plates, shelves); plain On did not. On stays the default.
* The startup advisor names the program as it is called (`victorylarp2077.exe`, not `larp.exe`) and
  points to the launcher's button.

## [VIctoryLarp2077 1.1] – 2026-12-08

larp-amd amd-4.6.1 brought in (14 commits, authors kept): tile mappings wait for the copies before them
(page-fault device losses, issue 698), XeSS frame generation holds its inputs until read (PR 639), FSR
frame generation flicker (PR 622), descriptor slot reuse (PR 726), atomic placement budget (PR 727),
subresource layouts of copies (PR 393), save migration keeps unreadable blobs (PR 725), ultrawide on
Series S, US key places in bindings.ini, Anti-Lag 2 status, shader compiler guard on AMD. Package:
`xess_fg = off` and `fg_proxy = off` by default; the launcher recommends DLSS 2x only on RTX 40/50, XeSS
2x on other cards with 12 GB or more; its defaults button sets `game_taa = auto`. Also Americas
Launcher support (`victory.exe play`, first-launch setup) and the version stamp following new commits.
Shader recompile: no. Details: RELEASE_NOTES.md.

## [VIctoryLarp2077 1.0] – 2026-12-08

Fork of larp-amd amd-4.6 for NVIDIA cards (sampler order, TAA default, shader translation as larp 1.2.4),
24 fixes from larp v1.2.5 / v1.2.6-rc.1, PS button and touchpad, Exit game, remembered fullscreen,
Darner's theme for the settings menu, no screen sleep while playing. Shader recompile: yes. Details:
RELEASE_NOTES.md.

## [2026.12.06-amd-4.3-test1] – 2026-12-06 (pre-release)

Test build for AMD Radeon RX 6000 (RDNA 2), on top of 2026.12.05-amd-4.2. Shader recompile: yes.

### Fixed
- RX 6000: the AMD crash fix (`heap_first_lane`) only in pixel shaders; in compute shaders the first
  thread's texture index went to every thread (crashes with damage effects and in cutscenes, #13;
  probably the green water and lights) (5d7f95f).
- RX 6000: compute 3e28ebd6128bd351 (first-cutscene crash) has its heap indices marked non-uniform,
  on by default on RX 6000; `LARP_HEAP_NONUNIFORM` / `heap_nonuniform` to change the list (39da78c).
- A second descriptor heap keeps its table until the GPU has run the list (22dd01b, from
  gamingwithhomie/larp a3eef66).
- Unfilled indirect draw and mesh records run empty; direct mesh dispatches are capped (e670613,
  from gamingwithhomie/larp 037e2b7).
- Boat mission: no hang after the binoculars scene (a128ae1, from gamingwithhomie/larp PR #103).
- Pipeline wait no longer drops one-time colour-table and skin draws (fea84bb, from
  gamingwithhomie/larp c048b3a, #335).
- The device-removed data is logged before a crash stops the game (464871e).

### Added
- First-person view: F7 or the F10 menu (1337ebc, from gamingwithhomie/larp PR #86).
- F10 menu: mouse and keyboard (Darner) on and off (464871e).
- Frame generation without the HUD in the generated frames (d2a20de, from gamingwithhomie/larp
  PR #84); off by default in the package (`fg_hudless`) after a crash report (#56).
- `LARP_DSP_GAIN` and `LARP_DSP_CONVOLVE=0` against crackling sound (e49298a).
- Package: launcher options Pipeline wait, CPU cores, Shader compile threads; `options.ini` keys
  `pipeline_wait`, `cpu_cores`, `compile_threads`, `heap_nonuniform`, `fg_hudless`, `leave_out`.

## [2026.12.05-amd-4.2] – 2026-12-05

Back to the base that worked: **2026.12.05-amd-3 with the RX 6000 fix of test build 3**. amd-4 and
amd-4.1 (upstream v1.1.0 merged) left characters drawn as their hair alone for some players and are
withdrawn; their changes come back one at a time once that is found. Built on gamingwithhomie/larp
v1.0.10.

### Fixed
- **AMD Radeon RX 6000 (RDNA 2) crash** ("device removed", exit -2005270523) a few seconds after
  entering the world: descriptor heap indices are read as one value for the wave before their handle
  is made (`heap_first_lane`, `LARP_HEAP_FIRST_LANE`). On by default on RX 6000 (AMD cards without
  byte offset views); `on` in `options.ini` (or the launcher) also on other AMD cards, which helped an
  RX 9000 that crashed at the gun shop. Found and measured on an RX 6750 XT by a tester.

### Added
- **Launcher** (`launcher.cmd`): a window to pick the console, frame rate, the AMD crash fix, mouse and
  keyboard, shader wave width, FSR frame generation version and GPU crash data, then start the game;
  it can also zip the logs for a bug report. Everything is kept in `options.ini`.
- `logs\system.log` at each start: graphics card and driver, CPU, RAM, Windows (no user names).
- `mesh_counts = exact` (`LARP_MESH_COUNTS`), a test switch ported from Darner; off, it did not fix
  the RX 6000 crash.

## [2026.12.05-amd-3] – 2026-12-05

Same `larp.exe` as 2026.12.05-amd-2; the package changes.

### Added
- **`gpu_debug = on`** in `options.ini` (`LARP_D3D12_DRED=1`): for each list of commands the runtime
  keeps how far the card came and the shader programs it ran, so a crash ("device removed",
  "device hung") names them in `logs\play.log` instead of "no breadcrumbs". Costs some speed;
  turn it on only to send a log of a crash. Off by default.

## [2026.12.05-amd-2] – 2026-12-05

Based on gamingwithhomie/larp up to **v1.0.10**.

### Added
- **Darner mouse and keyboard** as an option (`darner_mouse = on` in `options.ini`, or `LARP_MNK=1`):
  the mouse turns the camera 1:1 instead of emulating the right stick; mouse buttons follow the seat
  (on foot, driving, flying). Click into the window to capture the mouse, **F6** lets it go and takes it
  back, **[** and **]** change the sensitivity. Off by default; when on, the built-in mouse and keyboard
  is not used. Port by IndianStalker of Darner's code (GPL-3.0).
- **`bindings.ini`** beside `series-x.cmd` is read for the Darner keys without a switch
  (`LARP_MNK_BINDINGS` still wins). The package ships one with Darner's defaults.
- **Borderless fullscreen** in the F10 menu (on/off, takes effect at once, `LARP_BORDERLESS`).
  Alt+Enter still switches.
- **FSR frame generation version** can be pinned: `fsr_fg_version = 3.1 | 4.0` in `options.ini`
  (`LARP_FSR_FG_VERSION`). A pin the runtime refuses falls back to its own pick.
- **`LARP_FSR_VERSION=3`** pins the FSR upscaler to 3.1.6 (from gamingwithhomie's `amd-test`).
- `options.ini`: `wave_lanes`, `darner_mouse`, `fsr_fg_version`.
- The pipeline progress panel says that you can continue once the pipelines are compiled.

### Changed
- **English is the default language.** The OS language only when asked for (`LARP_LANGUAGE=auto`);
  any language can still be picked in F10.
- Merged gamingwithhomie/larp v1.0.7 to v1.0.10: water surface mosaic fix, letterbox/pillarbox on
  16:10, 21:9 and 32:9 monitors, faster pipeline prewarm, indexed DirectStorage checks, phone call
  audio, custom resolution fix, 7 UI languages, smoother built-in mouse look, stable shader cache keys
  across line endings.

### Fixed (AMD Radeon)
- **Faces and water:** compute programs that a card with 64-lane waves refused to translate (they were
  dropped, 14 dispatches per frame) are now tried without their early-outs and skips, and, if still
  refused, translated with the forms for 32-lane waves that are tested on NVIDIA. Every program that
  translated before stays as it was.
- Four replacement shaders made for 32-lane waves declare `WaveSize(32)`, so an AMD card runs them as
  NVIDIA does.
- **BVH builder atomic UAV fences** on AMD (`LARP_BVH_FENCES=0|1` overrides; from gamingwithhomie's
  `amd-test`, a port of VIctory-Belobug-AMD / Darner).

### Notes
- Use the **complete ZIP**: `bin\larp.exe` belongs to the `bin\shader-replace` of the same package.
- The first start translates every shader once (20 to 30 minutes).
- Known: with frame generation on as a Series X, the HUD wobbles (it goes through the interpolation);
  as a Series S it does not.
- Tested on an AMD Radeon RX 7800 XT (RDNA 3) with ray tracing on.

## [2026.12.05-amd-fix] – 2026-12-05

Based on gamingwithhomie/larp `1c2a608` with its changes up to `d5656ef3`.

### Fixed (AMD Radeon)
- **Black picture:** the descriptor heap is 1,000,000 views on every card, as on NVIDIA. On AMD it was
  2,097,152, while the replacement shaders have the slots of a 1,000,000-view heap built in (the null
  slots 606,782 and 999,999 and the heap view at 606,783): lighting and ray-traced shadows read other
  views and the picture came out black. `LARP_VIEW_HEAP=uncapped` keeps the larger heap.

### Added
- `LARP_HOST_MAX_WAVE` (32 or 64): the wave width the shader translator assumes; the card's widest by
  default.

### Notes
- The first start translates every shader once.
- Tested on an AMD Radeon RX 7800 XT (RDNA 3) with ray tracing on.
