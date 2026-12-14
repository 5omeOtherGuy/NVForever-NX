# nvforever switch (experimental)

> **Native Switch Rendering Pipeline (`5omeOtherGuy/NVForever-NX`, branch `native-switch-pipeline`):**
> The direct `deko3d` renderer (`nvf_switch_render` + `engine/nvforever/src/switch_native/`) built on top of Laurence's Block 1–2 `nvforever-switch` base (`8ac63bb5b`) is now implemented and verified in Eden (0 runtime shader compiles, 19 PC-precompiled UAM `.dksh` shaders, full 3D world + terrain + actors + UI/Pip-Boy, never yet tested on real Switch hardware).
> **For AI agents and contributors:** start with [`HANDOFF.md`](HANDOFF.md) for the consolidated branch map, strict Switch-vs-Eden separation, measured results, traps & dead ends, build recipes, and prioritized next steps.

An experimental build of the NVForever Switch port, kept apart from the main port so the two can
be tested side by side. It lives in the **`nvforever-switch`** branch of
[Lau5555/NVForever-NX](https://github.com/Lau5555/NVForever-NX) and installs to its own SD folder,
`sdmc:/switch/nvforever-switch/`, with the title **«nvforever switch»**.

> **Status: experimental, nothing is drawn yet.** This build is for measuring and debugging, not
> for playing. For the port that reaches the main menu, see [`../README.md`](../README.md)
> (branch `switch-deko3d`).

> No game data is included. To run it you need your own legal copy of Fallout: New Vegas, read
> from `sdmc:/switch/fnv-game-link/Data`.

## The goal

The main port (`switch-deko3d`) draws through Bevy's renderer, wgpu and the `wgpu_deko3d`
backend. On the console it runs at about 3–4 FPS after loading. The GPU takes only 13–17 ms per
frame, so the CPU is what limits it:
- extracting the world to the render world;
- binning;
- wgpu's per-entity command queue (924 mesh entities in Goodsprings);
- shaders compiled on the console.

**nvforever switch** keeps NVForever's simulation on Bevy's ECS exactly as it is. It replaces the
drawing with **its own renderer on deko3d**:
- no `bevy_render`, no wgpu, no naga;
- shaders compiled to `.dksh` on the PC at build time, never on the console;
- the world read directly from the ECS (`Mesh3d`, `GlobalTransform`, `ViewVisibility` and the
  materials).

The plan goes one change and one measurement at a time. It is in [`PLAN.md`](PLAN.md), in
Spanish:

| Block | What | Status |
|---|---|---|
| 1 | **Simulation only** (`NVF_SWITCH_HEADLESS=1`): the `RenderPlugin` starts with no backend, to measure what a frame costs without drawing | ✅ **29.5 ms of work per frame** with the save loaded (about 34 FPS); details in `PLAN.md` |
| 2 | **Present**: open deko3d and a swapchain, clear to a color each frame | ⛔ |
| 3 | **Static world, one texture**: meshes + transforms + base texture, one fixed shader, the game's camera | ⛔ |
| 4 | **Per-cell batches**: a cell's static geometry merged per texture and alpha mode | ⛔ |
| 5 | Actors (skinning), terrain, trees and grass | ⛔ |
| 6+ | Water, sky, glow, UI (`bevy_ui`, egui) | ⛔ |

## The builds

Three NROs of NVForever are tested on the same console. Each one has its own branch, SD folder and
HOME icon, so none of them touches the others' saves or settings.

| Build (HOME title) | Branch | SD folder | What it is | Option in the map |
|---|---|---|---|---|
| **NVForever (deko3d)** | `switch-deko3d` | `sdmc:/switch/nvforever-dk3d/` | The main port: NVForever's simulation and Bevy's full renderer, through wgpu and the `wgpu_deko3d` backend. It reaches the main menu and the world at about 3–4 FPS. | A |
| **nvforever B** | `nvforever-b` | `sdmc:/switch/nvforever-b/` | `switch-deko3d` plus three community pull requests (#2, #5 and #6, by 5omeOtherGuy), merged to test them on the console before they go to the main port. | A, with fixes under test |
| **nvforever switch** | `nvforever-switch` | `sdmc:/switch/nvforever-switch/` | This one: the same simulation with its own deko3d renderer instead of Bevy's. Experimental: it doesn't draw anything yet. | C |

The three read the same game data from `sdmc:/switch/fnv-game-link/Data`, and each takes its
folder from the NRO's path.

## Map of the options for NVForever on the Switch

From the most conservative to the most radical:

```
                        NVForever on the Switch
                                │
          ┌─────────────────────┼──────────────────────┬──────────────────────┐
          A                     B                      C                      D
   Full Bevy               Bevy + own             Bevy without its       New Vitas
   (today's port,          shortcuts in the       renderer + own         ported to the
    optimized)             renderer               deko3d renderer        Switch (another engine)
          │                     │                      │                      │
   NVForever sim           NVForever sim          NVForever sim          New Vitas' own sim
   Bevy/wgpu render        Bevy/wgpu render       new renderer           (on NVForever)
   → deko3d                + own pass for static  (deko3d directly)      vitaGL render
                           meshes merged per cell                        → mesa GL
                                                                         → deko3d later
```

| | A. Optimize today's port | B. Bevy + shortcuts | C. Own renderer | D. New Vitas on the Switch |
|---|---|---|---|---|
| **What changes** | Allocator, shaders, settings, shadows | One pass of our own for static geometry; the rest stays in Bevy | All of Bevy's renderer comes out (231 files) | Render backend and `sys.rs` |
| **Effort** | Low, days | Medium, weeks | High, months | Medium, weeks |
| **Risk** | Low | Medium | High: a long time without a complete picture | Medium: depends on what it's missing |
| **FPS ceiling** | ~10–15 | ~20–30 | 30+ | 30+ |
| **Visual quality** | NVForever's | NVForever's | Starts low and goes up step by step | The Vita's, to improve |
| **Simulation** | Full NVForever | Full NVForever | Full NVForever | New Vitas' |
| **Following upstream** | Easy | Easy | Hard | Follow New Vitas instead |

The ceilings are estimates. Only A has been measured: 3–6 FPS in the world. Today the bottleneck
is Bevy's per-object CPU work and shaders compiled on the console.

**A step shared by all of them:** measure the simulation alone, drawing nothing. That is block 1
of this build. It is cheap, and if it costs more than 33 ms per frame, no renderer can reach
30 FPS until the simulation itself gets faster.

**How they can follow one another:**

```
today ──► A (ongoing) ──► measure the simulation alone (block 1 here)
                                        │
                     ┌──────────────────┴─────────────────┐
              simulation < 20 ms                    simulation > 30 ms
                     │                                    │
              B (own static pass)                   optimize the simulation
                     │                              (or D, which is already light)
        does it reach 25–30 FPS?
           │           │
          yes          no ──► C (own renderer, with what B taught)
           │
        stay with B

   in parallel, without blocking anything: D as a prototype (how fast is the Switch with a light engine?)
```

**nvforever switch** starts on C so that it can be measured directly. Its blocks 3 and 4 (static
world and per-cell batches) are also what B needs, so the work carries over whichever way it goes.

## What New Vitas does about the same problems

[New Vitas](https://github.com/elpepi21/NVForever) (branch `newvitas-source`, read at `2346199f`) is
NVForever on the PS Vita. It doesn't use Bevy. It takes NVForever's game logic (`fnv-game`,
`fnv-sim`, `fnv-script`, `fnv-ai`) and format readers, and puts its own engine and renderer around
them. These are its answers to the problems we measured on the Switch:

| Our problem (measured) | What New Vitas does | Where | For us |
|---|---|---|---|
| **Minutes of startup**: `GameData::build` takes **475 s**, 315 s of it reading records, on its own thread while the game runs | Builds `FormStore`, `RefTable` and `GameData` on the PC and writes them to one file, `cooked/game.snap`. The console reads it in **14 s**, on a thread pinned to its own core, after boot. Sharing a core, it took 45 s instead of 13.5. | `src/gamelayer.rs`, cooker steps `logic` and `gamesnap` | **Yes, the biggest win.** See the plan below. |
| **CPU time of the simulation** | Runs `fnv_game::Game` directly, one step per frame: **2.6 ms on the Vita**, a slower CPU than the Switch's | `src/gamelayer.rs` | The game logic itself is cheap; what costs is everything Bevy does around it. This supports options C and D. |
| **Main thread mostly waiting** (`parking::park` 51 %, locks 13 %, joins 11 %) | One rayon worker pinned per core 1..3. The main thread stays alone on core 0, with the simulation and draw submission. | `src/jobs.rs`, `src/cpu.rs` | Yes: pin Bevy's threads to cores. NoXblivion found the same thing. |
| **924 mesh entities a frame** | Cooked cells: static geometry merged per texture, alpha mode and size tier. A worker reads a cell; the main thread uploads it under a per-frame time budget. Culled per batch. | `crates/nvv-render/src/cooked.rs` | Yes: block 4 here, and the basis of option B. |
| **Shaders compiled on the console** (up to 259 s each) | One shader in two variants, with and without `discard`. Opaque parts never use the one that can discard, because it turns off the GPU's hidden-surface removal. | `crates/nvv-render/src/lib.rs` | Yes, for this build's renderer (block 3). |
| **Slow textures** (`texture::read` 4.2 s in one hitch) | DXT with the whole mip chain in one allocation, already in the GPU's block order | `crates/nvv-render/src/gxm_tex.rs` | Yes: on deko3d, upload them already in the GPU's block-linear layout. |
| **newlib's `malloc`/`free`** | Not replaced; assets go to an arena of their own | `src/mem.rs` | Doesn't solve our allocator problem. |

The other startup readers run in parallel on the Bevy side, and a snapshot of the game data would
not cover them:

| Reader | Time |
|---|---|
| radio | 68 s |
| physics index | 83 s |
| music | 41 s |
| sound effects | 41 s |

### Plan: the game data cooked on the PC

The serializer is in the `newvitas-engine` branch of elpepi21/NVForever, New Vitas' own copy of
NVForever. Both projects are GPL-3, so the code can come over with credit. Steps:

1. Bring over the crates `fnv-snap` and `fnv-snap-derive`.
2. Add `#[derive(Snap)]` to about **180 types** in `fnv-sim`, `fnv-game`, `fnv-script`, `fnv-esm`,
   `fnv-ui` and others. Their NVForever copy is from a different date than ours (`5534c880`), and
   the format is tied to the exact build of the types. So the derives are applied by hand to our
   types, not by copying whole files.
3. Add an `fnvtool` command on the PC that builds the three structures and writes `game.snap`. The
   file is made from the game's data: it goes straight to the SD and never to a repository.
4. In `nvf-play/src/script.rs`: when `game.snap` exists, read it instead of building, on a thread
   pinned to its own core.

It is a block of its own on `switch-deko3d`, the main port, where it can be measured against the
475 s. The other two builds inherit it from there.

## What changes compared with `switch-deko3d`

The commits on top of `switch-deko3d` (`git log fork/switch-deko3d..nvforever-switch`):

| Commit | Change |
|---|---|
| `02e594502` | `NVF_SWITCH_HEADLESS=1`: `RenderPlugin` with `WgpuSettings { backends: None }`, so there is no render world and nothing is drawn |
| `e26dc29c6` | `PLAN.md`: the block plan and the table of materials the renderer has to read |
| `5d6565424` | The headless notice goes through `bevy::log` |
| `6f90d52e2` | Revert of the C `malloc`/`free` small-block cache (`--wrap _malloc_r/_free_r`): it ran out of memory on the console |
| `857fb141b`, `9e484a523`, `f7ac87552` | Block 1 diagnostics: each `AppExit`, what `app.run` and `run_with_args` return, the end of `Startup`, and a frame heartbeat, all written to `salida.txt` |

The CI workflow (`.github/workflows/switch.yml`) builds this branch too. It names the NRO
«nvforever switch» (`nacptool`).

## Getting the NRO

- **From CI:** open the `switch` workflow in Actions and pick the run for the `nvforever-switch`
  commit you want. Download the `nvforever-nro-<sha>` artifact. `nvforever-elf-<sha>` has the ELF
  with symbols, for crash addresses and the CPU profiler.
- **Building it yourself:** use the same steps as the main port ([`../README.md`](../README.md),
  «How to rebuild»), on a checkout of `nvforever-switch`.

## Installing it on the SD

```
sdmc:/switch/nvforever-switch/
├── nvforever.nro
├── schemas/            NVForever's schemas/ folder (same as the main port)
├── args.txt            the command line, one argument per line
├── entorno.txt         environment variables, KEY=VALUE per line (# for comments)
└── home/               created from the PC: saves/, logs/, cache/, mods/
sdmc:/switch/fnv-game-link/Data/   your game data
```

The NRO takes its folder from `argv[0]`. Each copy in another folder keeps its own home,
`args.txt`, `entorno.txt` and logs, so it does not touch the main port's
`sdmc:/switch/nvforever-dk3d/`.

`args.txt` example (loads a save directly):

```
--data
sdmc:/switch/fnv-game-link/Data
--play
--load
sdmc:/switch/nvforever-switch/home/saves/autosave.nvfsave
```

`entorno.txt` for block 1:

```
NVF_SWITCH_HEADLESS=1
NVF_PLAY_TEST_PROFILE=10
```

Remove `NVF_SWITCH_HEADLESS=1` to get the usual Bevy/wgpu renderer back in the same NRO.

**Launch it as an application**, not from the album applet: the engine needs about 3 GiB. One way
is a forwarder made with sphaira: Homebrew, X on the entry, «Install Forwarder». We used
**Address Space 39-bit** and left the other options at their defaults (3 CPU cores). Holding R on
a game also works.

## Block 1 result: the simulation alone (2026-12-10)

- **29.5 ms of work per frame** with the save loaded and the world running (about 34 FPS),
  steady for 5 minutes. There are spikes of 230–260 ms roughly once a minute.
- **Only about 3 ms of that is in named spans:**

  | Span | ms per frame |
  |---|---|
  | `phys::tick` | 0.98 |
  | `phys::player_move` | 0.49 |
  | `phys::world_step` | 0.33 |
  | `ai::think` | 0.30 |

  The other ~26 ms are Bevy's scheduler, the ECS and `malloc`.
- **Startup is far faster without drawing:**

  | Reader | Main port | This build, no render |
  |---|---|---|
  | `GameData::build` | 475 s | **80 s** |
  | radio | 68 s | 2.0 s |
  | physics index | 83 s | 2.6 s |
  | music | 41 s | 2.1 s |

  In the main port these readers compete for the CPU with shader compiles and 300 ms frames. So
  cooking the game data on the PC (`game.snap`) would save about 80 s, not 475.
- **What it means:** the simulation fits in 33 ms, so the plan goes on to block 2. The margin is
  small: to reach 30 FPS with drawing, the renderer has to run on its own thread, or those ~26 ms
  have to come down.

## Logs and diagnostics

| File | What |
|---|---|
| `log.txt` | The whole run: `entorno.txt` and arguments, engine log, and the `[Exit]` report on the heap when the process ends |
| `home/logs/nvforever-*.log`, `events-*.jsonl` | NVForever's own run log and events, one pair per run |
| `salida.txt` | Block 1 only: how far the headless run gets (`Startup` finished, frames, `AppExit`, return values) |

## Measurements so far (main port, same console)

- About **321–359 ms per frame** in Goodsprings with the cache off: 924 meshes, 337 visible. The
  GPU takes **16.7 ms**.
- **newlib's allocator is the CPU hot spot.** Of the main thread's running time, 33 % is in
  `_free_r` and 15 % in `_malloc_r`. One worker thread spends 54 % in `_free_r`.
- The main thread is busy only about 13.5 % of the time. The rest it waits:
  - `parking::park` 51 %
  - `svcArbitrateLock` 13 %
  - thread join 11 %
  - rayon 8 %
- **Fixed:** with HDR off, Bevy tonemaps in each material's shader and binds a 17th fragment
  sampler. deko3d allows 16. The port now keeps the `Hdr` camera on Horizon (`494ef2402` in
  `switch-deko3d`).
- **Tried and reverted:** a cache for C's `malloc`/`free` (`--wrap`). It ran out of memory,
  probably because aligned blocks from deko3d's `memalign` end up in the cache and are never
  merged back.

## Known issues

- **Without a render world, one startup system fails** (fixed for this build). Bevy only inserts
  `GlobalClusterSettings` when there is a render world, and NVForever's error handler treated the
  missing resource as fatal. The app ended about 80 s after launch, with nothing in the log. With
  `NVF_SWITCH_HEADLESS=1`, failing systems are now logged once each and skipped (`44f50cf94`).
- With `NVF_SWITCH_HEADLESS=1` the screen stays black even while the simulation runs. That is
  expected.
- Bevy logs `Sub app did not exist when trying to add extract_resource for ClearColor`. This is
  harmless with no render world.

## Credits and license

- [NVForever](https://github.com/LootJunkieAzza/NVForever) is GPL-3, and so is everything in this
  branch.
- [bevy-horizon](https://github.com/JohnUzoka/bevy-horizon) is MIT/Apache-2.0 and keeps its own
  licenses.
- The per-cell batching idea (block 4) comes from
  [New Vitas](https://github.com/elpepi21/NVForever) (GPL-3), NVForever's PS Vita port with its own
  renderer.

---

## Resumen en español

**nvforever switch** es un build experimental del port de NVForever a la Switch, en la rama
`nvforever-switch` y en su propia carpeta de la SD, `sdmc:/switch/nvforever-switch/`. La
simulación de NVForever queda igual, sobre el ECS de Bevy. El dibujo pasa de Bevy, wgpu y
`wgpu_deko3d` a un renderer propio sobre deko3d, con los shaders compilados en la PC.

En el port principal la CPU es el cuello de botella: unos 320–360 ms por frame contra 16,7 ms de
GPU, y el allocator de newlib es lo más caro.

Todavía no dibuja nada. El bloque 1 (`NVF_SWITCH_HEADLESS=1`, la simulación sola) dio **29,5 ms
por frame** con la partida cargada (unos 34 FPS). Sin render, el arranque también es mucho más
rápido: los datos del juego tardan 80 s en vez de 475. El plan completo está en
[`PLAN.md`](PLAN.md).

Hay tres builds en la consola, cada uno con su rama, su carpeta y su ícono:
- **NVForever (deko3d)**, rama `switch-deko3d`: el port principal, con el render de Bevy (opción A).
- **nvforever B**, rama `nvforever-b`: el principal más los PR #2, #5 y #6 de la comunidad, en
  prueba.
- **nvforever switch**, rama `nvforever-switch`: este, con renderer propio (opción C).

El mapa de opciones (A: optimizar lo de hoy, B: Bevy con un pase propio para lo estático,
C: renderer propio, D: New Vitas en la Switch) está arriba, en «Map of the options».

**Lo que se toma de New Vitas** (sección «What New Vitas does about the same problems»):
- **Los datos del juego cocinados en la PC** (`game.snap`). En el port principal, armarlos tarda
  475 s; sin render, 80 s; New Vitas lee lo mismo en 14 s. El plan para traerlo está ahí.
- **Los hilos fijos a núcleos**, con el principal solo en el núcleo 0.
- **Los lotes por celda.**
- **Un solo shader**, con y sin `discard`.
- **Las texturas ya en el formato de la GPU.**

Su lógica del juego sin Bevy corre en 2,6 ms por frame en la Vita: lo caro es lo que Bevy hace
encima.
