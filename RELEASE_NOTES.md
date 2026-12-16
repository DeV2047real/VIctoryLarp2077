# VIctoryLarp2077 1.4

Your own music folders as shows in the radio's On Demand row, Spotify on the radio wheel and on the game's phone,
a web browser on the phone, the PS5's adaptive triggers on a DualSense, and Options and Exit Game in the pause menu.

**Shader rebuild: yes, once.** A fix to the sun shadows (from LarpCity v1.4-rc.1) changes a shader every card uses,
so the first start compiles all shaders again. The texture cache is kept.

## New

* **Your music folders as On Demand shows**: each folder named on an `od_playlist = <folder>` line of
  `%LOCALAPPDATA%\larp\mods\vi_radio.toml` becomes a show in the radio's ON DEMAND row, after the game's own. The
  folder's name is the show's, its first `.jpg`/`.jpeg`/`.png` is the show's logo, and each song is an episode. The
  game's own Play, View Episodes, scrubbing (L2/R2), next episode and time bar work with them, and On Demand opens
  on the show you picked last, or on the one playing. A folder of more than 52 songs becomes "Vol. 1", "Vol. 2", ...
  (the game's episode list crashed with 113 songs in one show). The shows appear about a minute after the game loads.
* **Spotify on the radio wheel, as the Bluetooth station** (GTA VI Spotify Radio 0.3.2-rc.1 by c4k3ss, MIT): it
  plays what the Spotify app on this PC plays, through the game's audio, 4 dB louder than the game's stations
  (`louder_db` in `vi_radio.toml`, 0 to 12). The zip now carries the mod in `mods\vi_radio.asi`, built without
  self-update.
* **A web browser and Spotify on the game's phone**: a Browser icon opens real web pages on the phone's screen
  (Microsoft Edge or Google Chrome draws them, on a profile of its own); a Spotify icon opens Spotify's page as a
  remote for the Bluetooth station. `LARP_PHONE_BROWSER=0` takes both away.
* **DualSense adaptive triggers on by default**, with the PS5 build's effects, light bar colours and R2 notch in
  vehicles. `LARP_DS_TRIGGERS=0` turns them off.
* **Options and Exit Game in the game's pause menu**, with icons of their own. Options opens Runner Options (the
  settings menu, now looking like the game's own settings); Exit Game closes the game after writing the shader cache.
* **Your own picture of the pad** in the game's Control Scheme settings with PlayStation prompts
  (`%LOCALAPPDATA%\larp\pictures\dualsense.png`; no picture is shipped).
* **From LarpCity v1.4-rc.1**: DLSS preset K by default on RTX 20 and 30 cards, textures made ahead of the thread
  that needs them, reused texture memory cleared on cards under 10 GB, and the sun shadow fix.

## Fixed

* **DLSS, FSR, XeSS and SDL3 under VI Launcher 2.5.0**: taken from `%LOCALAPPDATA%\larp\bin` when the launcher
  starts the program without them.
* **No more starts that stop at a mod** (about one in ten with two mods).
* **No replacement shaders left over from another build** (a likely cause of pale bands over the lower picture).
* **The pause menu no longer sticks after Runner Options closes** when another program holds a media key down.
* **A DualSense keeps its PlayStation prompts** with Steam Input or a pad bridge running.

## Notes

* **Updating**: in VI Launcher, update the build (source or release link) and play. Your settings, saves and
  `vi_radio.toml` are kept.
* **First start** downloads the newest release of this runner from GitHub (or the gtahub mirror), checks it against
  the SHA-256 below and unpacks it into `%LOCALAPPDATA%\larp`. Releases tagged `-vodka` are the VODKA-based runner's
  and are passed over.
* **NVIDIA Reflex**: on an RTX 3090, Reflex + Boost made indoor props flicker black. Use plain **On**.
* Tested on an NVIDIA GeForce RTX 3090 with a DualSense, as an Xbox Series X, started from VI Launcher.
  Not retested on an AMD card.

## Downloads

* `VIctoryLarp2077-1.4.zip`: the complete package (use this).
* `victorylarp2077.exe`: only for this same package.

SHA-256 of the zip: `923f24537ac4d1e907ad75c1cbef89a1364da208c2653df4fbb0c9ab5842be7a`
SHA-256 of victorylarp2077.exe: `9a01011c6f88030448989d9dd6432b7ded5c65f421e5f2bd896ee5c262ea974b`
