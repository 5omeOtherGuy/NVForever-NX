# Does a menu a script shows and closes in the same frame ever draw?

Priority: P2
Needs: a save (any) and a test script (a quest script, or a token's script); screenshots.
Spec: #6144; `fnv_game::Game::drop_undrawn_menus` (crates/fnv-game/src/game.rs)

NVForever now: a script's `con_CloseAllMenus`, or JIP's `CloseActiveMenu`, drops the menus a script asked for that the engine has not drawn yet (ShowRepairMenu, ShowBarterMenu, ShowRecipeMenu, the casino games, Caravan), so a menu shown and closed in the same frame never draws [hypothesis]. A menu the engine already drew is left to it [design]. Before, the repair menu opened anyway: the "A Familiar Friend - Pip-Boy 2500" mod runs `player.ShowRepairMenu`, `player.EquipItem`, `con_CloseAllMenus` in one frame, and players saw a repair menu instead of the Pip-Boy [observed: player report R-7UHU2945, the mod's script by `fnvtool script decompile`].

In the original, from a script that runs once (one frame):

1. `player.ShowRepairMenu` then `con_CloseAllMenus`. Does the repair menu show, even for a frame? What does `MenuMode 1058` return in the next frame?
2. The same with `player.ShowBarterMenu` (or a merchant's `ShowBarterMenu`) then `con_CloseAllMenus`.
3. `player.ShowRepairMenu` then `CloseActiveMenu` (JIP LN). Does the repair menu show?
4. `player.ShowRepairMenu` in one frame and `con_CloseAllMenus` in the next. Does the menu close?

Report for each: whether the menu showed (a screenshot) and MenuMode of its code in the frame after.
