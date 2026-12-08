# VIctoryLarp2077 1.1

Brings in larp-amd [amd-4.6.1](https://github.com/iceboerg00/larp-amd/releases/tag/amd-4.6.1): a race
behind "device lost" page-fault crashes fixed, XeSS and FSR frame generation fixes, ultrawide on Series S.
Also: Americas Launcher support, and the version in the F9 panel now follows the build.

**Shader rebuild: no.** Nothing in this update changes the shader translator; your shaders from 1.0 are kept.

## Fixed (from larp-amd 4.6.1)

* **Crashes ("device lost", exit -2005270523, page faults)**: the copy queue wrote streamed geometry while
  the graphics queue changed the memory mappings of the same buffers. The graphics queue now waits for
  those copies first (larp-amd issue 698; `LARP_TILES_AFTER_COPIES=0` turns it off).
* **XeSS frame generation**: depth and motion vectors are held until the GPU has read them, and the HUD-less
  picture is in the layout Intel's swap chain expects (GPU hangs; pull request 639).
* **FSR frame generation**: no more black flicker when the picture is scaled into a larger window (pull
  request 622). The F9 panel is drawn once per game frame.
* A descriptor slot is no longer handed to another thread before its old resource is let go (pull request
  726, a port of larpcity/larp #1735); the card-memory budget for small copies is reserved atomically (727);
  copies from a later mip level or array slice take that subresource's layout (393, larpcity/larp #2259).
* Saves: moving old saves to the new layout no longer loses a file another program held open (725,
  larpcity/larp #1760).
* Ultrawide with Xbox Series S no longer crashes at the start (16:9 with bars; use Series X for the full width).
* AZERTY and other layouts: `bindings.ini` keys are read by their place on a US keyboard.
* F9 panel: clearer Anti-Lag 2 status; the log no longer prints counts like 18446744073709551608.
* Also taken for AMD cards: the driver's shader compiler crashing no longer ends the game
  (`LARP_COMPILER_GUARD`, on by default on AMD only), and the Proton/AMD fix for coloured spots on lights.

## Changed

* **Frame generation defaults** (new installs): `xess_fg = off` and `fg_proxy = off` (larp paces FSR frame
  generation). XeSS frame generation cut 8 GB cards to 3–8 fps. "Use the recommended settings" now picks:
  * RTX 40 / 50: DLSS 2x.
  * Other cards with 12 GB or more (RTX 20 / 30 have no DLSS frame generation): XeSS 2x.
  * Below 12 GB: off.
  DLSS frame generation is no longer offered on RTX 20 / 30 cards.
* The launcher's "back to the defaults" sets the game's anti-aliasing to `auto` (it set `keep`, which brings
  back the NVIDIA shadow mosaic), and its hint says so.
* **Americas Launcher**: add `https://git.gtahub.st/DeV2047/VIctoryLarp2077` as a Custom Runner, then Update
  Source, Build and Launch Game. The first launch downloads this release into `%LOCALAPPDATA%\larp` and
  checks it against the SHA-256 below; later builds only replace the program there.
* The F9 panel and `--version` name the commit the program was built from, also after a rebuild.

## Notes

* Updating from 1.0: unpack into a new folder and copy `data\` and `cache\` over. Keep your `options.ini` if
  you like your frame generation as it is; the new defaults only matter for new installs.
* Through Americas Launcher: Update Source, then Build. That updates the program only; the launcher window
  (`launcher.cmd`) of an existing `%LOCALAPPDATA%\larp` stays at 1.0. For the new one, copy
  `bin\launcher.ps1` and `bin\launch.ps1` from this zip into `%LOCALAPPDATA%\larp\bin`.
* NVIDIA with crashes after 15–25 minutes: the log's advisor line names the shader heap fix
  (`victorylarp2077.exe nv-profile --mb 2048` from an Administrator PowerShell in `bin`).
* Tested on an NVIDIA GeForce RTX 3090 with a DualSense, as an Xbox Series X. The 4.6.1 fixes come as
  larp-amd tested them (on AMD cards); this build has not been retested on an AMD card.

## Downloads

* `VIctoryLarp2077-1.1.zip`: the complete package (use this).
* `victorylarp2077.exe`: only for this same package.

SHA-256 of the zip: `238a2dc114473f113cfa9b87c6d8b26fe949d418d2080fe06170e19d82910ad7`
SHA-256 of victorylarp2077.exe: `5a2d32c3ce9c21dd81526a2fe9bbe442bb87a0f915f75727cf14efc4b0f534c3`
