# Which copy does a script's EquipItem put on when several copies of one weapon differ?

Priority: P2
Needs: a save (any) and a test script or the console; screenshots of the weapon in hand (a scope shows on the model).
Spec: #6145; docs/spec-notes/jip-get-no-unequip.md (scripted EquipItem)

NVForever now: a script's `UnequipItem <base>` remembers the mod flags of the copy it took off, and a later `EquipItem <base>` on the same actor puts on a carried copy with those mods; with none carried it takes any copy (plain ones first) (`fnv_sim::World::equip_scripted`) [hypothesis]. Before, a scripted EquipItem always took a plain copy first, so a handheld Pip-Boy mod that holsters the weapon by base form while the Pip-Boy is up handed the player a plain 9mm Pistol in place of the scoped one [observed: player report R-HEFZWT5W, the mod's script by `fnvtool script decompile`].

In the original, with the player carrying a plain 9mm Pistol and a 9mm Pistol with its scope mod:

1. Equip the scoped one from the Pip-Boy. Run `player.UnequipItem WeapNV9mmPistol 0 1`, then `player.EquipItem WeapNV9mmPistol 0 1`. Which copy is in hand?
2. The same with the copies picked up in the other order (scoped first, then plain).
3. Equip the plain one, run the same two lines. Which copy is in hand?
4. With nothing equipped (fists), run only `player.EquipItem WeapNV9mmPistol 0 1`. Which copy is in hand?

Report for each: which copy ends up equipped (scope on the model or not, and the Pip-Boy's row).

## Answer, 2026-12-06: NVForever differs

[observed: captures o36c_equip_6145 and o36g_equip2_6145, save nvfstrip; the scoped copy
made with JIP `SetEquippedWeaponModFlags 2`, copies equipped one by one with xNVSE
`GetInvRefsForItem` + `EquipMe`, read with `GetEquippedWeaponModFlags`]

1. Scoped in hand, then the two lines: the **plain** copy is in hand (flags 0).
2. The other order (scoped made first, plain added after): plain again. `GetInvRefsForItem`
   listed the plain copy first in every order tried, so this does not tell "plain first"
   from "first listed".
3. Plain in hand, the two lines: plain.
4. From fists, `EquipItem` alone: plain.

So the original does not give the scoped copy back. NVForever since #6145 does
(`fnv_sim::World::equip_scripted`, `last_worn_mods`). The engine should follow; this file
goes with that change.
