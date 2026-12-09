# VIctoryLarp2077 1.2

A new F10 menu in the style of the game's own settings, settings you can export and share, in-game
screenshots, and the NVIDIA shader heap fixed for you. The repository is now on GitHub:
https://github.com/DeV2047real/VIctoryLarp2077 (git.gtahub.st/DeV2047/VIctoryLarp2077 stays as a mirror).

**Shader rebuild: no.** Nothing in this update changes the shader translator; your shaders from 1.1 are kept.

## New

* **F10 menu, new look** (ported from LarpCity v1.3.0): full screen, laid out like the game's settings, on
  tabs: Display, Controls, Upscaling, Frames, then the untested Quality, Shadows, Textures, Water. It is now
  the default; Display > Menu switches back to the classic panel and sets the background's see-through
  (0 % by default) and the text size.
* **Button prompts** drawn as the game draws them: keys in white badges, pad buttons as white discs. They follow
  what you used last: PlayStation shapes and L1 / R1 for a DualSense or DualShock 4, Xbox letters for other pads,
  keys for the keyboard. Controls > Button prompts fixes them to PlayStation or Xbox.
* New keys in the menu: Q / E switch tabs, Space (Square / X) puts a row back to its default, F (Triangle / Y)
  the whole tab (asks first).
* **Export / Import settings** (Display > Menu): writes every F10 setting to `larp-settings-export.ini` beside
  `settings.ini`, or reads one in from a file dialog. LarpCity's export files work too. Folders, paths and
  memory budgets are never in it.
* **Screenshots**: PrtScn, or hold Create on a DualSense, saves the game's picture at full size to
  `Pictures\Screenshots\VIctoryLarp2077` and copies it to the clipboard. The F10 menu is not in it.
* **DualSense**: a tap of Create switches the first-person view; the touchpad press stays the map.
* **NVIDIA shader heap**: started as Administrator, the game raises the driver's shader heap for itself to
  2048 MB (helps against "device lost" crashes after 15–25 minutes). The launcher window's Problems tab
  has a button for it too (one Windows prompt).
* Window icon: drop `xbs_logo_480.ico` in the game folder and the window and taskbar show it.

## Fixed

* **Saves** (from Valhalla Build 1.0): a damaged or stray save folder next to your save no longer hides it or
  stops the game from saving again, and is never deleted. Tested by killing the game at every step of a save:
  the old save or the new one is always left whole.
* **A freeze at start** (from Valhalla Build 1.0): loading a Windows DLL while the game starts a thread could
  leave both waiting on each other.
* **Memory mapping** (from Valhalla Build 1.0): an impossible size from the game is refused, not mapped wrong.
* **A crash after about 30 minutes of play** (from LarpCity 1.3.0): a reused descriptor table of the wrong
  size is rebuilt instead of written past its end.
* **Huge draws** (from LarpCity 1.3.0): a vertex range past 4 billion no longer passes the bounds check.
* Neither changes the shader cache: no shaders are rebuilt.
* `nv-profile --mb` no longer lowers a larger heap someone already set (3072 MB stayed 3072 MB).
* The startup advisor names the real program (`victorylarp2077.exe`).
* The menu's words are in every language again (the tab names were English only).

## Notes

* **NVIDIA Reflex**: on an RTX 3090, Reflex + Boost made indoor props flicker black (paintings, plates,
  shelves). Use plain **On** (the default).
* **First start** (VI Launcher or Americas Launcher) downloads the newest release from GitHub, or from the
  gtahub mirror if GitHub cannot be reached, checks it against the SHA-256 below and unpacks it into
  `%LOCALAPPDATA%\larp`. Saves, settings and the shader cache there are kept.
* Updating from 1.1 by hand: unpack into a new folder and copy `data\`, `cache\` and your `options.ini` over.
  Through a launcher: Update Source, then Build (that updates the program); for the new launcher window,
  copy `bin\launcher.ps1` from this zip into `%LOCALAPPDATA%\larp\bin`.
* Tested on an NVIDIA GeForce RTX 3090 with a DualSense, as an Xbox Series X. Not retested on an AMD card.

## Downloads

* `VIctoryLarp2077-1.2.zip`: the complete package (use this).
* `victorylarp2077.exe`: only for this same package.

SHA-256 of the zip: `87b723055a6b4a286f69c3bc3b08ebd31b8c7eccb846cb381728e79b9e16dbb3`
SHA-256 of victorylarp2077.exe: `026c7ad189a11f36616ade262e02f9d0292c40f68770af0525d8bb31de50534e`
