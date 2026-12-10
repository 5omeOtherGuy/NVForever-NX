# NVForever on Nintendo Switch (deko3d), work in progress

This folder lives in the `switch-deko3d` branch of [Lau5555/NVForever-NX](https://github.com/Lau5555/NVForever-NX).

This is a port of [NVForever](https://github.com/LootJunkieAzza/NVForever), a Fallout: New Vegas
engine written in Rust on Bevy, to the Nintendo Switch as homebrew. It runs on Atmosphère and
draws through **deko3d**, the Switch's native GPU API, via a wgpu backend (`wgpu_deko3d`).
It does not use NVK/Vulkan.

**It boots on a real console and reaches the main menu, but it is very slow: about 0.5 FPS while
loading and 2–4 FPS afterwards.** I'm sharing everything I have so people who know Bevy, wgpu or
Switch homebrew can help. The "Where help is wanted" section has the details.

> No game data is included and none is needed to read the code. To run it you need your own
> legal copy of Fallout: New Vegas. The engine reads it from `sdmc:/switch/fnv-game-link/Data`.

## Screenshots (Switch, 2026-12-08)

| Main menu | Settings | Settings, a category open |
|---|---|---|
| ![Main menu](capturas/menu-principal.jpg) | ![Settings, V.A.T.S. style](capturas/ajustes-vats.jpg) | ![Settings, the V.A.T.S. category](capturas/ajustes-categoria.jpg) |

Taken with the console's capture button while NVForever 0.9.2 ran on the Switch through deko3d.

## What's in this repository

| Path | What it is |
|---|---|
| this branch's commits | The port's 9 commits on NVForever, on upstream `main` at **`5534c8803`** (2026-12-08). `git log 5534c8803..switch-deko3d` lists them. |
| `bevy-horizon/` | A copy of [bevy-horizon](https://github.com/JohnUzoka/bevy-horizon) (its deko3d variant) with my changes: Bevy 0.20 / wgpu 30 support, `wgpu_deko3d` for wgpu 30, a getrandom 0.3 Horizon backend, rustix `sockaddr` for Horizon, a std built against the patched `libc`, input changes and logging. Its own licenses and `CREDITS.md` are kept. |
| `scripts/` | The build scripts I used: `nvf-m1-build.sh` (the `hello_switch` example), `nvf-m2-engine.sh` (`cargo check` of the engine), and `nvf-m3-build*.sh` (the engine NRO, plain, with `--features profile`, and without debug info). |
| `docs/` | Step-by-step notes, in Spanish: `REGLAS.md` (working rules), `plan-m1-m2.md`, and `pasos/00–05.md`. Each step has its evidence: commands, exact errors and the headers that decided each fix. |
| `corridas/` | Logs from two runs on the console (2026-12-08). The screenshots in `v2-1/` came out black; the ones that worked are in `capturas/`. |

## How to rebuild

You need Linux with podman (or docker), the `bevy-horizon-toolchain:local` image (devkitA64,
libnx and Rust nightly with `rust-src`, built from `bevy-horizon/Containerfile`), and network
access the first time.

```bash
# 1. Lay out the tree the scripts expect: this branch, with bevy-horizon beside it
mkdir nvforever-switch-dk3d && cd nvforever-switch-dk3d
git clone -b switch-deko3d https://github.com/Lau5555/NVForever-NX.git NVForever
cp -a NVForever/switch/bevy-horizon .

# 2. Build the native deko3d/UAM libraries (they go to bevy-horizon/deko3d/, which is git-ignored)
(cd bevy-horizon && scripts/build_uam.sh)

# 3. Build the NRO (about 30 min, single job; see the RAM warning below)
NVF_ROOT=$PWD NVForever/switch/scripts/nvf-m3-build.sh
# -> NVForever/engine/target/aarch64-nintendo-horizon/release/nvforever.nro (~170 MB)
```

The engine takes `bevy_horizon` and `wgpu_deko3d` from the checkout. The sibling copy supplies the target specification, Cargo patch configs, and native libraries. The container mounts `engine/horizon/Cargo.lock` read-only over `engine/Cargo.lock` and builds with `--locked`. On the host, desktop and Android builds still use `engine/Cargo.lock`. The scripts update the toolchain's own standard-library lock separately so `std` uses the same Horizon-patched `libc` as the engine.

To run it, copy the NRO and NVForever's `schemas/` to `sdmc:/switch/nvforever-dk3d/` and put the
game's `Data` folder in `sdmc:/switch/fnv-game-link/`. Launch it **as an application** (a
forwarder, or hold R on a game), not from the album applet: the engine needs about 3 GiB.

**RAM warning:** I build on a machine with 7 GB, and the `nvforever` crate gets killed by
systemd-oomd (exit 137) about half the time. The last two commits (0008 and 0009) **have not
been compiled for the Switch yet** for that reason.

## Status (measured on a Switch, 2026-12-03 to 12-08)

| Milestone | Status |
|---|---|
| M1: bevy-horizon's `hello_switch` on deko3d | ✅ 59.3 FPS, exits cleanly |
| M2: Bevy 0.20 + wgpu 30 on deko3d; `cargo check` of the engine for Horizon | ✅ (patches 0001–0004 and the bevy-horizon changes) |
| M3: the engine links into an NRO and boots | ✅ runs as an application with a 3 GiB heap and reads the game data from the SD |
| Main menu (music, saves list, loading screens) | ✅ shows up after about 3 min |
| Loading a save from the pause menu | ❌ the engine starts a new process to load (`handoff`), which Horizon can't do: `load: a fresh run is not possible on Horizon; staying`. Patch 0009 restarts the NRO with `envSetNextLoad` instead, but it hasn't been compiled. |
| SSAO | ❌ off on Horizon: UAM rejects the `preprocess_depth` shader |
| Online co-op and crash-report upload | off on Horizon (no TLS) |

### Performance (`corridas/v2-2/nvforever-20261208-134907-*.log`, `NVF_PLAY_TEST_PROFILE=10`)

- **Startup:** `script build: other records read: 495401 ms`. That's over 8 minutes reading
  records, and the frame rate stays at 0.5 FPS while it runs.
- **First frames:** 12 s per frame, mostly `texture::read` (2270 ms) and `actor::part_swapped`
  (1101 ms).
- **After loading:** 220–280 ms per frame (**about 4 FPS**). The GPU only takes **13–16 ms per
  frame** (`profile gpu: zz:frame_gpu_wall`), so **the CPU is the bottleneck**, not deko3d.
- **Memory:** about 2.0 GiB of the 3.0 GiB heap in use.

## Where help is wanted

1. **CPU time on Horizon.** The GPU is idle most of each frame. A per-system profile
   (`--features profile`, `scripts/nvf-m3-build-profile.sh`) printed `no spans seen` in the
   later windows, so the next step is to find out why the spans stop. The Switch has 3 usable
   cores at 1 GHz. Is Bevy's task pool using all of them? (`bevy_horizon` creates its threads
   through `threadCreate`; see `bevy-horizon/crates/bevy_horizon/src/compat.rs`.)
2. **Record and texture loading** (the 495 s and the 2.2 s per frame above).
3. **Loading a save without a new process** (patch 0009, untested), or a better way to load
   in-process.
4. **SSAO's `preprocess_depth` shader in UAM** (deko3d's shader compiler).
5. **Anyone with more RAM** who could build commits 0008 and 0009 and report back.

The code is GPL-3 (NVForever) and MIT/Apache-2.0 (bevy-horizon). Every file keeps its upstream
license.

---

## Resumen en español

Port de NVForever a la Switch, dibujando con deko3d mediante el backend `wgpu_deko3d`. Llega al
menú principal en la consola, pero va a ~4 FPS una vez cargado. El cuello de botella es la CPU: la
GPU usa 13–16 ms por frame. Las notas paso a paso están en `docs/` y los logs en `corridas/`. Los commits
del port están en esta rama, sobre `5534c8803`. Lo que más ayudaría está en la
sección «Where help is wanted».
