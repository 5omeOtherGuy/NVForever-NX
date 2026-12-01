# Automated FPS benchmarking

[design, #4973] Benchmark mode runs a scripted free camera through stock locations or a
user-authored route. The benchmark driver starts one fresh desktop engine process per
preset and scene, in preset order and then scene order. Each process loads its own world
and builds the requested graphics pipelines before the measured route. On-disk shader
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
nvforever --benchmark-compare bench-a/benchmark.json bench-b/benchmark.json
```

- [design] `default` and `all` select the same five scenes in the order below. Each ID
  also selects one scene. A `.toml` or `.json` argument loads a camera-path file.
- [design] Built-in scenes use `FalloutNV.esm` and the base-game archives, including
  `Update.bsa` when installed. Loose replacements, additional masters, mod layers and
  custom archive lists are ignored. Custom routes use the usual plugin and asset options.
- [design] `--benchmark-presets` accepts `vanilla` and `enhanced` in the supplied order.
  The single-preset default is vanilla. Use `--graphics enhanced` to choose one preset,
  and the regular `--upscaler` and `--upscaler-quality` flags to control upscaling
  for the invocation. The driver forces uncapped presentation and disables frame generation.
  Sun shadows use Quality unless an explicit shadow option is given.
  The Strip enables Performance lamp shadows unless a lamp-shadow mode is given.
  Hoover Vista also enables volumetric clouds in its enhanced run.
- [design] Hour, weather and elapsed game days come from the path. Weather rolls use
  the engine's fixed default weather seed, as do random Base Object Swapper rules
  on custom routes. Free-camera controls and the advancing sky
  clock stay inactive. By default, the world draws without actors or NPC packages.
  `--benchmark-actors` adds placed actors and NPC packages at a fixed game hour.
  This measures the explorer's NPC update work. Scripts, player input and a loaded
  player character are outside its scope. `--fps` can add the performance overlay.
- [design] `--benchmark-out` names a new directory. If omitted, the engine chooses a
  directory under `benchmarks` in the engine home. Reports are written only after all
  scenes succeed. Completed individual captures remain as dot-prefixed JSON files
  if an invocation stops midway. Closing a scene window before capture fails the run.
- [design] `--benchmark-screenshots` saves a PNG per scene and preset, at the last key
  after timing ends. Capture is optional and outside the measured interval.

| Scene | Environment | Workload |
| --- | --- | --- |
| `goodsprings-day` | Goodsprings at noon | Doc Mitchell's hill, the Prospector Saloon, and the Mojave horizon |
| `strip-night` | The Strip at 22:00 | Signs, casino lights, emissive and reflective materials |
| `mojave-stream` | The Mojave roads around Freeside | Cell crossings, near and distant geometry, streaming hitches |
| `saloon-interior` | The Prospector Saloon | An aisle sweep across clutter, fixtures and interior lighting |
| `hoover-vista` | Hoover Dam and Lake Mead | Water, sky and distant canyon terrain |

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
have their own rig population.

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
and the complete path takes 0.1–300 seconds.

## Report schema 1

[design] `benchmark.md` is the summary. `benchmark.json` contains `schema_version`,
engine version and checkout revision (or the frame-telemetry revision availability
reason), stock/custom selection, actor mode, weather seed and ordered `presets`. Each
preset has pooled `overall` frame statistics and ordered `scenes`. Each scene records
the exact `path`, `load_s`, `warmup_s`, `conditions`, `stats`, `frames` and `gpu_samples`.
Conditions include the CPU and adapter, driver and backend, physical resolution, Bevy
window present-mode setting, loaded plugin names, graphics features, MSAA, FOV, stream
radius and requested and observed upscaler. An Auto present mode describes the
engine's request to the driver.

[design] Load time starts at child entry and ends when the starting streamer settles and
generated terrain has no pending work. The camera stays at the first key for at least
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
driver/OS cache state are outside the comparability check.
