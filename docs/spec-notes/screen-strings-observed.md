# On-screen strings seen in the running original (o39, 2026-12-03)

Under the rule of #5560 (LEGAL.md), a word the original shows that is not in the data files
may be used when it was seen on the original's screen in the running game. This page lists
what capture batch o39 saw. Each entry cites the private screenshot it was read from.
The pictures stay in the owner's private capture folder (`C:\fnv-private\capture\shots\`)
and are never committed.

How the shots were taken [observed]:
- `nvf_capture` jobs, run unattended by `tools/capture/capture_run.py` on the owner's install
  (xNVSE 6.4.9, game 1.4.0.525, English, 1280 × 720 window).
- Saves `nvftest` (Goodsprings, day 12) and `nvfBoone` (Boone hired).
- `{"screenshot": label}` steps, with the window kept in front.
- Nothing was read out of `FalloutNV.exe` or its string tables. Each string below is what
  the picture shows.

Cite an entry as `[observed: screen-strings-observed.md, <shot>]`.

## Sneak words

Shown at the top centre while the player sneaks.

| Word | Colour | Situation | Shot |
|---|---|---|---|
| `[HIDDEN]` | HUD colour | alone, or 5,000 units from the mole rat after a while | `o39f_hud_words3.081.sneak_alone_04`, `.103.sneak_away_45` |
| `[DETECTED]` | HUD colour | 400 units in front of a Goodsprings settler, no hostility | `o39f_hud_words3.111.sneak_settler_01` |
| `[CAUTION]` | red | moved 5,000 units away from a mole rat that was in combat with the player, about 10 s later | `o39f_hud_words3.095.sneak_away_10` |
| `[DANGER]` | red | a mole rat in combat with the player, 500 units off | `o39f_hud_words3.086.sneak_hostile_03` |

## HUD messages (top left)

| Text | When | Shot |
|---|---|---|
| "Quest added" over the quest's name in capitals ("WHEEL OF FORTUNE") | `StartQuest VMS44` + `SetObjectiveDisplayed VMS44 10 1`; it showed about 16 s later, queued behind other messages | `o39d_hud_words2.029.quest_done_020` |
| "You have discovered" over the place's name in capitals ("NEIL'S SHACK") | `player.MoveTo` onto `NeilsShackMapMarker` | `o39a_hud_words.025.discover_20` |

## Companion wheel (`nvfBoone`, menu 1075)

The title "Companion Commands" is always shown. The word for a segment appears in the box
under the title while the pointer is over that segment (placed with JIP `SetCursorPos`):

| Word | Shot (`o39g_wheel_hover.<step>.wheel_NN`) |
|---|---|
| "Be Aggressive" | `.019.wheel_02` |
| "Use Stimpak", with "HP 230/230" and "Stimpak 9" under the centre | `.025.wheel_04` |
| "Wait Here" | `.028.wheel_05` |
| "Talk To" | `.031.wheel_06` |
| "Back Up" | `.043.wheel_10` |
| "Keep Distance" | `.046.wheel_11` |
| "Open Inventory", with "Wg 17/145" under the centre | `.049.wheel_12` |
| "Use Melee", with the weapon's name under the centre | `.052.wheel_13` |

## Pip-Boy STATS page

The Status page's top bar reads `LVL`, `HP`, `AP` and `XP` with their values. Its side tabs
read `CND`, `RAD` and `EFF`. The bottom row reads "Status — S.P.E.C.I.A.L. — Skills — Perks —
General". The buttons read STATS, ITEMS and DATA. Shot: `o39c_menus.007.pipboy_a`.

## Pause menu

Items, top to bottom: Continue, Save, Load, Settings, Help, Quit. MCM adds "Mod
Configuration" above them. Shot: `o39c_menus.017.pause_a`.

## Key hints

The level-up menu writes its keyboard hints as the key's letter followed by `)`, after the
word: "Reset R)" and "Done A)". Shot: `o39i_quest_target.068.fp_target_01`.

## Not seen yet

- **"Quest completed".** `CompleteQuest VMS44` and `SetStage VMS57 100` (a Complete Quest
  stage) showed only the "Questin' Mark" challenge message in 40 s of shots. Completing
  VMS57 also opened the level-up menu.
- **The quit question.** JIP `ClickMenuButton` on the pause menu's Quit
  (`StartMenu/NOGLOW_BRANCH/main_container/lb_item_hotrect:0`) closed the game straight
  away, with no question on screen. Keyboard taps (Up, Enter) did not move the menu.
- **The fast-travel question and its refusals.** Not tried: it needs a click on the
  Pip-Boy map.
- **The Living Anatomy target line and the activation prompt.** In first person (F key),
  turning the player with `SetAngle` after `MoveTo` never put the crosshair on the
  settler (runs o39h–o39k), so no shot shows either.
- **The Pip-Boy ITEMS columns (`WG`, `VAL`, `DAM`, …).** Not tried: the page buttons did not
  answer key taps.

- **"Quest added", a second time.** In run o39k, `StartQuest VMS44` showed no message in
  40 s, so the console route is not reliable.

The desktop's own notifications (a chat app's pop-ups) appear in some shots, because the
picture is copied from the screen. Those shots are not cited.

Shots of anything in this list taken by hand in the original can be added here the same way.
