# How does the original play the CG02 BB gun's shot down the sights in first person?

Priority: P3
Needs: the console; any save outside; first person; a person at the keyboard; video
(60 fps if possible) or screenshots every tenth of a second through a shot
Spec: #4960, [animation.md](../../spec-notes/animation.md) §9.5 (the sights fire clips
move the gun)

`CG02WeapBBGun` 0x000C0327 ("BB Gun", `attack_anim` `AttackRight`) plays
`_1stperson\2hrattackrightis.kf` down the sights, and that clip works the lever: between
0.5 and 1.0 s after the shot it turns the gun up to 78° off the line of sight, moves
`Camera1st` about 10 units back and 4.6 to the left, and its first frame holds the gun
about 6 units right of where the sights hold (`2hraimis.kf`) has it [observed: the
files, animation.md §9.5]. The lootable BB gun, `WeapBBGun` 0x00004323, plays `Attack5`
(`2hrattack5is.kf`), which barely turns the gun.

Ours since #4960 [design]: with true iron sights on, the sights line up the gun as it is
held, and a shot's clip moves the gun, the arms and the camera node over that as the clip
says. So the gun tips through the lever stroke, it steps about 6 units right when the shot
starts and back when the clip ends, and the view pulls back from the arms during the
stroke. We assume the original shows the same blend of the same clips [hypothesis].
Before #4960 the sights held the gun on the eye all through the clip and turned the whole
arms rig the other way, so the right forearm and sleeve hung into the view from above.

In the original, run `player.additem 000C0327 1` and `player.additem 0002935B 50`, equip
the BB gun, and in first person hold Block (down the sights) and fire three times about
1.5 s apart, looking level. Then do the same from the hip. Repeat both with `WeapBBGun`
(`player.additem 00004323 1`) as the control. Report:

- whether the gun tips off the line of sight while the lever is worked, about how far,
  which way (barrel down, to the side, rolled), and when in the shot;
- whether the gun steps sideways when the shot starts and back at its end;
- whether the view moves back or sideways against the arms during the stroke, or stays
  fixed to them (does the view follow `Camera1st`'s move in a fire clip?);
- whether an arm, a hand or a sleeve comes in front of the view at any point.

Compare with NVForever's `sights-fire-bbgun` smoke scenario's stills, shot for shot.

**Partial answer, 2026-11-29: the control gun** [observed: the owner's recording of the
original, unmodded, about 100 s near Goodsprings, 800×452; frames read at 1, 4, 10 and 20
a second]. The recording is of the lootable BB gun, `WeapBBGun`, not `CG02WeapBBGun`. The
record wasn't named, so that is [hypothesis] from the timing: down the sights the ammo
count drops every 0.53–0.55 s (100 to 83 in 9.3 s). That is about `WeapBBGun`'s 1.54
shots a second (`Attack5`), far faster than `CG02WeapBBGun`'s 0.75. The gun also never
tips off the sights, which `2hrattackrightis.kf` would make it do.

- Down the sights the gun stays on the sights from shot to shot. The lever is worked
  with almost no motion of the gun: the view looks over the stock's butt, the left
  glove behind it and the right hand's fingers on top. Ours plays `2hrattack5is.kf` for
  this gun, which turns it 3.5° off its hold, and it too stays on the sights.
- The reload (`ReloadE`, both records) stands the gun muzzle up on the right. The left
  hand brings up a small red BB carton (about 1.5–2.0 s in) and pours at the top of the
  barrel (about 2.75 s), then the gun comes back down. Ours plays the same sequence at
  about the same times.
- Down the sights the original's hold puts the gun's butt nearer the eye than ours
  does. Ours is the true iron sights' line-up (`iron_sights.rs`), not this check's
  question.

Still open: everything asked above about `CG02WeapBBGun` 0x000C0327.
