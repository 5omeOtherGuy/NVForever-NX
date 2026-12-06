# Does an actor whose patrol ends at a bench sit on it?

Priority: P3
Needs: a save near the Camp McCarran terminal (CampMCTermInt01) by day; console
`prid 000E8F64` then `getcurrentaipackage`, `getsitting`
Spec: #5912, [packages.md](../../spec-notes/packages.md) (Patrol)

Pvt. Christina Morales (`PrivateMoralesRef` 0x000E8F64) runs DefaultPatrolCasual
(0x00025482), located near her linked reference; her linked reference (XLKR) is
0x000FC46F, a placed VBench01 (FURN "Bench") with no patrol data (no XPRD idle time), and
it links nowhere, so her patrol has that one point and does not loop [documented:
`fnvtool esm decode` of FalloutNV.esm].

Ours (since #5912): she walks to the bench and sits on it, and stays until another package
takes over. Before, she stood beside it, as a patrol point used furniture only for its idle
time [observed: player report R-U9X24742, 0.9.0].

In the original, enter the terminal by day and watch her for a minute. Report:

- whether she sits on the bench, stands beside it, or walks off and back;
- `getsitting` with her picked (`prid 000E8F64`) and `getcurrentaipackage`;
- if she stands, whether she does so near the bench or somewhere else in the room.

If she stands, a patrol's last point without an idle time is only walked to, and the
change goes back (carry.rs `patrol_on`).
