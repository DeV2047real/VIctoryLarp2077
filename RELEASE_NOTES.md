# VIctoryLarp2077 1.0

Based on [iceboerg00/larp-amd](https://github.com/iceboerg00/larp-amd) amd-4.6 (commit d9a350d), with fixes
from [larpcity/larp](https://github.com/larpcity/larp) v1.2.4, v1.2.5 and v1.2.6-rc.1.

## Added

* **PS button opens the settings menu**, as F10 does, and closes it again. The game never sees the press
  (nor does the trainer page). Works with a DualSense or DualShock 4, read through SDL or larp's own
  PlayStation reader. Create + Options (or L1 + R1 + Create) still works.
* **DualSense touchpad press is Create**: the game's "touchpad" prompts (the map) now work from the
  touchpad, not only from the Create button.
* **Exit game** in the F10 menu: the last line of the Picture page. Press A/Enter, then again to confirm.
  The compiled shaders are kept for the next start; the game is not saved for you.
* **Fullscreen is remembered**: Alt+Enter also sets the menu's Borderless fullscreen setting and writes it
  to the settings file, so the next start opens the same way (ported from larp 1.2.4).
* **Darner's theme for the settings menu** (Darner, GPL-3.0): the dark purple panel, a pink-to-cyan
  accent bar along the title, a pink edge on the row picked, Windows' anti-aliased text (Consolas,
  semibold headings) with a drop shadow, and Darner's colours for values and "now"/"next start". The menu
  scales with the screen (about 117 % per 1080 lines) instead of whole steps. The corner performance
  panel keeps its pixel font.
* **The screen no longer goes dark while you play with a pad**: Windows did not count DualSense or other
  pad input (read through SDL or HID) as activity, so after the display timeout it turned the screen (and a
  TV on it) off. larp now asks Windows to keep the display and the PC on while the game runs, as a video
  player does. `LARP_KEEP_AWAKE=0` turns this off.
* Menu hint line: `PS/F10 hide` (pad first, then keyboard, as the other hints).
* `late_off` / `LARP_LATE_OFF` (diagnostic only): turns parts of the late-settle mode off
  (`all`, or any of `fill`, `copy`, `refresh`, `fetch`). Leave it at `none`.

## Fixed (NVIDIA)

* **Blocky "mosaic" shadows and dark skin on later starts**: NVIDIA's driver gives static samplers their
  places in the order they are first asked for, and the pipeline cache kept those places, so on a start
  where the order differed, cached pipelines read through the wrong samplers. The title's 25 samplers are
  now made first, in a fixed order, right after the device, and every cached pipeline is named by its
  sampler places (ported from larp 1.2.4, #1554 / #1607).
* `game_taa = auto` is the package default: the game's own TAA is off while larp's upscaler runs. With
  `keep` an NVIDIA card shows a mosaic in the sun's shadows.
* Shader translation brought in line with larp 1.2.4 for 32-lane NVIDIA waves: its wave-wide rules, and
  the LDS reads of CS_GenerateShadowMasks, CS_GenerateShadowMasks_Raytraced, CS_TV_Tiled and
  TV_Tiled_LocalLights by lanes outside EXEC; a fallback for the stall guard.
* Settings menu: a value too long for its column (Frame generator) no longer runs into the next one.

## Fixed (from larp v1.2.5 and v1.2.6-rc.1)

* GPU: held queue waits and signals keep their fence alive, here also in larp-amd's late-settle line
  (#3033); readback seqlock race (#1774); sparse unmaps ordered after copy-queue writes (#2378); invalid
  enhanced barrier scopes widened (#2389); packed ray-tracing index buffers sized from all block records
  (#2282); `ResourceDesc1` layout (#1825); reallocated big blocks (#2537); input element offsets saturate
  (#3245); rectangle draws whose scratch size overflows refused (#2251); probe copy shape guard (#2154);
  empty buffer views left null without a warning (#2493); DRED page-fault addresses read correctly (#2484).
* Performance: redundant fixed-function state calls skipped (#1557).
* Audio: Opus decode skipped on an empty drain / FLUSH (#2036); XMA end-of-packet sentinel (#2428);
  spatial audio falls back to a working endpoint when Windows' spatial setup fails (#3179).
* Game: the title's watchdog is stopped before the image unloads (#2248), so Exit game closes cleanly.
* Loader and safety: replay TLS and snapshot slot guards (#2274); rel32 reach in the static-TLS patch
  (#2476); `clwb` loop emulation (#2288); a hook's lost return is logged before the process ends (#2470);
  UNC `file:` URLs refused in media (#2310); `..` in non-existing paths (#2317); stale `.tmp` cache files
  retried with a fresh name (#2161).
* Not taken: the present fast path (#1448) and skipping untouched command lists (#1230, opt-in upstream);
  the sampler-in-view-heap fix (#3196) and the range-allocator lock (#709), which larp-amd already has in
  its own form; keyboard-only and Streamline items.

## Notes

* Use the complete ZIP: `bin\victorylarp2077.exe` belongs to the `bin\shader-replace` of the same package.
* The program is now `bin\victorylarp2077.exe` (it was `larp.exe`). A Windows Graphics "High performance"
  choice or an NVIDIA Control Panel profile made for `larp.exe` has to be set again for the new name.
  Log lines and the `LARP_*` switches keep the larp name.
* **Shader rebuild: yes, once.** The cached pipelines are named differently now, so the first start
  builds them again (10–30 minutes). Later starts take seconds.
* Updating from larp-amd: copy your `data\` folder over (saves and settings). Your old `options.ini` is
  not needed; set `game_taa = auto` if you keep yours.
* If Steam runs with PlayStation controller support on, Steam may take the PS button for its own overlay.
* Tested on an NVIDIA GeForce RTX 3090 with a DualSense, as an Xbox Series X. The AMD fixes of larp-amd
  4.6 are kept unchanged, but this build has not been retested on an AMD card.

## Downloads

* `VIctoryLarp2077-1.0.zip`: the complete package (use this).
* `victorylarp2077.exe`: only for this same package.

SHA-256 of the zip: `b42eac2043f0baa017b07175eeeddbe351337afb36653bd7950fab474fd7216b`
SHA-256 of victorylarp2077.exe: `74fe646ae17c6e86bf7f21c1ddd57f75bfdf059b0985474a34a0a6d24e3ac662`
