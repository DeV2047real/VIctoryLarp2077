# VIctoryLarp2077 1.3

VI Launcher starts the game once, its splash fades when the game shows, the achievements list closes with
every menu, and the mouse pointer hides while you play with a controller.

**Shader rebuild: no.** Nothing in this update changes the shader translator; your shaders from 1.2 are kept.

## New

* **The game runs in VI Launcher's program**: started from VI Launcher, the runner still runs the package's
  `launch.ps1`, so your `options.ini` applies as before, then runs the game in `victory.exe` itself instead
  of in `bin\victorylarp2077.exe`. VI Launcher's splash fades once the game shows, and its Stop button,
  full-screen option and in-game bar reach the game. The log is still `logs\play.log`.
* **PS button, tap or hold**: a tap opens and closes F10 (at the release); held for half a second it is the
  Xbox Guide button for mods that read XInput, so Meritline's achievements open on a DualSense.
* **Mods see the pad through XInput**: a mod that asks XInput for the pad gets the runner's; where XInput has
  no pad (a DualSense) it answers with the runner's first pad. An Xbox pad still answers as itself.
* **Sharp mod overlays**: the runner is DPI aware, so a mod's window (Meritline's) is drawn at the screen's
  pixels instead of stretched by Windows' display scale. `LARP_DPI_AWARE=0` turns it off.
* **The window is VIctoryLarp2077's**: once the game draws, its window ("Americas", the game's code name) is
  renamed, and it gets the player's icon when one is built in.
* **Full screen by default**: with the borderless option at its default the window is borderless full screen
  (`LARP_DISPLAY_MODE=windowed` keeps a window; Alt+Enter still switches).
* **Start splash**, off unless `LARP_SPLASH=1`: the game's own splash picture, read from the game folder,
  covers the monitor while the game starts.

## Fixed

* **VI Launcher started the game twice**: it asks `victory.exe play --help` before the first Play of a
  session, and the runner took that as a start (the game opened without a splash, then "relaunched" when
  closed). Help and version requests are now answered.
* **The achievements list closes every time**: the runner reads Meritline's own log, so it knows when the
  list is open. The pause menu (Options), the map (touchpad press), F10 and F9 press B for the mod until its
  log says the list closed; a closed list gets no press. With an XInput pad, a tap of Guide no longer also
  toggles the list.
* **The mouse pointer with a controller**: the pointer (Windows' loading wheel at the start) is hidden over
  the game window once a controller button is pressed, and shows again when the mouse moves.
* **A freeze at start** from setting the window icon: it is set from a thread of its own.

## Notes

* **The first starts in `victory.exe` can hitch**: NVIDIA's driver keeps its own compiled shaders per
  program, and `victory.exe` starts with none. They fill as you play; after a run or two it plays as smoothly
  as before. Your runner's shader cache is not affected.
* **Meritline** sends Escape to the game when its list opens ("native pause"). An empty file named
  `disable-native-pause.txt` in `%LOCALAPPDATA%\victory\Achievements` turns that off.
* **NVIDIA Reflex**: on an RTX 3090, Reflex + Boost made indoor props flicker black. Use plain **On** (the
  default).
* **First start** (VI Launcher or Americas Launcher) downloads the newest release from GitHub, or from the
  gtahub mirror if GitHub cannot be reached, checks it against the SHA-256 below and unpacks it into
  `%LOCALAPPDATA%\larp`. Saves, settings and the shader cache there are kept.
* Updating from 1.2 through a launcher: Update Source, then Build. By hand: unpack into a new folder and copy
  `data\`, `cache\` and your `options.ini` over.
* Tested on an NVIDIA GeForce RTX 3090 with a DualSense, as an Xbox Series X, started from VI Launcher 2.3.0.
  Not retested on an AMD card.

## Downloads

* `VIctoryLarp2077-1.3.zip`: the complete package (use this).
* `victorylarp2077.exe`: only for this same package.

SHA-256 of the zip: `d7e98b41b287025f40e751d2217b899ac4cf30f448666269db6862d4533878bd`
SHA-256 of victorylarp2077.exe: `89e020fb5bb5cf2a8be6303ed0e38afa0b1d983b943f2d5da1369d63cf80e4a9`
