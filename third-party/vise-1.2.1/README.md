# VISE 1.2.1 (MIT, letilav0)

`menu_bridge.luau` is VISE 1.2.1's `scripts/lib/menu_bridge.luau`, unchanged: the menu library
VISE gives Luau scripts. The runner's Luau host (`apps/larp/src/mods/luau.rs`) hands it to a
script that asks `require("menu_bridge")` and has no copy of its own. `LICENSE` is VISE's.

`lib/` is the rest of VISE 1.2.1's `scripts/lib`, unchanged (its `.luau` modules; not
`ui_kit_atlas.png`, a picture for VISE's native game UI, which the runner does not have). The
host hands each to a script that `require`s it and has no module of that name in its own `lib`,
as VISE gives mods its library (`world_nav`, `vise_helpers`, `game_ui` and the rest).
Source: https://github.com/letilav0/VISE
