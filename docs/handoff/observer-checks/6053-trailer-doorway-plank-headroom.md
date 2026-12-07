# Does the player walk out of Ranger Station Charlie's mobile home over the plank in its doorway?

Priority: P3
Needs: unattended; any save that can travel to Ranger Station Charlie (`nvfstrip`);
position samples every loop (or video) while walking out; `tgm` keeps the run safe.
Spec: #6053; the answer goes into docs/spec-notes/physics.md (§6.9, steps and headroom).

**What NVForever does** [observed: `fnvtool phys walk`, FalloutNV.esm, the player's
parameters (height 128.9, step height 24, slope limit 47), 2026-12-05]. In the mobile home
`MobileHomeASNV` 0x000BB9A2 the plank `WoodPlanksGroup01` 0x000CD1B0 (scale 0.61, tilted
10° and 14°) pokes into the doorway: its top end lies 19 units above the trailer's floor
(6864 on a floor of 6845), right under the door's header. The headroom over the floor near
the header is 136–160 units [observed: vertical rays]. The character steps onto the
plank's end and its head then meets the header's lower edge (about 6990), so it slides
along the frame and stops. Walking straight out (heading 135) and 15° either side from 17
points along the doorway, 40 units inside, 4 of 51 walks get out. A character 124 tall
gets out from 24 of 51 (120 tall: 23). The player's height is measured: the head stops
130.0–130.5 below a ceiling (physics.md, "Capsule height", capture `pc_head`). So by the
measured numbers the doorway is a few units too low once the plank lifts the player. Yet a
player reached the inside (report R-22GG9Q8X).

**Steps in the original.**
1. `player.setpos` inside the trailer at (4176, -49106, 6845), facing the doorway
   (heading 135), standing (not sneaking).
2. Walk straight out, holding forward, for 3 s. Repeat from 40 units further along the
   doorway on each side (about (4146, -49164) and (4188, -49121)), then running.
3. Repeat sneaking.

**Report**, for each walk: whether the player gets out; the GetPos z every loop while
under the header (does the player rise onto the plank's end at 6864, stop rising lower,
or dip?); where the player stops if blocked. A walk in from outside over the plank, the
way the reporter came in, is useful too.
