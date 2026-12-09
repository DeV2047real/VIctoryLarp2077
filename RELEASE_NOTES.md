# VIctoryLarp2077 1.3.1

A fix for VI Launcher builds added with the release link: they had no upscaler and no frame generation, and
switching between builds threw away the texture cache.

**Shader rebuild: no.** Your shaders and your texture cache from 1.3 are kept.

## Fixed

* **Frame generation, DLSS / FSR and your options with VI Launcher's release link**: given the release link,
  VI Launcher unpacks the zip into its own folder and starts the program in it directly. The runner took
  that as a start that `launch.ps1` had already set up, so `options.ini` was not read and DLSS and FSR were
  not found: no upscaler and no frame generation (about 17 frames a second shown instead of 30 and more).
  Such a start now goes through `launch.ps1` in `%LOCALAPPDATA%\larp`, just like a source build, and the
  game still runs in VI Launcher's program. As a fallback, DLSS and FSR are also found in the program's own
  `bin\dlss` and `bin\fsr` folders.
* **The texture cache is kept when you switch builds**: the cache of unpacked textures (`cache\dstorage`,
  up to a few GB) was tied to how the build's source files ended their lines. VI Launcher's source build
  and the release download differed there, so each switch between them emptied the cache, and textures
  were unpacked again while you played (stutter in new areas). Every build now uses the same cache; one
  filled by 1.3 is kept.

## Notes

* **Updating**: in VI Launcher, update the build (source or release link) and play. Nothing to reinstall:
  DLSS, FSR and XeSS stay in `%LOCALAPPDATA%\larp\bin`.
* If you played the 1.3 release link and then went back to a source build, the texture cache was emptied
  once. It fills again as you play; the first drive through each area may stutter.
* **NVIDIA Reflex**: on an RTX 3090, Reflex + Boost made indoor props flicker black. Use plain **On**.
* **First start** downloads the newest release from GitHub, or from the gtahub mirror if GitHub cannot be
  reached, checks it against the SHA-256 below and unpacks it into `%LOCALAPPDATA%\larp`. Saves, settings
  and the shader cache there are kept.
* Tested on an NVIDIA GeForce RTX 3090 with a DualSense, as an Xbox Series X, started from VI Launcher 2.3.0.
  Not retested on an AMD card.

## Downloads

* `VIctoryLarp2077-1.3.1.zip`: the complete package (use this).
* `victorylarp2077.exe`: only for this same package.

SHA-256 of the zip: `56b7bb27ca02f7213f8eeb00c9d4ee9eb7111d4480f2ccf663dff0e752dcf10e`
SHA-256 of victorylarp2077.exe: `a9a629f40984cd76b122103de8f485a6d2ed06118282b12334500a3b7a254c2d`
