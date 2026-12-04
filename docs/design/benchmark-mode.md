# Automated FPS benchmarking

[design, #4973] Benchmark mode runs a scripted free camera through stock locations or a
user-authored route. The benchmark driver starts one fresh desktop engine process per
preset and scene, in preset order and then scene order. Each process loads its own world
and builds the requested graphics pipelines before the measured route.
`--benchmark-process shared` runs each preset's world routes in one process instead
([Shared process](#shared-process)). `--benchmark-settings stored` adds the player's
stored Graphics and Display rows to the look ([Stored settings](#stored-settings)),
`--benchmark-quality` the game folder's quality preset ([Quality presets](#quality-presets)).
Every
scene process draws a small performance overlay, the frame rate and a frame-time graph
([Overlay](#overlay)). On-disk shader
and terrain caches, the OS file cache, driver state and machine load can vary across runs.
Keep the same machine, display mode, graphics flags and cache conditions when comparing
builds. Two runs show observed variance.

## Run it

```text
nvforever --benchmark default --benchmark-out bench-a --size 1920x1080
nvforever --benchmark strip-night --benchmark-screenshots --benchmark-out strip
nvforever --benchmark all --benchmark-presets vanilla,enhanced --benchmark-out presets
nvforever --benchmark ttw --benchmark-out capital
nvforever --benchmark torture --benchmark-screenshots --benchmark-out stress
nvforever --benchmark my-route.toml --benchmark-actors --benchmark-out route
nvforever --benchmark all --benchmark-process shared --benchmark-out one-process
nvforever --benchmark default --benchmark-upload
nvforever --benchmark all --benchmark-settings stored --benchmark-out my-settings
nvforever --benchmark default --benchmark-presets vanilla,enhanced --benchmark-quality low --benchmark-out low
nvforever --benchmark default --benchmark-overlay off --benchmark-out no-overlay
nvforever --benchmark-compare bench-a/benchmark.json bench-b/benchmark.json
```

- [design] `default` and `all` select the same eight scenes in the order below (stock
  suite version 2, #5421). Each ID also selects one scene. A `.toml` or `.json` argument
  loads a camera-path file, and `custom` the scenes of the scene folder
  ([Scene files](#scene-files)).
- [design] Built-in scenes use `FalloutNV.esm` and the base-game archives, including
  `Update.bsa` when installed. Loose replacements, additional masters, mod layers and
  custom archive lists are ignored. Custom routes use the usual plugin and asset options.
- [design] `--benchmark-presets` accepts `vanilla` and `enhanced` in the supplied order.
  The single-preset default is vanilla. Use `--graphics enhanced` to choose one preset,
  and the regular `--upscaler` and `--upscaler-quality` flags to control upscaling
  for the invocation. The driver forces uncapped presentation and disables frame generation.
  Sun shadows use Quality unless an explicit shadow option is given, as the play mode
  starts them.
  The Strip enables Performance lamp shadows unless a lamp-shadow mode is given.
  Hoover Vista also enables volumetric clouds in its enhanced run. Those two choices
  are the default `--benchmark-settings flags` run's; a stored run keeps the player's rows
  ([Stored settings](#stored-settings)).
- [design] Hour, weather and elapsed game days come from the path. Weather rolls use
  the engine's fixed default weather seed, as do random Base Object Swapper rules
  on custom routes. Free-camera controls and the advancing sky
  clock stay inactive. By default, the world draws without actors or NPC packages.
  `--benchmark-actors` adds placed actors and NPC packages at a fixed game hour.
  This measures the explorer's NPC update work. Scripts, player input and a loaded
  player character are outside its scope. A battle scene always has actors and runs the
  play mode, whatever `--benchmark-actors` says ([Battle scenes](#battle-scenes)). The
  performance overlay is drawn in every scene, whatever `--fps` says ([Overlay](#overlay)).
- [design] `--benchmark-out` names a new directory. If omitted, the engine chooses a
  directory under `benchmarks` in the engine home. Reports are written only after all
  scenes succeed. Completed individual captures remain as dot-prefixed JSON files
  if an invocation stops midway. Closing a scene window before capture fails the run.
- [design] `--benchmark-screenshots` saves a PNG per scene and preset, at the last key
  after timing ends. Capture is optional and outside the measured interval. The picture
  leaves out the performance overlay ([Overlay](#overlay)).
- [design, #5090] `--benchmark-upload` sends the finished result once to NVForever's
  report server after `benchmark complete`: written first to the engine home's
  `reports/pending` folder, then sent, never during the measurement. It needs reports
  turned on (Settings > Gameplay > Bug Reports; the result carries the install ID). Without
  them the run still completes, prints `benchmark upload: not sent: uploads need reports
  turned on ...` and writes or sends nothing. What is sent (the run, each scene's
  conditions and statistics, a frame-time histogram and GPU pass medians; not the frames),
  where it may go and what happens to a result the server did not take:
  docs/design/player-reports.md §3.4. Results are private; there is no public page.

| Scene | Environment | Workload |
| --- | --- | --- |
| `goodsprings-day` | Goodsprings at noon | Doc Mitchell's hill, the Prospector Saloon, and the Mojave horizon |
| `strip-night` | The Strip at 22:00 | Signs, casino lights, emissive and reflective materials |
| `mojave-stream` | The Mojave roads around Freeside | Cell crossings, near and distant geometry, streaming hitches |
| `saloon-interior` | The Prospector Saloon | An aisle sweep across clutter, fixtures and interior lighting |
| `hoover-vista` | Hoover Dam and Lake Mead | Water, sky and distant canyon terrain |
| `lake-mead-water` | West Lake Mead at 10:00, from Boulder Beach north-east over open water | Water reflections and waves across most of the picture, the shores and Fortification Hill behind |
| `tops-casino` | The Tops casino floor at 21:00 | A heavy interior: the aisle between the gaming tables, then along the second hall, among about 1,600 references and 80 lights |
| `battle-goodsprings` | Goodsprings at noon, 25 NCR troopers against 25 Legion recruits | A battle in the play mode: AI, combat, projectiles, melee and ragdolls ([Battle scenes](#battle-scenes)) |

[design, #5421] The routes' places: Lake Mead's keys fly 400–550 units over the water,
which covers the landscape of every cell they cross [observed: `fnvtool world cells` and
`world heights` on `FalloutNV.esm`, water height 2600 in cells (14, 10) to (15, 13), their
landscape at most 2352]; the Tops' keys are 176–196 units over its gaming floor, between
the table columns and then the slot-machine rows [observed: `fnvtool world refs --cell
TOPSCasino`: 1,579 references, 80 lights, tables at z 8063–8065;
docs/spec-notes/benchmark-route-validation.md]; the battle's sides stand 2,000 units apart
on the open ground by the town's road where the stress battle stages its fight
(`tools/stress/stress/battle.py`, `CENTRE`).
The three routes were checked in screenshots [observed: 2026-12-04, notes in
docs/spec-notes/benchmark-route-validation.md]; the battle's camera arcs south of the fight
with every key turned to its centre, so the fighters stay in view.

[design, #5421] The stock suite has a version: version 1 was the first five scenes,
version 2 (since #5421) the eight above. A run of `default`, `all` or one stock scene
records it in the report (`suite_version`) and `benchmark.md` names it in its first line
(`Engine … · actors off · stock suite 2`). A report written before the field, of stock
scenes that are all version 1's, reads as version 1. `--benchmark-compare` refuses two
reports of different versions before any other check: `benchmark reports come from
different versions of the stock suite (1 and 2): their scenes differ, so compare runs of
the same version`. It does so for a single scene too, though its route may be the same in
both, so a result is always read against the suite it was measured with. TTW, torture,
scene files and the scene folder have no version. Changing the stock suite means a new
version: the scene ids of each version are pinned in a test (`path.rs` `STOCK_SUITES`).

### From the launcher

[design, #5085] The launcher's Benchmark page starts this driver; the engine is unchanged. A
press of Run is `--benchmark default` and, when `TaleOfTwoWastelands.esm` and `Fallout3.esm` are both on in
the load order, then `--benchmark ttw` as a second invocation, each with `--benchmark-out` naming a new folder under the home's
`benchmarks` and no `--data`. The second starts only after the first wrote its report. Two
kinds of run:

- Fixed look: `--benchmark-presets vanilla` or `enhanced`, in the default `--size` window,
  with `--benchmark-quality` and the page's Quality choice ([Quality presets](#quality-presets)):
  one selectable per preset file the game folder has (Low, Medium, High, Very High; the test
  aid's folder when the launcher's environment sets it, as the driver it starts reads), High by
  default, else the nearest below, else Very High. Not the player's own Quality row: the fixed
  look is the same on every PC. Steam Deck is not offered. Without any of the files the page
  has no Quality choice, says so, and the run gets no `--benchmark-quality`. The driver's
  `benchmark: quality preset <name> from <folder>` line is a notice to the page, not a reason.
- My settings: `--benchmark-settings stored` ([Stored settings](#stored-settings)) plus the
  window the player plays in, which a stored run does not read from the INI: `--window
  borderless` when `[Settings] borderless` is on, else `--size` from the window part of
  `[Settings] resolution`, else the default window. A non-desktop full-screen size cannot be
  given (borderless ignores `--size`).

With "Send the result" ticked (shown only with reports on), every run of the press also
gets `--benchmark-upload`, and the page shows each run's `benchmark upload: …` line with its
result. The page shows the newest report's `benchmark.md` (docs/design/launcher.md, "Benchmark").

## Shared process

[design, #5085] `--benchmark-process fresh` (the default) starts one engine process per
preset and scene, as above. `--benchmark-process shared` starts one per preset, which
runs all of the preset's world routes in order (stock, TTW or a custom file). Torture
scenes and `--benchmark-actors` keep one process per scene: torture switches world
streaming off and installs its own rigs, and actors build the start worldspace's
residents and navmesh once. The driver says so on its output when it falls back.
A battle scene never shares a process: it runs alone in a play-mode process of its own
([Battle scenes](#battle-scenes)), and the world routes on either side of it share as
asked, so a shared stock run is two processes a preset (the seven world routes, then
`battle-goodsprings`). The driver says `benchmark: battle scenes run one process each, in
the play mode, with actors whatever --benchmark-actors says`.
Before the window opens, the process checks every scene it will run: worldspace, start
cell, exterior keys and the sky its hour and weather make, so a bad later route fails
the run before anything is measured. A sky or generated-terrain job that still cannot be
built when a later scene goes in fails the run, as it fails a fresh process's start.

[design] Between two scenes a black full-window cover goes up and stays for two drawn
frames, as the play mode's loading screen does before a door travel. The next scene then
goes in through door travel's reset (`worldspace::switch_to`, then `world::travel`),
also when it is in the same worldspace. The cover comes down when the scene's cells are
loaded, before warm-up, so warm-up shows the scene as a fresh process does and no
measured frame contains the cover. Warm-up waits for two render frames of the scene
itself, counted from its travel, before the pipeline gate can end it.

| State | Between scenes |
| --- | --- |
| Loaded, spawning and dying cells, fades, interior or exterior, arrival cell | Dropped by `world::travel`; streaming loads the scene's cells around the camera |
| Interior lighting and grade, distant LOD on or off | Set by `world::travel` |
| Worldspace grid and persistent references | Indexed again for the scene's worldspace |
| Distant LOD and generated terrain | A new LOD state and terrain job; loading waits for it as at the start |
| Distant water | Dropped |
| Sky entities | Spawned again |
| Sky clock, day and weather | A new sky from the scene's hour, day and weather with the fixed weather seed, so the rolls match a fresh process. Shadows, grade, fog and the plugin INI settings stay; the previous scene's clock and weather do not |
| The Strip's lamp shadows, Hoover Vista's clouds | Set for the scene and undone for the next |
| Camera | Posed at the scene's first key |
| Frames, GPU samples, conditions | Started afresh |
| Render pipelines | Kept; warm-up still waits for the pipeline gate, over the scene's own frames |
| Model, texture and terrain caches, read-ahead | Kept |

[design] Kept caches are what makes a shared run differ from a fresh one: later scenes
can find assets of earlier ones already loaded, GPU and process memory are higher, and
on a card near its memory budget that can change what is drawn. Scene order matters for
the same reason. Each scene's conditions record `process` (`fresh` or `shared`) and
`ordinal`, its place among the scenes its process ran (always 0 when fresh). A shared
run of one scene runs as a fresh one does and is recorded as `fresh`. The comparison
accepts only equal conditions, so a shared run of several scenes never compares against
a fresh one. For scenes after the first, `load_s` runs from the travel to the settled streamer
and finished terrain job, not from process start. Fresh stays the default until a
measured run puts shared scenes inside the spread of two fresh runs.

[observed 2026-12-01: this change at cb199af2c, release build, Ryzen 9 7945HX3D and
GeForce RTX 5070 Ti (Vulkan), 1280x720, `--benchmark all`, vanilla, two fresh and two
shared runs alternated] It does not yet. Median frame time, the two fresh runs and then
the two shared: the first scene, Goodsprings, 2.41 and 2.53 against 2.45 and 2.70 ms (the
means 0.10 apart, the fresh runs 0.12); the Strip 1.99 and 2.03 against 2.22 and 2.46; the
Mojave roads 2.32 and 2.70 against 2.71 and 2.76 (the means 0.23 apart, the fresh runs
0.38); the saloon 1.88 and 2.10 against 2.44 and 2.40; Hoover Dam 1.84 and 1.92 against
2.27 and 2.22. So the Strip, the saloon and Hoover Dam were slower shared by more than
their two fresh runs differ, and Goodsprings and the Mojave roads were not.
Entities, loaded cells and every GPU pass's time were the same in both modes; the
difference is the render thread's time a frame (the saloon 1.60 ms in the first fresh run,
2.13 and 2.10 shared), with GPU memory at 1,714 to 2,226 MiB in later shared scenes against 665 to 1,434
fresh. The frame here is held by the processor at about 2 ms, so 0.4 ms shows; where the
GPU holds the frame it may not [hypothesis]. What the render thread still carries after a
travel is not traced.

## Battle scenes

[design, #5421] A scene with a `battle` table ([Scene files](#scene-files)) stages a fight
and measures it. Combat, detection and the actors' AI run only in the play mode, so a
battle scene's process is a play-mode one, alone in its process, with actors on whatever
`--benchmark-actors` says (the report's `actors` stays that option, for the other routes).
What the job sets in that process:

| What | How |
| --- | --- |
| The player | Stands at the battle's `player` spot (else 1,500 units behind the first key), put on the ground there; god mode on, so a stray shot changes nothing |
| The view | The free camera (the console's `tfc`), held by the benchmark: each frame it takes the route's pose, and keys and mouse move nothing (input is held for the whole run). The player is seen from outside, out of the picture |
| Detection, HUD, messages | Nobody detects the player (`tdetect`'s state), the HUD is hidden (`tm`'s state), no message boxes. The game's own states, not the test aids, which the driver strips |
| Clock and sky | The game clock starts at the scene's hour and runs for the AI; the sky stays at that hour and weather |
| The player's home | No save of any kind (every autosave off, no saves folder) and nothing written into the player's `NVForever.ini` or mods folder; the INI is read only as every benchmark reads it ([Stored settings](#stored-settings)), and the process creates only the home's logs and cache folders |

[design, #5421] The staging, on the first frame of warm-up, once the cells are loaded:
each side's fighters are put down in a block of rows 140 units apart, across the way to
the other sides' centre (25 fighters: five rows of five), on the loaded ground, as
PlaceAtMe places them, and each is set on the nearest fighter of another side
(StartCombat). Every fighter's spot needs loaded ground,
and cells load around the player, so the player's spot belongs near the fight. The
actors' AI is then held (`tai`'s state) until measuring starts, so every run measures
from the same point of the fight while warm-up builds the fighters' pipelines. A side
whose base does not resolve, is no NPC or creature, is a leveled list or takes its
fighters from one fails the scene before anything is placed (`battle side 1: LvlNCRTrooper
takes its fighters from the leveled list VarNCRTrooper; give a fixed NPC or creature so
every run stages the same fighters`); a scene-folder scene is skipped instead
([Scene files](#scene-files)).

[design, #5421] The process logs the staging and both tallies:

```text
benchmark battle: side 1 VNCRWastelandMaleTrooper (0x00166CCE): 25 of 25 placed around (-69375, 4800): 0xFF000000..0xFF000018
benchmark battle: 2 sides, 50 fighters, 50 set on the nearest enemy
benchmark battle: actors' AI held until measuring starts
benchmark battle: actors' AI released; measuring starts with side 1 25 of 25, side 2 25 of 25 standing
benchmark battle: measuring ends with side 1 25 of 25, side 2 22 of 25 standing, 0 others in combat
```

[design, #5421] What repeats and what does not: the same scene file and load order stage
the same fighters in every run (created references take the next free FormIDs in order,
and an actor's leveled item picks follow its reference, `fnv_sim::leveled`), which the
report's `fighters_digest` shows. The fight itself varies with frame pacing, so how many
stand at the end differs from run to run; it is reported, never compared. There is no
seed to set: nothing in the staging takes one.

[observed: 2026-12-02, three runs of the battle-goodsprings staging and route from a test
scene file on the dev PC, before it was a stock scene] All three staged 25 of 25 a side
with the same digest (`77498032e3b3c097`), measuring started with all 50 standing, and
fighters died within the measured 20 s. Only the Legion side lost any: 18, 22 and 19 of 25
stood at the end, the NCR side 25 every time, and no resident joined. So the fight is
one-sided over the measured window; whether that changes the load it makes is not
measured [hypothesis].

## Overlay

[design: #5086] Every scene process (world routes, TTW, torture, custom routes; fresh or
shared; flags or stored settings) draws the performance overlay (`perf_overlay/`) at the top
right with two rows: the frame rate row (frames a second and the mean frame time of the
last half second, the 1% low of the last 10 s) and the frame-time graph (the last 5 s as a
line). It does so whatever `--fps` and the player's settings say: a benchmark registers
none of the settings page's Frame rate counter rows (not with `--benchmark-settings stored`
either: [Stored settings](#stored-settings)), and `benchmark::install` sets the overlay over
the one `--fps` would give. The process logs `benchmark: performance overlay on (frame rate,
frame-time graph)`.

[design: #5086] No CPU, GPU, VRAM, RAM, frame split, loaded or upscaling row. The usage
sampler thread (PDH on Windows, `/proc`, NVML or DRM on Linux) starts only once a CPU, GPU
or RAM row shows, so no benchmark runs it, and the frame split's clock is the report's own
(`tick` takes it every frame for the main and render times), which a second reader would
empty. CPU and GPU timings on the overlay are a later part of #5086.

[design: #5086] It is shown from the first frame, loading and warm-up included, and stays
up over the measured frames, for three reasons: the UI and text pipelines it needs are built
during warm-up, where the pipeline gate waits for them, not on a measured frame; its first
readings and the graph's 5 s are already filled when measuring starts; and nothing switches
on or off inside the measured interval. It is a live view: the report's statistics are the
measured frames, not the overlay's readings. Between the scenes of a shared process the
black cover hides it; without `--benchmark-screenshots` its readings carry over, so the 1% low
shown early in the next scene's warm-up still holds the travel's frames for up to 10 s (the
display only); with them, the hide for the capture starts the readings afresh. The
screenshots of `--benchmark-screenshots` leave it out: after the drain, one frame is drawn
with the overlay hidden, then the capture is taken, then it shows again for the next scene.

[design: #5086] Comparability: each scene's conditions record `overlay`, whether it was
drawn over the measured frames. A report written before the field loads as `false` (also
one made with `--fps` then, which drew the play mode's five rows), so `--benchmark-compare`
refuses to pair it with a run that draws the overlay, as it refuses any change of
conditions. `--benchmark-overlay off` draws without the overlay, even with `--fps`, for
measuring what it costs on one build; the process logs `benchmark: performance overlay off
(--benchmark-overlay off)` and `benchmark.md` says `Drawn without the performance overlay
(--benchmark-overlay off).` The upload sends `overlay` with the other conditions. The
launcher never passes the option.

[hypothesis] What it costs: every frame the UI pass draws a few quads and glyphs, and twice
a second the panel is set again (its text nodes despawned and spawned) and the graph's image
rewritten and uploaded. Little GPU work; the render thread's UI extraction and the
relayout are processor work, which shows most where the processor holds the frame (about 2
ms on the Ryzen 9 7945HX3D and RTX 5070 Ti in [Shared process](#shared-process), where 0.1
ms is 5 %).

[observed: 2026-12-02, the Radeon 780M laptop (Ryzen 7 8845HS), this branch's build,
`--benchmark default --size 1280x720`, overlay on and off alternated, three runs each] No cost
outside the run-to-run spread: the medians of the five scenes' medians (stock suite 1) sum to 73.18 ms with
the overlay and 74.61 ms without (-1.9 %), and every scene's difference (-7.1 % to +1.9 %) is
smaller than the spread of its three runs on one side (Goodsprings without the overlay: 14.67
to 17.18 ms). That machine is held by its GPU at 12 to 18 ms a frame; a PC held by its
processor at about 2 ms is not measured, so the comparability rule above stays. Two reports
of one side cannot be told apart from the other side's by `--benchmark-compare`, which refuses
the pair: their `benchmark.md` tables are compared by hand.

## Stored settings

[design, #5085, #5229] `--benchmark-settings flags` (the default) draws with the preset
and the command line alone; no `NVForever.ini` is read, as before the option existed. The
one difference: each scene logs `benchmark <id>: multisampling Nx, settings from the
command line` (a stored run's says `settings stored (N rows)`).
`--benchmark-settings stored` measures the game as the player has set it up: each engine
process registers the renderer's settings rows and applies the values stored in
`[Settings]` of the player's `NVForever.ini` (the engine home's, or `NVFOREVER_HOME`'s) over
the preset, by the rows' own rules, as the play mode's start does (`apply_stored`). The
rows that are decided before the renderer exists (authored materials and their
reflections, physical lighting, subsurface scattering, the upscaler, occlusion culling)
are read at that point too, as in the game. The driver names the file on its output.

[design] A row the INI lacks starts where a player's game starts it when the INI is silent:
the preset's state (vanilla unless `--benchmark-presets` or `--graphics` names another, as
the play mode's default look is vanilla) and the command line's, with the sun's shadows on
at Quality as `--play` starts them. When the INI holds none of the rows the run reads (no
file, an empty one, or one with other keys only, such as the `[Game]` section the start's
setup writes into a new home) the run is still valid: it is a fresh install's settings,
every row at that start state. The driver names the file it will read and cannot tell yet
(`graphics and display settings from <path> (read only; a fresh install's where it holds
none)`); each process judges from the text it read, not from whether the file exists, and
logs `a fresh install's settings: <path> holds none of the N graphics and display rows`,
the report records `no_stored_rows` and `benchmark.md` says the rows are a fresh install's.
Two such runs with the same rows compare, whether the file was missing or held no rows.

[design] What is read: every row the settings page shows on its Graphics or Display tab
(`nvf_settings_layout::SECTIONS`), but those listed below. The INI's text is cut to those
rows (and the Upscaler row's older key, `fsr-upscaling`) before any row reads it, so a row
another module registers in every run (the player reports' rows, HDR output) never takes a
stored value. A switch given on the benchmark's command line keeps its state over the
INI's, as in any measured run (#1382): `--msaa 8` wins over a stored `anti-aliasing=Off`,
and `--graphics enhanced` over every row a look sets (`--benchmark-presets` is no such switch).

| Left out | Why |
| --- | --- |
| Quality preset | It reads the rows it covers and sets none at the start; its Steam Deck first start writes the INI |
| Head tracking, feet follow the ground, sky follows the game clock | Animation and the clock, not the picture; a benchmark's clock stands still |
| Head tracking, feet follow the ground with `--benchmark-actors` | They cost processor time there, and keep the command line's state (`--no-head-tracking`, `--no-foot-ik`) |
| Monitor, resolution, full screen, split layout, HDR output | The window is the benchmark's own (`--size`) |
| Display sync, frame rate limit | Every benchmark presents its frames uncapped |
| Physics rate | The play mode's physics, which a benchmark does not run |
| Frame generation, generated frames | Every benchmark draws without generated frames |
| The Interface and Colours rows | What a benchmark does not draw |
| The performance overlay's rows | A benchmark draws its own overlay, whatever they say ([Overlay](#overlay)) |

The list is `settings.rs` `BENCHMARK_ABSENT`; a test keeps every Graphics and Display row
either read or on it with its reason.

[design] What stays forced in both modes: uncapped presentation, no frame generation,
no sound, music or voice, the path's hour, weather, day and weather seed, the
performance overlay's frame rate row and graph (unless `--benchmark-overlay off`) and
the stock scenes' load order. Both modes start the sun's shadows at Quality, as the play
mode does; a stored Sun shadows row then sets them like any row. What a stored run does not
force: the Strip's Performance lamp shadows and Hoover Vista's enhanced clouds. The
player's ALCS and Volumetric clouds rows stand instead, for every scene; in a shared
process no scene sets a choice of its own. Torture scenes bring their own graphics and
refuse `--benchmark-settings stored`.

[design] The file is only read. Each engine process the benchmark starts reads it once,
when it starts, and then lets it go (`nvf_play::settings::setup_rows_only`): nothing in
those processes can write it, and the page's other files (the launcher's
`settings-menu.json`, the key bindings) are not touched. The driver process is as before:
without `--data` it can store a chosen game folder in the INI, as any start can. The
field of view is not a Graphics or Display row and keeps the command line's. The CPU
placement is decided before the rows, in both modes: in the player's own home it keeps the
command line's (the driver's measuring aid makes the process unattended); with
`NVFOREVER_HOME` set it reads `cpu-cache-placement` from that home's INI, as any
unattended run there does.

[design] Each scene's conditions record `settings`: every row the run read, as the INI
keeps it (`"anti-aliasing": "Off"`), after it was applied; the process logs the same list
once. A flags run records no `settings` (as every report written before the field), so the
comparison never pairs a stored run with a flags run, nor two stored runs whose rows
differ, nor a fresh install's run with one that read stored rows. `benchmark.md` says when a run
used stored rows, or a fresh install's.

## Quality presets

[design: #5085] `--benchmark-quality low|medium|high|very-high|steam-deck` (`veryhigh` is
taken for `very-high`) measures the game at one of the install's quality presets, the
settings page's Quality row (docs/spec-notes/quality-presets.md): Low, Medium, High and
Very High from the game folder's own `low.ini`, `medium.ini`, `high.ini` and
`VeryHigh.ini`, and Steam Deck, High's file with Sun shadows and Smooth terrain off. One
preset a run; it applies over every look of `--benchmark-presets` (or `--graphics`), in
every scene process, so `--benchmark-presets vanilla,enhanced --benchmark-quality low`
measures both looks at Low. A list of presets in one run is not offered: each would need
its own name in the report.

[design: #5085] What a preset sets is what the Quality row sets in the game, the same
rows: Shadow distance, Sun shadows, Shadow filtering, the actor, object, item and grass
distances, Mirrored reflections and Light glow from the file's keys, and Smooth terrain
(Off at Low, Medium and Steam Deck, 4 x 4 at High and Very High), each through the row's own
setter. Nothing else: the files' other keys stay unused as in the game (multisampling among
them: a preset keeps the look's anti-aliasing, 4x by default, until the maintainer decides
#1966's question), and so do the upscaler, the effects and every row no preset names. A
Steam Deck's first start also turns on SMAA (`take_deck_settings`); `--benchmark-quality
steam-deck` does not, and no command-line switch sets SMAA (`--msaa` sets multisampling, 1 for
off), so a benchmark run does not reproduce a Deck's anti-aliasing. The
preset's Smooth terrain is this run's: it is set before the run's landscape smoothing is
fixed, so the process logs `quality presets: Low: Smooth terrain Off, for this run` and
then the `terrain:` line of the surface it draws.

[design: #5085] Where the files come from: the driver reads them from the game folder (the
install's root, `--data`'s parent), or the test aid `NVF_PLAY_TEST_QUALITY_PRESETS`'s folder
in the driver's own environment, before anything is written, and refuses a preset whose
file is missing or unreadable (`benchmark: --benchmark-quality medium: medium.ini not found
in <folder>`; Steam Deck needs `high.ini`) or sets no row. Other problems of the files print
as `warning: quality presets: ...`, as the game logs them. It prints `benchmark: quality
preset Low from <folder>` and hands the preset's name and folder to every scene process in
its job (the scene processes run without any `NVF_PLAY_TEST_*` variable, so they could not
see the test aid's folder); each reads the files again as the game does.

[design: #5085] How a scene process applies it: it registers the same Graphics and Display
rows as a stored run, with no `NVForever.ini` at all (`settings.rs`
`register_for_benchmark_quality`): none is read, none can be written. At `PostStartup` it
sets the preset's rows (`quality::apply_preset`) and logs `benchmark: quality preset Low:
N rows: key=value, ...`, each row as the INI would keep it. A row whose switch is given on
the benchmark's command line keeps the command line's state, the rule of every measured run
(#1382): `--no-sun-shadows` or `--smooth-terrain 2x2` win over the preset's row, logged
`benchmark: quality Low: sun-shadows kept from the command line`, and recorded with that
state. The look's own per-scene choices stay as in a flags run (the Strip's Performance lamp
shadows, Hoover Vista's enhanced clouds): no preset row is among them. The sun's shadows
start at Quality as in every benchmark and the preset's Sun shadows row then sets them.

[design: #5085] Refused: with `--benchmark-settings stored` (`--benchmark-quality sets the
quality rows itself and --benchmark-settings stored reads the player's own: give one of
them`: the stored rows may already hold a preset, and mixing them would measure neither),
and with torture scenes, which bring their own graphics.

[design: #5085] The report: each scene's conditions record `quality`, the preset's name as
the Quality row shows it (`"Very High"`) and its rows as drawn (`"sun-shadows": "Off"`), not
the folder. A run without the option records none, as every report written before it, so
such reports still compare with each other. `--benchmark-compare` refuses two reports of
different presets, or one with and one without, with its own line (`vanilla / goodsprings-day:
quality Low against High`), and the same preset with other rows (an edited preset file, or a
row kept from the command line). `benchmark.md` gets a line `Quality: Low (the quality
preset's 10 rows over the look, listed in benchmark.json)`. The upload sends `quality` with
the other conditions, with no code of its own. The launcher's Benchmark page does not offer
the choice yet: it comes with the page (#5388) in a later change.

## Optional suites

[design] `--benchmark ttw` selects the three routes below. Each scene can also
be selected by ID. TTW uses the regular load order, including an explicitly
supplied `--plugins` list or a Mod Organizer 2 profile. Both `Fallout3.esm`
and `TaleOfTwoWastelands.esm` must resolve in the selected load order. If either
is absent, the run succeeds with a skip reason in the log and reports. This
check runs before mounting the scene's archives or starting a renderer.

| Scene | Route |
| --- | --- |
| `ttw-megaton-night` | A 22:00 sweep over the crater with Performance lamp shadows by default |
| `ttw-dc-ruins` | The Mall at 20:00 from the Monument side toward the Capitol |
| `ttw-capital-stream` | A multi-cell flight from Springvale past Megaton toward the Super-Duper Mart |

[design] `--benchmark torture` selects four constructed arenas. Scene IDs can
also be selected individually. The arena uses procedural geometry and suppresses
ordinary world streaming. It uses the normal renderer, GPU telemetry and stock
water and sky where needed. The load order stays base-game-only.

| Scene | Workload |
| --- | --- |
| `torture-lights` | 64 overlapping animated point lights, eight with shadow maps, and 64 spheres with varied roughness and metalness |
| `torture-geometry` | 1,024 mesh instances across 64 materials and 324 two-joint skinned rigs |
| `torture-overdraw` | 96 blended sheets, a reflective pool and the engine's volumetric clouds and air lighting enabled |
| `torture-physics` | 1,152 dynamic rigid bodies inside fixed colliders. Each measured frame advances one 1/60-second Rapier step. The pile resets every 180 steps |

[design] Torture reports include a scene `workload` descriptor with the counts.
Physics frames also include `physics_step_ms` when a preceding solver step
was sampled. Measured time is still wall-clock time. Simulation advances by a
fixed amount each step, so the amount of simulated time depends on frame rate.
`--benchmark-actors` applies to the regular and TTW routes. Torture scenes
have their own rig population, and battle scenes always have actors
([Battle scenes](#battle-scenes)).

## Camera path schema 1

[design] Both formats use a top-level `schema_version` integer and a `scenes` array.
This TOML example has one scene.

```toml
schema_version = 1

[[scenes]]
id = "my-view"
world = "WastelandNV"
cell = "Goodsprings"
hour = 12.0
weather = "NVWastelandClear"
day = 1.0
warmup_secs = 8.0
waypoints = [
  { x = -72650.0, y = 2150.0, z = 9210.0, yaw = 92.0, pitch = -17.0, duration_secs = 0.0 },
  { x = -69750.0, y = 2220.0, z = 8890.0, yaw = 46.0, pitch = -15.0, duration_secs = 6.0 },
]
```

[design] `world`, `cell` and `weather` accept the game identifiers used by the existing
world and weather flags. Exterior keys must land in cells present in that worldspace.
An interior route stays in its named cell. Coordinates are in game units with Z up
and specify the camera's eye. Yaw is a compass heading in degrees in `[0, 360)`.
Pitch is in degrees in `[-89, 89]` and negative looks down. Each key's `duration_secs`
is the travel time from the preceding key. The first key takes zero seconds. Cubic
smoothstep eases position and angles at every key and yaw follows the shorter arc.
The camera uses the monotonic real clock. Author paths whose segments clear the
terrain and structures. The camera has no collision or automatic waypoint correction.

[design] Scene IDs start with a lowercase ASCII letter and contain up to 48 lowercase
ASCII letters, digits or hyphens. A file can have 1–32 unique scenes and 2–128 keys per
scene. Warmup accepts 0–120 seconds, individual travel steps take 0.01–300 seconds,
and the complete path takes 0.1–300 seconds. A scene may also stage a battle (an optional
`battle` table, #5421); a file without one reads and writes as before. Every field, with
an example of both kinds: [Scene files](#scene-files).

## Scene files

[design, #5421, #5088] A reference for writing your own benchmark scenes: a route for the
camera to fly, and if you like a battle for it to watch. A scene file is a camera-path
schema 1 file, `.toml` or `.json`, the same format as the stock scenes
(`engine/nvforever/src/benchmark/vanilla.toml`).

### Where they go and how to run them

- **One file, by its path**: `nvforever --benchmark my-scenes.toml` runs every scene in it.
- **The scene folder**: put files in `benchmark-scenes` in NVForever's home
  (`Documents\My Games\NVForever\benchmark-scenes\` on Windows, or under `NVFOREVER_HOME`;
  docs/design/install-layout.md). Make the folder yourself: the engine only reads it and
  never creates or writes it. `nvforever --benchmark custom` runs every valid scene of
  every file there, files in name order (whatever their case), scenes in file order; the
  driver says `benchmark: N scene(s) from the scene folder (a.toml, b.toml); scenes the
  load order cannot run are skipped`. `nvforever --benchmark my-view` runs the folder's
  scene `my-view` alone, when no built-in scene has that id.
- **Your load order**: scene files are custom routes, so they use the regular load order
  and mods (plugins, Mod Organizer 2, mod layers), unlike the stock scenes. A scene may
  name a modded worldspace, cell, weather or NPC.
- **What is skipped, each said in one line**: a file that does not read, parse or pass the
  checks below (`benchmark: b.toml: skipped: <why>`); a scene whose id is a built-in
  scene's (stock, TTW, torture) or a selection's word (`default`, `all`, `torture`, `ttw`,
  `custom`), so a built-in id always means the built-in scene; a scene whose id an earlier
  file already has; any scene after the 32nd. No valid scene at all: `custom` fails with
  `no valid scene files in <folder>`.
- **Scenes the load order cannot run** (a missing worldspace, cell, weather or battle base,
  a leveled base): a folder scene is skipped with `benchmark: <id> skipped. <why>` and listed
  in the report's `skipped`; the other scenes still run. Folder scenes always run one
  process each, so one bad scene stops nothing else. A run with a skipped scene does not
  compare. A file given by its path fails the run instead.
- **Reports**: a folder run's `benchmark.json` lists the files' names (`scene_files`, names
  only) and `benchmark.md` says `Scenes from the scene folder: a.toml, b.toml`. Scene
  files have no stock suite version.

### Fields

| Field | What | Allowed |
| --- | --- | --- |
| `schema_version` | The file's format | `1` |
| `id` | The scene's name in reports and on the command line | 1–48 characters of `a-z`, `0-9` and `-`, starting with a letter; unique in the file |
| `world` | The worldspace, by Editor ID (`WastelandNV`, `TheStripWorldNew`) | One the load order has; for an interior, name the worldspace it belongs to |
| `cell` | Where the scene starts: a cell's Editor ID, interior or exterior, or an exterior grid `x,y` | One the load order has, in `world` when exterior |
| `hour` | The hour of the day, held for the whole scene | 0 to under 24 |
| `weather` | The weather, by Editor ID (`NVWastelandClear`) | One the load order has |
| `day` | Game days passed when the scene starts | 0 or more |
| `warmup_secs` | Seconds at the first key before measuring, after loading | 0–120 |
| `waypoints` | The camera's keys, in order | 2–128; the whole path 0.1–300 s |
| `x`, `y`, `z` | A key's eye position in game units, Z up | Within ±10,000,000; outdoors, inside the worldspace's mapped cells |
| `yaw` | A key's compass heading in degrees, 0 = north, clockwise | 0 to under 360 |
| `pitch` | A key's pitch in degrees; negative looks down | −89 to 89 |
| `duration_secs` | Seconds of travel from the key before | 0 for the first key, 0.01–300 after |
| `battle` | A battle to stage ([Battle scenes](#battle-scenes)); leave it out for a plain route | Exterior scenes only |
| `battle.sides` | The sides, each `{ base, count, x, y }` | 2–4 sides, at most 128 fighters in all |
| `base` | The side's fighters: an NPC or creature by Editor ID, or its load-order FormID `0x…` | A fixed NPC or creature, not a leveled list nor one whose template takes its fighters from a leveled list |
| `count` | Fighters on the side | 1–64 |
| `x`, `y` (side) | Where the middle of the side's front row stands, game units; the rows face the other sides | Inside the worldspace's mapped cells, on loaded ground (near the player) |
| `battle.player` | Where the player stands, `{ x, y }`, out of the picture | Optional (default: 1,500 units behind the first key); keep it near the fight, since cells load around the player |

The camera eases in and out of every key and turns the short way round; it has no
collision, so keep the path clear of terrain, walls and furniture yourself, and check it
with `--benchmark-screenshots` (the picture is the last key). Unknown fields are refused
(a misspelt field fails the file rather than being ignored).

### An example: a route and a battle

```toml
schema_version = 1

# A plain route: the camera flies down the road into Goodsprings.
[[scenes]]
id = "goodsprings-road"
world = "WastelandNV"
cell = "Goodsprings"
hour = 17.5
weather = "NVWastelandClear"
day = 1.0
warmup_secs = 8.0
waypoints = [
  { x = -72650, y = 2150, z = 9210, yaw = 92, pitch = -17, duration_secs = 0 },
  { x = -69750, y = 2220, z = 8890, yaw = 46, pitch = -15, duration_secs = 6 },
  { x = -68100, y = 2250, z = 9400, yaw = 78, pitch = -9, duration_secs = 6 },
]

# A battle: ten NCR troopers against ten Legion recruits, watched from the same road.
[[scenes]]
id = "goodsprings-skirmish"
world = "WastelandNV"
cell = "Goodsprings"
hour = 12.0
weather = "NVWastelandClear"
day = 1.0
warmup_secs = 12.0
waypoints = [
  { x = -72650, y = 2150, z = 9210, yaw = 92, pitch = -17, duration_secs = 0 },
  { x = -69750, y = 2220, z = 8890, yaw = 46, pitch = -15, duration_secs = 10 },
]

[scenes.battle]
player = { x = -68375, y = 2800 }
sides = [
  { base = "VNCRWastelandMaleTrooper", count = 10, x = -69375, y = 4800 },
  { base = "VLegionaryWastelandRecruit", count = 10, x = -67375, y = 4800 },
]
```

A battle scene's report adds a `battle` entry to the scene (below) and a `## Battles`
table to `benchmark.md`: per side the base, how many were asked for and placed, and how
many stood when measuring started and ended. The same file and load order stage the same
fighters every run (the `fighters_digest`); how the fight goes varies from run to run, so
`--benchmark-compare` compares the frame times and prints the outcomes beside them, and
refuses two runs that staged different fighters.

Left out for now: actions during a scene (opening a menu, firing, a console command); they
stay open on #5088.

## Report schema 1

[design] `benchmark.md` is the summary (with a `## Battles` table when a battle scene ran).
`benchmark.json` contains `schema_version`,
engine version and checkout revision (or the frame-telemetry revision availability
reason), stock/custom selection, actor mode, weather seed and ordered `presets`. Each
preset has pooled `overall` frame statistics and ordered `scenes`. Each scene records
the exact `path`, `load_s`, `warmup_s`, `conditions`, `stats`, `frames` and `gpu_samples`.
Conditions include the CPU and adapter, driver and backend, physical resolution, Bevy
window present-mode setting, loaded plugin names, graphics features, MSAA, FOV, stream
radius, requested and observed upscaler, drawn lamp-shadow mode, and the process mode
and ordinal ([Shared process](#shared-process)); reports written before those two
fields existed load as `fresh` and 0. A run with stored settings adds `settings`, the
rows it read ([Stored settings](#stored-settings)); without it the run was a flags run.
`overlay` says whether the performance overlay was drawn ([Overlay](#overlay)); reports
written before the field load as `false`. A run with `--benchmark-quality` adds `quality`,
the preset and its rows ([Quality presets](#quality-presets)); without it no preset was
applied.
An Auto present mode describes the engine's request to the driver.

[design, #5421, #5088] Fields added since, all optional so older reports still load:
`suite_version` at the root, the stock suite's version for a stock run (absent for TTW,
torture and scene files; an older stock report of version 1's scenes reads as 1, see the
scene table above); `scene_files` at the root, the scene folder's file names a run's
scenes came from ([Scene files](#scene-files)); and in a battle scene, `battle`:

```json
"battle": {
  "sides": [
    { "base": "VNCRWastelandMaleTrooper", "form": "0x00166CCE", "asked": 25, "placed": 25,
      "standing_at_start": 25, "standing_at_end": 25 },
    { "base": "VLegionaryWastelandRecruit", "form": "0x0016573C", "asked": 25, "placed": 25,
      "standing_at_start": 25, "standing_at_end": 19 }
  ],
  "fighters_digest": "77498032e3b3c097",
  "others_in_combat": 0
}
```

`base` is the side as the scene names it and `form` what it resolved to in the load order;
`standing_at_start` and `standing_at_end` count the side's fighters alive when measuring
started and ended; `fighters_digest` is a digest of the placed fighters in order (each
one's reference and base), equal when two runs staged the same fighters;
`others_in_combat` counts actors not placed by the battle that were fighting when
measuring ended. The upload does not send `battle`, `suite_version` or `scene_files` yet:
whether the results server takes fields `nvf-benchmark/1` does not name is still to be
confirmed, and the stock suite carries a battle, so every upload would include it.

[design] Load time starts at child entry (in a shared process, at the travel into the
scene) and ends when the streamer settles and generated terrain has no pending work. The camera stays at the first key for at least
the requested warmup, until the render pipeline gate reports no pending work.
The benchmark then measures whole update-to-update monotonic intervals, including a
possible final interval that crosses the nominal path endpoint. Only those intervals
contribute to steady-state stats, and mid-route streaming hitches stay in the sample.
An empty interval, failed child or start-loading timeout fails the invocation.

[design] `frames[].duration_ns` is the raw cadence. Mean FPS is 1,000 divided by mean
milliseconds. The median uses the middle value or the mean of the two middle values.
p95 and p99 use nearest rank. Each low is the mean of the slowest
`max(1, floor(N / 100))` or `max(1, floor(N / 1000))` durations, also expressed as
reciprocal FPS. Hitch counts use strict cutoffs of 33.3 ms and 50 ms. Overall statistics
pool the raw frame intervals for a preset.

[design] Main and render wall times reuse the performance overlay's schedule spans.
The render span includes surface wait, which is also given separately. A missing
reading is null. Cell and entity counts are snapshots. GPU memory uses the latest
engine-tracked VRAM reading in MiB, which can be reused across consecutive frames.
GPU samples are asynchronous and carry the encoder recording offset in nanoseconds
from the measurement start. They include the encoder timestamp envelope and
individual top-level pass intervals when supported. Benchmark mode enables timestamps
while leaving pipeline-statistics counters disabled. Nested or overlapping GPU spans
must not be added to calculate wall time. The drain window allows some late samples
to arrive. A missing or delayed sample does not invalidate the cadence.

[design] The comparison command aligns rows by preset and scene ID and accepts only
matching paths and recorded run conditions. It prints before/after FPS and deltas in
FPS, FPS percentage, p99 and both lows. The table is descriptive. Build and
driver/OS cache state are outside the comparability check. Two reports of different
stock suite versions are refused first, with their own line (above); a battle scene must
have staged the same fighters in both (bases, counts placed and digest), and its outcomes
are printed below the table, never compared.
