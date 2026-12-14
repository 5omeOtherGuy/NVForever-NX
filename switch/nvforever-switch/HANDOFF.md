# NVForever-NX Native Switch Pipeline — AI Agent Handoff

> **Audience:** AI coding agents and contributors picking up NVForever on Nintendo Switch.
> **Last verified:** 2026-12-14 (all tests and builds up to `native-switch-pipeline` Phase 4).
> **Hardware caveat:** Every benchmark number below for `native-switch-pipeline` and `switch-deko3d-g16` was measured in the **Eden emulator** on Linux x86_64 (`p720`), **never on a real Nintendo Switch**. Real Switch hardware frame times, GM20B GPU cost, and memory headroom are **unknown** until tested on console. Only Laurence's upstream `switch-deko3d` and Block 1 headless numbers were measured on real Switch hardware.

---

## 1. Repository & Fork Topology

| Repo / Remote | Role | Key Branches |
|---|---|---|
| `https://github.com/Lau5555/NVForever-NX` (`origin`) | Upstream Switch port (Laurence) | `switch-deko3d` (`410703288`, Bevy + `wgpu_deko3d`), `nvforever-switch` (`8ac63bb5b`, Block 1–2 direct deko3d base), `nvforever-b` |
| `https://github.com/5omeOtherGuy/NVForever-NX` (`fork`) | **Our fork** | See branch table below |
| `/data/nvme/nvf-neon-work/eden-src` | Local Eden emulator checkout (base `34de325f7`) | Host-only emulator fixes/optimizations — **NOT part of NVForever-NX** |
| `/data/nvme/nvf-neon-work/ref-newvitas*` | PS Vita reference (`elpepi21/NVForever`) | Architectural reference only (per-cell static batching, core pinning, `game.snap`) |

### Consolidated Branches on `5omeOtherGuy/NVForever-NX`

| Branch | Base | Purpose | Status |
|---|---|---|---|
| `native-switch-pipeline` | `Lau5555/nvforever-switch` (`8ac63bb5b`) | **PRIMARY WORK.** Full native deko3d rendering pipeline (`nvf_switch_render` + `switch_native`), 19 precompiled UAM `.dksh` shaders, slab GPU allocator, spatial static batching, Core-2 render thread, ported non-render Switch optimizations, Phase 4 CPU/memory optimizations, and this handoff. | Active, verified building + host tests green; Eden verified through `phase2-v3`, Phase 4 build-verified (pending Eden re-bench) |
| `nvforever-switch` | `Lau5555/nvforever-switch` (`8ac63bb5b`) | Clean mirror of upstream experimental base (`8ac63bb5b`) | Clean upstream baseline |
| `switch-deko3d` | `Lau5555/switch-deko3d` (`410703288`) | Clean mirror of upstream main Switch port (`wgpu_deko3d`) | Fast-forwarded to upstream |
| `switch-deko3d-g16` | `switch-deko3d` (`410703288`) | Archived snapshot of the `g16` guest optimization work on the legacy `wgpu_deko3d` path (preserved for reference / Laurence's `g16` test package) | Archived / superseded by `native-switch-pipeline` |
| `fix/switch-*` (6 branches) | — | Backing open upstream PRs `#2`–`#7` against `Lau5555/NVForever-NX` | **DO NOT DELETE OR FORCE-PUSH** while PRs `#2`–`#7` are open |

---

## 2. Architecture Overview (`native-switch-pipeline`)

Laurence's `nvforever-switch` branch proposed **Option C**: keep NVForever's entire simulation on Bevy ECS (`fnv-game`, `fnv-sim`, `fnv-script`, `fnv-ai`, `fnv-phys`, `nvf-play`) untouched, but **remove `bevy_render`, `wgpu`, `naga`, and on-console UAM shader compilation**, replacing them with a direct `deko3d` renderer using PC-precompiled `.dksh` shaders.

### Runtime Mode Selection (`NVF_SWITCH_RENDERER`)
Set in `sdmc:/switch/<app-dir>/entorno.txt`:
- `NVF_SWITCH_RENDERER=native` (with `NVF_SWITCH_HEADLESS=1`, `NVF_SWITCH_PRESENT=1`): launches Bevy with `WgpuSettings { backends: None }` (no Bevy RenderApp) and runs the native deko3d pipeline in `engine/nvforever/src/switch_native/`.
- `NVF_SWITCH_RENDERER=headless` (`NVF_SWITCH_HEADLESS=1`, `NVF_SWITCH_PRESENT=0`): simulation-only baseline (no drawing).
- `NVF_SWITCH_RENDERER=wgpu` (`NVF_SWITCH_HEADLESS=0`): legacy Bevy + `wgpu_deko3d` fallback.
- `NVF_SWITCH_SYS_PROF=1`: enables env-gated per-system wall-time profiling in `SingleThreadedExecutor` (prints top 12 systems every 60 frames to `salida.txt` and `stderr`).

### Code Map

| Component | Path | Responsibility |
|---|---|---|
| **Native deko3d crate (Rust)** | `switch/bevy-horizon/crates/nvf_switch_render/` | FFI wrapper (`src/lib.rs`), `#[repr(C)]` packet/GPU structs (`src/types.rs`), vertex packing & reverse-Z frustum/shadow ortho (`src/pack.rs`), spatial per-cell static batcher (`src/batch.rs`), Core-2 render thread with 1-frame pipelining |
| **Native deko3d backend (C)** | `switch/bevy-horizon/crates/nvf_switch_render/native/` | `dk_render.h` (ABI & limits), `dk_core.c` (device, swapchain, 19 embedded DKSH shaders, 4096-slot image descriptor heap, 6 static samplers, HDR + depth + 2x1024 shadow + RTT targets), `dk_mem.c` (16 MiB buf slabs up to 512 MiB, 32 MiB img slabs up to 1024 MiB, 24 MiB upload ring, 16 MiB frame ring, deferred post-fence frees, empty-slab reclamation), `dk_draw.c` (uploads, shadow pass, 11-pass Early-Z main pass, post-grade tonemap, RTT & swapchain UI) |
| **19 Precompiled GLSL Shaders** | `switch/bevy-horizon/crates/nvf_switch_render/shaders/` | 10 vertex (`world`, `skinned`, `foliage`, `terrain`, `sky`, `water`, `shadow`, `shadow_skinned`, `post_grade`, `ui`) + 9 fragment (`world_opaque`, `world_cutout`, `world_blend`, `terrain`, `sky`, `water`, `shadow_cutout`, `post_grade`, `ui`). Compiled to `.dksh` at build time by `build.rs` using `NVF_UAM_BIN` and checked for zero Maxwell `PRET` opcodes. |
| **Bevy ECS Bridge** | `engine/nvforever/src/switch_native/` | `mod.rs` (plugin, schedule timing, frame pacing, 1280x720 window sync, `[NativePerf]` telemetry), `assets.rs` (on-demand mesh/BC+RGBA texture upload with strict frame ring budget & deferred ID recycling), `scene.rs` (3D camera, sun/point/spot lights, `ImageSpaceGrade`, `NifMaterial`, `NifBlendMaterial`, `StandardMaterial`, `TerrainMaterial`, SpeedTree bark/leaf/billboard, `GrassSway`, `SkyMaterial`, `WaterMaterial`, `GlowMaterial`, `StaticBatchCache` + `SceneScratch`), `ui.rs` (`UiStack`, `ComputedNode`, `ImageNode`, `TextLayoutInfo`/`FontAtlas`, offscreen RTT for Pip-Boy/Terminals) |
| **Switch Memory & Threads** | `switch/bevy-horizon/crates/bevy_horizon/` | `cached_malloc.rs` (small-block cache wrapping `_malloc_r`/`_calloc_r`/`_realloc_r`/`_free_r`/`_memalign_r`), `native/region.c` (top-down virtual memory region above heap top to isolate large Rust/GPU blocks from newlib heap fragmentation), `compat.rs` (worker thread placement onto non-main cores 1 & 2 via strict `spread_mask = mask & !0b0001`), `memory.rs` (`[Memory]` reporting) |
| **Patched Bevy Crates** | `switch/bevy-horizon/patches/bevy-0.20/` | `bevy_ecs` (`single_threaded.rs` lock-free parallel waves + `NVF_SWITCH_SYS_PROF`, `sparse_set.rs`, `system_param.rs`, `unsafe_world_cell.rs`), `bevy_ui`, `bevy_camera` |
| **Patched Native Libs** | `switch/bevy-horizon/patches/{deko3d,uam}/` | `deko3d`: `alpha-dst-blend-factor`, `release-reports`, `kickoff-in-parts`, **`cmdbuf-clear-leak.patch`**. `uam`: `console-library.patch` (initializes `sched=0x7e0`, disables broken GM107 dual-issue, adds `WriteDksh`). |
| **Simulation & Loading** | `crates/fnv-{esm,inflate,phys,sim,game,script}`, `engine/nvf-{assets,play}` | Paged ESM reader (`crates/fnv-esm/src/paged.rs`), thread-local reusable `zlib-rs` decoder (`crates/fnv-inflate/src/lib.rs`), physics/locomotion/detection/particle/UI CPU cuts |

---

## 3. Strict Separation: Switch Guest Work vs. Eden Emulator Work

**Never conflate these two categories.** Only Switch Guest Work runs on a real Nintendo Switch. Eden changes are host-only x86_64 emulator patches used solely to make testing NVForever possible and fast on Linux.

### A. Actual Switch Guest Work (Ships in the NRO)

#### Track 1: `native-switch-pipeline` (on `Lau5555/nvforever-switch` `8ac63bb5b`)
1. **`44ad23202` — deko3d `CmdBuf::clear()` chunk leak fix:** Fixed linked-list tail traversal when returning used `CtrlMemChunk` blocks to the free list (and bumped `s_ctrlChunkSize` from 1 KiB to 4 KiB).
2. **`843517b1c` + `1ab5e6f90` + `f54c43aaf` — Phase 1 Non-render Switch Foundation:** Ported the small-block malloc cache (`--wrap=_memalign_r` included), top-down large-block region (`region.c`), paged ESM reader, thread-local `fnv-inflate` decoder, strict worker core affinity (`spread_mask` excluding Core 0), ECS/UI/camera patches, and simulation/physics/asset CPU optimizations. Exported small-block cache drain hooks directly from `bevy_horizon` without `wgpu_deko3d`.
3. **`a68523268` — Renderer selector & asset prep:** Added `NVF_SWITCH_RENDERER` (`native|wgpu|headless`), `PipelineGate` native bypass so loading screens drop cleanly without a Bevy RenderApp, and BC compressed texture support.
4. **`754a6b6d2` + `83e7030b0` — Phase 2 Native deko3d Renderer & ECS Bridge:** Built the entire `nvf_switch_render` crate (C deko3d core, slab pools, 19 precompiled UAM shaders, spatial static batcher, Core-2 render thread) and `engine/nvforever/src/switch_native/` (scene, assets, UI, RTT).
5. **`5592686c8` — Maxwell `PRET` Elimination:** Inlined helper functions and removed early `return`s in `world_{opaque,cutout,blend}.frag` so UAM emits zero `0xe270` (`PRET`) opcodes; added a hard build-time check in `nvf_switch_render/build.rs`.
6. **`f35578d29` — Phase 3 Visual, Lighting & Batch Correctness:** Fixed `StaticBatchCache` same-frame `mesh_id` reuse bug (which was clobbering walls), corrected FNV display-space lighting & `4*pi^2` point-light lumen scaling, matched `ImageSpaceGrade` tint/contrast, synced primary `Window` to 1280x720 so HUD stops clipping, and added steady-state batch rebuild skipping.
7. **`4efc31aa6` — Phase 4 CPU, Memory & Correctness Optimizations:**
   - Skip 7 desktop/wgpu-only render plugins (`UnderwaterCausticsPlugin`, `AirLightPlugin`, `PhysicalIblPlugin`, `LightShadowDetailPlugin`, `BlitWarmPlugin`, `PipelineDiskCachePlugin`, `ShadowAnchorPlugin`) and Bevy's 4-cascade sun-shadow culling systems (`sun_casters_over_slice`, `share_mirror_casters`, `log_sun_cascades`) when `no_render_world` is active; disable Bevy `DirectionalLight.shadow_maps_enabled` in native mode while native shadows read `SkyState`.
   - Early frustum culling in `extract_scene_3d` BEFORE mesh/material/texture/`powf` lookups; off-camera shadow-only casters within 3200 units tagged `cast_shadow = 2` (drawn in shadow pass, skipped in main pass).
   - `Changed<>`-driven static batch invalidation (`dynamic_excluded`) so doors/animated props never freeze in stale batches; stronger batch signature hashing; bucket sorting by entity count so VRAM budget removes the most draws first.
   - `SceneScratch` reusable per-frame vectors + 16-byte `(sort_key, idx)` sorting instead of swapping 216-byte draw tuples.
   - Added `NifBlendMaterial` support (`scene.rs` / `mod.rs`).
   - Strict shared upload-ring budgeting across meshes, textures, and static batches with `[nvs] WARN` diagnostics on ring/pool exhaustion.
   - Empty GPU slab reclamation (`reclaim_empty_slabs` in `dk_mem.c`, keeping 2 resident slabs per pool) so cell transitions return VRAM slabs to deko3d/OS.
   - Env-gated `NVF_SWITCH_SYS_PROF=1` per-system wall-time profiler in `SingleThreadedExecutor`.

#### Track 2: Legacy `wgpu_deko3d` Optimization (`switch-deko3d-g16` on `410703288`)
- Explored how far Bevy's own renderer + `wgpu_deko3d` could be pushed (`g8` through `g18`).
- Produced the `g16` test build (`laurence-g16/`) and verified all non-render memory/CPU wins (which were then ported into `native-switch-pipeline` Phase 1).
- Also included `wgpu_deko3d` submission/binding reductions, MSAA depth shader workarounds, and disabling `NVF_GPU_PREPROCESSING` on Horizon.
- **Why we pivoted:** Even after `g16`, `wgpu_deko3d` still held ~969 MiB GPU memory (leaving only 148 MiB free at the top of the heap and creeping up), needed 136 pre-seeded `.dksh` cache files to avoid multi-minute console shader stalls, and remained bottlenecked by Bevy's RenderApp + `wgpu-core` per-entity overhead.

---

### B. Eden Emulator Work (Host-Only — NEVER Runs on Switch)

Local checkout: `/data/nvme/nvf-neon-work/eden-src` (base `34de325f7`, 30 modified files, built binaries in `/data/nvme/nvf-neon-work/eden-bin/opt8-timing/eden`).

#### 1. Eden Correctness Fixes (Required for deko3d / NVForever to render at all in Eden)
| Area | Eden Files | What It Fixed |
|---|---|---|
| Macro instanced draws | `video_core/engines/{draw_manager.cpp,maxwell_3d.cpp,maxwell_3d.h}` | Held `draw.end` inside guest macros until non-instance-loop methods execute so multi-instance draws aren't split before `gl_BaseInstance` resets (`drawprobe` went 4/8 → 8/8). |
| DMA 3D texture slice | `video_core/engines/maxwell_dma.cpp`, `video_core/textures/decoders.{cpp,h}` | Threaded `origin_z` (`layer`) into `SwizzleSubrect`/`UnswizzleSubrect` so 3D LUT / volume slice uploads don't corrupt slice 0 (fixed black post-processing). |
| Maxwell shader opcodes | `shader_recompiler/frontend/maxwell/translate/impl/{integer_multiply.cpp,barrier_operations.cpp,not_implemented.cpp,floating_point_swizzled_add.cpp,move_register.cpp}` | Implemented `IMAD_{reg,rc,cr,imm}` + 16-bit limb `MulHigh`, accepted `RZ` register operands on `BAR.SYNC`, no-oped `CCTL/CCTLL/CCTLT` cache-control ops, and downgraded noisy stub warnings (`FSWZADD`, `Masked Mov`, `RAM`, `SAM`) to `LOG_TRACE`. |
| Homebrew shader cache | `video_core/renderer_vulkan/vk_pipeline_cache.cpp`, `video_core/shader_environment.{cpp,h}` | Assigned synthetic `title_id = 0x0100000000000001` for title-less NROs and added `FinalizeForSerialization()` so shaders with unbound instructions persist to disk cache. |

#### 2. Eden Host Performance Optimizations (`opt1`–`opt8`)
| Optimization | Eden Files | Effect (Host Emulator Only) |
|---|---|---|
| O(N) shader IR BFS | `shader_recompiler/frontend/ir/breadth_first_search.h` | Replaced linear `visited` scan with `Common::unordered_set<const Inst*>`, eliminating multi-second quadratic shader recompile stalls. |
| Accelerated DMA copies | `video_core/buffer_cache/buffer_cache.h`, `video_core/engines/maxwell_dma.{cpp,h}`, `video_core/renderer_vulkan/vk_rasterizer.{cpp,h}`, `video_core/texture_cache/texture_cache*.h` | Fast `InlineMemoryImplementation` for `DMACopy` ≤ 16 MiB and GPU-side `DmaImageToImage` for identity-remap block-linear copies. |
| Dynarmic x64 JIT | `core/arm/dynarmic/arm_dynarmic_64.cpp`, `dynarmic/backend/x64/{a64_emit_x64.cpp,a64_emit_x64.h,a64_jitstate.h}` | 1024 MiB code cache, `Unsafe_IgnoreStandardFPCRValue`, inlined RSB fast-path, `RSB_SIZE = 32`, `fast_dispatch_table_size = 0x20000`. |

#### 3. Eden Diagnostic Instrumentation (`opt8-timing`)
- `nvf-flip` wall-clock frame intervals (`src/core/perf_stats.cpp`)
- `nvf-queue` / `nvf-acquire` presentation tracing (`src/core/hle/service/nvnflinger/{buffer_queue_producer,hardware_composer}.cpp`)
- `nvf-exit` all-thread AArch64 register + backtrace dump on guest exit (`src/core/hle/service/am/service/self_controller.cpp`)
- `nvf-pipe` pipeline build timing and `FixedPipelineState` diff logging (`vk_graphics_pipeline.cpp`, `vk_pipeline_cache.cpp`)

---

## 4. Measured Results Summary

### Real Switch Hardware Baselines (Measured by Laurence — ONLY real hardware numbers)
| Build | Mode | Frame Time / FPS | Notes |
|---|---|---|---|
| `switch-deko3d` (`410703288`) | Bevy + `wgpu_deko3d` (Goodsprings) | **220–280 ms/frame (~3–4 FPS)**; GPU **13–17 ms** | 475 s `GameData::build`; minutes of on-console UAM shader compiles; CPU-bound (`_free_r` 33%, `_malloc_r` 15%, `parking::park` 51%) |
| `nvforever-switch` Block 1 (`44f50cf94`) | Headless simulation only (`NVF_SWITCH_HEADLESS=1`) | **29.5 ms/frame (~34 FPS)** | Named sim spans ~3 ms; ~26 ms Bevy scheduler/ECS/malloc; `GameData::build` dropped 475 s → **80 s** |

### Legacy `wgpu_deko3d` Track in Eden (`switch-deko3d-g16` + A/B experiments)
*Eden `opt8-timing`, 4 GB stock handheld, 1x, `--msaa 4`, 136 pre-seeded `.dksh` shaders:*
| Run | Scenario | Result | Memory |
|---|---|---|---|
| `pha14-g16soak-1` (`g16`) | Goodsprings idle, 10-min soak | Survived 10 min (0 crashes); ~40–42 ms guest work; displayed flip p50 33.4 ms / p90 50.0 ms / p99 66.7 ms / max 600 ms (118.3 s window) | Malloc 1185.9 MiB in use (creeping up); **148.3 MiB free at top**; top-down region **1646.4 MiB** (968.9 MiB GPU + 625.6 MiB Rust) |
| `g16-walk-t2` | Goodsprings walk | ~50–54 ms/frame avg work | Baseline for `g17`/`g18` A/B |
| `g17-walk-t3` (`+spread_mask`) | Goodsprings walk | **~37–39 ms/frame avg work** | Strict Core 1/2 worker mask cut ~14 ms/frame! (Ported into `native-switch-pipeline`) |
| `g18-walk-t1` (`-cadence`) | Goodsprings walk | **~61–69 ms/frame avg work** | Reverting particle/distant-skeleton throttling regressed +25 ms/frame |

### Native deko3d Pipeline in Eden (`native-switch-pipeline`, `opt8-timing`, 0 pre-seeded shaders)
All runs in `/data/nvme/nvf-neon-work/native-bench/runs/`, analyzed via `native-bench/analyze-native.py`:

| Run | Commit / Build | Scenario | Status | Load (s) | Mean Flip FPS | Flip p50 / p90 / p99 / max (ms) | Extract / Record (ms) | Draws / Batches (ents) | GPU Pools buf + img (MiB) | Heap Free at Top (MiB) |
|---|---|---|---|---:|---:|---|---:|---|---:|---:|
| `base-block2` | `8ac63bb5b` | Goodsprings idle | **OOM at f261** | — | 6.45 | 116.7 / 266.6 / 950.0 / 1133.3 | — | — | — | **121.2 (OOM)** |
| `phase1-headless` | `f54c43aaf` | Goodsprings idle (headless) | Completed (0 err) | 76.1 | — | — | — | — | — | **2136** |
| `phase2-v1-gs-idle` | `83e7030b0` | Goodsprings idle | **Crash (Eden PRET)** | — | — | — | — | — | — | 2121.3 |
| `phase2-v2-menu` | `5592686c8` | Main menu | Completed (0 err) | — | 12.83 | 50.0 / 66.6 / 839.1 / 3443.3 | 0.5 / 229.7* | 0 / 0 (7 UI) | 3.7 + 15.4 | 1950.6 |
| `phase2-v3-interior` | `f35578d29` | Doc Mitchell's (`GSDocMitchellHouse`) | **Completed (0 err, 0 stalls >100ms)** | 59.8 | **20.92** | **50.0 / 50.1 / 66.7 / 66.8** | **5.9 / 0.5** | 158 / 38 (515) | 10.9 + 79.2 | **1578.7** |
| `phase2-v3-gs-idle` | `f35578d29` | Goodsprings idle | **Completed (0 err)** | 76.4 | **12.86** | **83.3 / 83.4 / 100.0 / 100.2** | **23.1 / 2.4** | 1137 / 54 (743) | 217.6 + 165.6 | **586.6** |
| `phase2-v3-pipboy` | `f35578d29` | Pip-Boy RTT | Completed (0 err) | 75.3 | 11.30 | 83.4 / 100.0 / 166.6 / 516.7 | 23.2 / 1.5 | 1138 / 49 (663) | 219.2 + 177.2 | 577.8 |
| `phase2-v3-combat` | `f35578d29` | Combat (9mm pistol bursts) | Completed (0 err) | 81.7 | 7.78 | 100.0 / 116.7 / 1016.7 / 1250.0 | 24.4 / 1.5 | 1378 / 43 (547) | 219.5 + 180.0 | 678.0 |
| `phase2-v3-coc` | `f35578d29` | Cell transitions (`coc`) | Completed (0 crashes†) | 76.1 | 12.58 | 50.1 / 83.4 / 716.7 / 3800.0 | 22–41 / 1.5 | 833–1164 | 172.4 + 214.8 | 318.9‡ |
| `phase4-opt-v1` | `4efc31aa6` | Build + host unit tests | **NRO built (`cfaa52a9563d...42a3`), 158 host tests green; Eden benchmark NOT yet run** | — | — | — | — | — | — | — |

*\*`phase2-v2-menu` `record_ms` included vsync wait on idle menu frame.*
*†`phase2-v3-coc` had 1 benign `No cell named GSProspectorSaloon` test-script typo (`GSSaloon` is the actual editor ID), then completed `GSDocMitchellHouse` ↔ `Goodsprings` cleanly.*
*‡`phase2-v3-coc` ran BEFORE Phase 4's `reclaim_empty_slabs` and `MAX_BATCH_CPU_BYTES` cap.*

**Key Diagnostic Takeaway from `phase2-v3-gs-idle`:**
`record_ms` is only **1.5–2.4 ms** on Core 2, and `gpu_ms` is tiny. The remaining frame time (~78 ms in Eden) was split between:
- `extract_ms` ≈ **23 ms** (now targeted by Phase 4's early frustum cull, `SceneScratch`, 16-byte sort keys, and `Changed<>` batching),
- `PreUpdate` ≈ **5.3 ms**, `Update` ≈ **23.6–31.8 ms**, `PostUpdate` ≈ **26–29 ms** (now partly targeted by Phase 4's removal of 7 desktop render plugins + Bevy 4-cascade shadow culling, and ready to profile with `NVF_SWITCH_SYS_PROF=1`).

---

## 5. Traps & Dead Ends (DO NOT REPEAT THESE)

### 1. Maxwell `PRET` Opcode (`0xe270`) in UAM Shaders
- **What happened:** `phase2-v1-gs-idle` crashed at boot in Eden (`NotImplementedException("PRET flow analysis")` in `CFG::AnalyzeInst`).
- **Root cause:** Non-inlined GLSL helper functions or early `return` statements in `main()` cause UAM's nouveau backend to emit `PRET` (`0xe270...`) + `RET`, which Eden cannot recompile and which is slower on GM20B.
- **Rule:** Keep all helper logic inlined in `shaders/*.{vert,frag}` with a single exit from `main()`. `nvf_switch_render/build.rs` now scans every compiled `.dksh` and **fails the build** if `0xe270` appears.

### 2. Unpatched Host `uam` vs. Patched Host `uam`
- **What happened / risk:** devkitPro's stock `/opt/devkitpro/tools/bin/uam` is **unpatched** UAM v1.1.0, which has two known bugs fixed by `switch/bevy-horizon/patches/uam/console-library.patch`: uninitialized `Instruction::sched` (heap-dependent stall counts) and experimental GM107 dual-issue (corrupts lighting on real Switch hardware).
- **Rule:** Always compile a native Linux `uam` binary from UAM v1.1.0 **with `patches/uam/console-library.patch` applied** (already built at `/data/nvme/nvf-neon-work/uam-host-patched/build/uam`) and pass `-e NVF_UAM_BIN=/uam-host/uam`. Note that `scripts/build_uam.sh` currently only cross-compiles `libuam.a` for Horizon, NOT the host `uam` tool!

### 3. Wrapping `_malloc_r`/`_free_r` Without Wrapping `_memalign_r`
- **What happened:** Upstream `28b5f5417` wrapped `_malloc_r`/`_free_r` in `cached_malloc.rs` and immediately OOM'd on hardware (reverted in `410703288`).
- **Root cause:** Newlib's `_memalign_r` allocates oversized raw blocks via `__real__malloc_r`, aligns them, and later frees them via `__wrap__free_r` — stranding aligned blocks (deko3d, `zlib-rs` 47.5 KiB 64-byte-aligned decoders) inside the small-block cache forever without coalescing.
- **Fix (in place):** Wrap `_memalign_r` via `cargo:rustc-link-arg=--wrap=_memalign_r` in `engine/nvforever/build.rs`, route large allocations to `native/region.c`'s top-down allocator, and keep `fnv-inflate`'s `zlib-rs` `Decompress` reusable per-thread (`crates/fnv-inflate/src/lib.rs`).

### 4. `deko3d` `CmdBuf::clear()` Control-Chunk Memory Leak
- **What happened:** Every frame that spilled past 1 control chunk (`s_ctrlChunkSize = 1024 - sizeof(CtrlMemChunk)`) leaked every chunk after the head of `m_ctrlChunkCur`.
- **Root cause:** Upstream `CmdBuf::clear()` did `m_ctrlChunkCur->m_next = m_ctrlChunkFree;` without walking to the tail of `m_ctrlChunkCur`.
- **Fix (in place):** `switch/bevy-horizon/patches/deko3d/cmdbuf-clear-leak.patch` walks to the tail before prepending to `m_ctrlChunkFree` and raises `s_ctrlChunkSize` to 4096 bytes. Rebuild `libdeko3d_bh.a` with `scripts/build_uam.sh` if using an older cache!

### 5. `StaticBatchCache` Same-Frame `mesh_id` Reuse Bug
- **What happened:** In `phase2-v2-interior`, Doc Mitchell's walls vanished.
- **Root cause:** Rebuilding static batches freed old batch `mesh_id`s into `free_mesh_ids` immediately while queuing them in `pkt.free_meshes`. The new batches built in the same frame popped the exact same IDs, uploaded geometry, and then got deleted on the next frame!
- **Rule:** Never recycle a freed `mesh_id` or `tex_id` into the free pool on the same frame it is queued for GPU deletion; defer recycling via `pending_mesh_frees` / `pending_tex_frees`.

### 6. FNV Lighting / Gamma / 720p Window Mismatches
- **Point light intensity:** NVForever computes `lights::lumens(brightness, unit) = 4 * PI^2 * brightness * unit`. Dividing by plain `light_unit` left point lights ~127x too dim in `phase2-v2-interior`.
- **Display-space vs linear lighting & `ImageSpaceGrade`:** Matching FNV's display-value ambient and tint/contrast order prevents crushed shadows and double-gamma washout.
- **Window resolution:** Bevy defaulted to 1280x800 while the Switch swapchain is 1280x720, clipping the bottom HUD until `PrimaryWindow` resolution was synced to the swapchain dimensions.

### 7. Worker Core Affinity Mask Trap (`mask` vs. `spread_mask`)
- **What happened:** In `g16`, setting ideal core to 1/2 while leaving the affinity mask as `0b111` (all 3 app cores) still let worker threads preempt the main thread on Core 0.
- **Measured impact:** Changing `compat.rs` to return `(Some((core, spread_mask)), 0)` where `spread_mask = mask & !0b0001` dropped Goodsprings walk frame time from **~52 ms (`g16`) to ~38 ms (`g17`)**. Never revert this to full `mask`.

### 8. Reverting Horizon Particle & Distant-Skeleton Throttling (`g18` Dead End)
- **What happened:** Removing Horizon-only cadence limits (world particles ~20 Hz, actors >1400u every 2nd frame, >2800u every 4th frame) regressed Goodsprings walk frame time from **~38 ms (`g17`) to ~64 ms (`g18`)**. Keep these throttles unless profiling proves they are no longer hot.

### 9. Legacy `wgpu_deko3d` Ceiling (`switch-deko3d` Dead End for 30 FPS)
- Even after 16 iterations (`g16`), `wgpu_deko3d` held ~969 MiB GPU memory, left only 148 MiB heap headroom (creeping down), required 136 pre-seeded `.dksh` files, and forced `NVF_GPU_PREPROCESSING=0` on Horizon/Eden. Do **not** pour further rendering effort into `wgpu_deko3d`.

### 10. Build System Traps (Cargo / `build-std` / GCC / Workspace Layout)
- **Crates.io `libc` sneak-in:** During `-Z build-std=core,alloc,std,panic_abort`, `std`'s own `Cargo.lock` will silently resolve `libc` from crates.io unless you run `cargo update -p libc --manifest-path "$STD_LIB/Cargo.toml"` with `bevy-horizon`'s `.cargo/{config,bevy-0.20}.toml` and assert no `source = ` line remains.
- **Sibling `bevy-horizon` layout:** `engine/Cargo.toml` references `../../bevy-horizon/crates/...`. Running `cargo test` inside `engine/` fails unless `bevy-horizon` sits beside the repo (Docker mounts `switch/bevy-horizon` at `/proj/bevy-horizon`). Run host unit tests for core crates from the **repo root** (`Cargo.toml`), and pass `--locked` if testing `nvf_switch_render` so Cargo doesn't dirty `switch/bevy-horizon/Cargo.lock`.
- **Hardcoded GCC `16.1.0`:** `bevy_horizon/build.rs` expects GCC `16.1.0/pic/libgcc.a`; `build-native.sh` and CI symlink the installed devkitA64 GCC directory if versions differ.
- **Editing `aarch64-nintendo-horizon.json`:** Any edit invalidates the entire `-Z build-std` cache (slow full rebuild). Pass new linker args from `build.rs` instead when iterating.

### 11. Benchmark & Harness Traps
- **Never ship `entorno.txt` test aids to users:** `NVF_PLAY_AIDS_FROM_SCRIPTS=1` and `NVF_PLAY_TEST_*` ignore the controller and auto-dismiss menus.
- **Never mix Eden timestamps with guest load time:** `native-bench/analyze-native.py` aligns `nvf-flip` samples to `ready.txt`/`stop.txt` wall-clock UTC; do not slice `eden_log.txt` from process start.
- **Cell ID typo:** Prospector Saloon's editor ID is `GSSaloon`, NOT `GSProspectorSaloon`.
- **Host GPU driver mismatch on `p720`:** Kernel/userspace NVIDIA version drift (`615.78` vs `620.85`) broke Vulkan/sway until matched. Check `vulkaninfo --summary` first if `agent-desktop --gpu` fails.

---

## 6. Build, Test & Benchmark Recipes

### 1. Host Unit Tests (Fast, ~30 s)
```bash
cd /data/nvme/nvf-neon-work/nvf-switch-native
# Native renderer math/batcher/thread-pipeline unit tests (5 tests)
cargo test --locked --manifest-path switch/bevy-horizon/crates/nvf_switch_render/Cargo.toml \
  --target-dir /data/nvme/nvf-neon-work/nvf-output/target-host

# Core simulation/data/physics crate tests (153 tests)
cargo test --target-dir /data/nvme/nvf-neon-work/nvf-output/target-host \
  --release -p fnv-esm -p fnv-inflate -p fnv-sim -p fnv-phys --lib
```

### 2. Build Switch NRO (`native-switch-pipeline`)
Requires Docker image `bevy-horizon-toolchain:local`, patched `libdeko3d_bh.a` (from `scripts/build_uam.sh`), and patched host `uam` (`/data/nvme/nvf-neon-work/uam-host-patched/build/uam`):
```bash
# Fast iteration build (LTO=off, CGU=16):
/data/nvme/nvf-neon-work/build-native.sh <TAG> off 16

# Release-perf build (LTO=thin, CGU=4):
/data/nvme/nvf-neon-work/build-native.sh <TAG> thin 4
```
Outputs: `/data/nvme/nvf-neon-work/nvf-builds/<TAG>/{nvforever-romfs-empty.nro,nvforever.elf}`.

### 3. Run Eden Benchmarks & Analyze
```bash
/data/nvme/nvf-neon-work/native-bench/run-native.sh \
  <RUN_NAME> \
  /data/nvme/nvf-neon-work/nvf-builds/<TAG>/nvforever-romfs-empty.nro \
  goodsprings-idle native 65

# Scenarios: goodsprings-idle | goodsprings-walk | goodsprings-save | interior-doc |
#            cell-transitions | combat | main-menu | pipboy
# Enable per-system profiler: ENTORNO_EXTRA="NVF_SWITCH_SYS_PROF=1"

python3 /data/nvme/nvf-neon-work/native-bench/analyze-native.py \
  /data/nvme/nvf-neon-work/native-bench/runs/<RUN_NAME>
```

### 4. Real Switch SD Card Layout (No `entorno.txt` test aids!)
```text
sdmc:/switch/nvforever-switch/
├── nvforever.nro       # built from native-switch-pipeline
├── schemas/            # copied from repo root schemas/
├── args.txt            # e.g. --data / sdmc:/switch/fnv-game-link/Data / --play
└── entorno.txt         # NVF_SWITCH_RENDERER=native / NVF_SWITCH_HEADLESS=1 / NVF_SWITCH_PRESENT=1
sdmc:/switch/fnv-game-link/Data/   # user's legal Fallout: New Vegas Data folder
```
Launch as a **full application** (hold R on a title or use a 39-bit address-space forwarder), never from the album applet.

---

## 7. Prioritized Next Steps

1. **Benchmark `phase4-opt-v1` in Eden + run `NVF_SWITCH_SYS_PROF=1`:**
   Compare `phase4-opt-v1` against `phase2-v3-*` on `goodsprings-idle`, `interior-doc`, `cell-transitions` (with fixed `GSSaloon` editor ID), `combat`, and `pipboy`. Capture `[SysProf]` output to identify the exact top systems inside the ~55 ms `Update` + `PostUpdate` budget.
2. **Test on a real Nintendo Switch:**
   Measure real hardware `[Heartbeat]`, `[NativePerf]` (`extract_ms`, `record_ms`, real GM20B `gpu_ms`), and `[Memory]` on `native-switch-pipeline`. Verify visual output (lighting, shadows, terrain, water, sky, Pip-Boy RTT, HUD, menus) and controller input on console.
3. **Cut remaining Main-World Bevy ECS overhead:**
   Use `[SysProf]` numbers from step 1 to attack the heaviest `Update`/`PostUpdate` systems (visibility, transform propagation, UI layout, animation/bones, audio, world streaming). Target: total main-thread frame work ≤ 33 ms on real Switch Cortex-A57 cores (Core-2 render thread already takes only ~1–2.5 ms in Eden).
4. **Cooked `game.snap` startup accelerator (New Vitas pattern):**
   Port `fnv-snap` / `fnv-snap-derive` from `elpepi21/NVForever` (`newvitas-engine`) to cut `GameData::build` startup from ~76–80 s down toward ~14 s on console.
5. **Fix CI & `build_uam.sh` to build patched host `uam`:**
   Update `switch/bevy-horizon/scripts/build_uam.sh` and `.github/workflows/switch.yml` so they also compile the native Linux `uam` binary (with `console-library.patch`) and pass `NVF_UAM_BIN` to `cargo build`, enabling one-click GitHub Actions NRO builds of `native-switch-pipeline`.
6. **Gameplay & Visual Polish Audit:**
   Verify save/load in-process or via `envSetNextLoad`, dialogue, V.A.T.S., terminals, water reflections/caustics, shadow bias/cascades, and long-session memory stability (>30 min traversal across cells with `reclaim_empty_slabs`).
