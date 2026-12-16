# VIctoryLarp2077 1.4 (VODKA)

The VODKA-based VIctoryLarp2077: VODKA 0.7.6's graphics core with NVIDIA Reflex 2 Frame Warp, and the runner's own
features: your music folders as On Demand shows, Spotify on the radio wheel and on the game's phone, a web browser
on the phone, the PS5's adaptive triggers on a DualSense, and Options and Exit Game in the pause menu.

This is the first release of this runner. Its tags end in `-vodka`; the other runner's releases (`v1.4`, ...) are
built on larp-amd and are separate.

**Shader rebuild**: coming from the other runner, expect the first start to compile shaders. VODKA says 0.7.6 keeps
the shader cache of VODKA 0.7.2 and later.

## New

* **VODKA 0.7.6** (skuza-oss/vodka, GPL-3.0-or-later): fewer stalls when driving fast (texture streaming and thread
  priorities on 6-core CPUs), a log that no longer holds up the frame, batched uploads, queries and GPU detiling,
  descriptor and VRAM hardening (DLSS Ray Reconstruction on 8 GB cards), NVIDIA shader-cache warm-up against
  in-world freezes, split-lighting fixes, audio threads on fast cores, Perf Alerts (F11 dismisses) and HDR picture
  settings: peak brightness, black level, brightness and HUD brightness.
* **NVIDIA Reflex 2 Frame Warp** (tomk134's build 21, experimental, off by default): warps each frame to your latest
  aim; needs an RTX card and `nvngx_latewarp.dll`. Its draw ahead, reach and truekeys options are in F10.
* **Your music folders as On Demand shows**: each folder named on an `od_playlist = <folder>` line of
  `%LOCALAPPDATA%\larp\mods\vi_radio.toml` becomes a show in the radio's ON DEMAND row, after the game's own. The
  folder's name is the show's, its first `.jpg`/`.jpeg`/`.png` is the show's logo, and each song is an episode. The
  game's own Play, View Episodes, scrubbing (L2/R2), next episode and time bar work with them, and On Demand opens
  on the show you picked last, or on the one playing. A folder of more than 52 songs becomes "Vol. 1", "Vol. 2", ...
  (the game's episode list crashed with 113 songs in one show). The shows appear about a minute after the game loads.
* **Spotify on the radio wheel, as the Bluetooth station** (GTA VI Spotify Radio 0.3.2-rc.1 by c4k3ss, MIT): it
  plays what the Spotify app on this PC plays, through the game's audio, 4 dB louder than the game's stations
  (`louder_db` in `vi_radio.toml`, 0 to 12). The zip carries the mod in `mods\vi_radio.asi`, built without
  self-update.
* **A web browser and Spotify on the game's phone**: a Browser icon opens real web pages on the phone's screen; a
  Spotify icon opens Spotify's page as a remote for the Bluetooth station. `LARP_PHONE_BROWSER=0` takes both away.
* **DualSense**: read directly while connected (PlayStation prompts stay with Steam Input or a pad bridge running;
  `LARP_DUALSENSE=auto` gives VODKA's mixing back), with the PS5's adaptive triggers.
* **Runner Options** (F10, the PS button, or Options in the pause menu) in the game's own settings look; VODKA's
  classic panel is one choice away. Exit Game closes the game after writing the shader cache.

## Notes

* **Install**: add this repository's `vodka-base` branch, or this release's link, as a build in VI Launcher.
* **First start** downloads the newest `-vodka` release from GitHub (or the gtahub mirror), checks it against the
  SHA-256 below and unpacks it into `%LOCALAPPDATA%\larp`. That folder is shared with the other runner: unpacking
  one runner's release there replaces the other's program files (saves, settings and caches are kept).
* **AMD Radeon**: VODKA calls its support experimental (RDNA 2 or newer). Start with FSR and frame generation off.
* **NVIDIA Reflex**: on an RTX 3090, Reflex + Boost made indoor props flicker black. Use plain **On**.
* Tested on an NVIDIA GeForce RTX 3090 with a DualSense, as an Xbox Series X, at 4K, started from VI Launcher.

## Downloads

* `VIctoryLarp2077-VODKA-1.4.zip`: the complete package (use this).
* `victorylarp2077.exe`: only for this same package.

SHA-256 of the zip: `a0ce2861220408ab8bdbca6a32481439404e2c6ebf2d856f70d73328acadba8a`
SHA-256 of victorylarp2077.exe: `6e17d0f192bb3805185611eb6429337924eccb5a4f4585b6603443c1d90ddeed`
