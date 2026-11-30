# How fast does the player move in the original with a weapon out, walking and running?

Priority: P3
Needs: the observer, unattended (capture job `mv_weapon_speeds`, save `nvfdoc`: a new character in Doc Mitchell's house), or a person at the keyboard recording a video
Spec: #4941, [animation.md](../../spec-notes/animation.md) §9.2 and §9.5, [physics.md](../../spec-notes/physics.md) §6.3

In first person ours steps more slowly than the original with the 9mm Pistol out: 1.68 dips a
second walking and 2.38 running, against the original's 1.94 and 2.81-2.91 [observed: #4941,
videos of the original 2026-11-28 and our motion trace]. Ours plays the first-person movement
clips at the ground speed over the clips' root speed, and moves at 86.8 units/s walking and 344
running whatever is out (0.9 of the run with a two-handed weapon, `fMove2HBigPenalty`)
[observed: physics.md §6.3, measured with nothing out]. No clip's stride gives the original's
figures at those speeds (animation.md §9.2), and FalloutNV.esm has no setting for a faster
speed with a weapon out [observed: its `fMove*` settings]. So either the original moves faster
with a pistol out (about 100 walking and 405 running would fit), or it times its bob another
way [hypothesis]. The speeds tell which.

- Set-up: god mode and AI detection off, Always Run on, on the flat ground north of Doc
  Mitchell's house ((-72400, 4100), heading north).
- The add-ons' intro message boxes open after the front door on a new character and pause
  the game until closed [observed: the owner's first run of the job, 2026-11-29]: the job
  closes them (`CloseAllMenus`) and closes menus again before each stretch; by hand, close
  them first. A stretch whose `menu` reads 1, or whose clock stands still, is void.
- For each of: the pistol equipped but holstered; the 9mm Pistol out (`000E3778`); the Varmint
  Rifle out (`0007EA24`); fists raised; fists raised and blocking (walking forward only); the
  pistol out with the left leg crippled (`player.DamageAV LeftMobilityCondition 100`, walking
  and running forward only): log `GetPos X` and `Y` and the time every frame for 1.5 s walking
  forward, walking back and walking right (the Run key held), and running forward.
- Report: each stretch's speed in units a second (from 0.3 s in to the end), and whether
  `IsWeaponOut` read 1 where a weapon should be out.
- By hand, without the plugin: at the spot, open the console, `player.GetPos Y`, close it, hold
  the keys for about 8 s while recording the screen, then `player.GetPos Y` again. The speed is
  the distance over the time between the first and last frames of movement in the video.
- Footsteps [observed: the reporter, by ear, from the videos of #4941, 2026-11-29]: the
  original's footstep sounds keep time with the dips, and both get faster with a crippled leg;
  each footstep falls where the sideways sway turns back.
