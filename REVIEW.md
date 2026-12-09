# Code review of the NVForever Switch port (switch-deko3d)

Simon asked two AI models, GPT-6.2 Sol and Claude Opus 5.5, to review the port independently. This is what they found, merged and ranked. Neither model could run anything on a Switch. "Verified" means checked by reading the code or the logs in `switch/corridas/`, or, for item 1, reproduced with cargo. "Hypothesis" means a likely cause worth measuring. The branch itself compiles: the CI run in this PR built commits 0008 and 0009.

### 0. Your local build will break on the next GCC update (verified)

`switch/bevy-horizon/crates/bevy_horizon/build.rs:9` hardcodes `/opt/devkitpro/devkitA64/lib/gcc/aarch64-none-elf/16.1.0/pic`. devkitPro's current `devkita64:latest` image ships GCC 15.2.0, and the link then fails with `rust-lld: error: unable to find library -lgcc`. The CI workflow works around it, but your own build will hit the same failure whenever devkitPro changes GCC. Smallest fix: in `build.rs`, ask the compiler for the directory instead of hardcoding it, for example the parent directory of `aarch64-none-elf-gcc -mcmodel=small -fPIC -print-libgcc-file-name`, or list `lib/gcc/aarch64-none-elf/` and take the newest version that has a `pic` folder.

### 1. The branch breaks desktop builds of `engine/` (verified, reproduced with cargo)

- `engine/nvforever/Cargo.toml:137` points `bevy_horizon` at `../../../bevy-horizon/...`, outside the repository. Cargo loads path dependencies for every target, so on a plain checkout `cargo metadata --locked` in `engine/` fails with "failed to load manifest for dependency bevy_horizon".
- `engine/Cargo.lock` was generated with the Horizon `[patch]` config. `libc`, `wgpu`, `wgpu-core`, `bevy_tasks` and others lost their `source`/`checksum` lines; upstream's lock has `source = "registry+..."` for libc 0.2.190. Every `--locked` job in upstream's CI (Linux and Windows) would fail.
- Smallest fix: keep upstream's `engine/Cargo.lock` and leave the `bevy_horizon` line out of the committed manifest. Let `nvf-m3-build.sh` add it and write its own lockfile inside the container.
- The rest of the engine diff is cleanly behind `cfg(target_os = "horizon")`.
- `engine/third_party/wgpu_deko3d` has the same sources as `switch/bevy-horizon/crates/wgpu_deko3d`, but no manifest uses it. The build uses the `switch/` copy, so a fix in one copy can silently miss the other.

### 2. Loading a save by restarting the NRO (0009) can't reach the save yet

- **The restarted NRO ignores its arguments (verified).** `run_horizon` (`engine/nvforever/src/main.rs:1448`) starts from `vec!["nvforever"]` and adds only `args.txt` or the `--data` default. It never reads `std::env::args()`, so the `--load <save>` or `--menu` passed through `envSetNextLoad` is dropped. Fix: when argv has more than one entry, use it instead of `args.txt`. The arguments already contain `--data` and the rest, so don't append argv to `args.txt` or clap will see duplicate flags.
- **Unbounded copy into the loader's buffers (verified against libnx and nx-hbloader).** libnx's `envSetNextLoad` `strcpy`s into hbloader's 512-byte path and 2048-byte argv buffers. `horizon_next_load` (`handoff.rs:1120-1131`) checks no length. Fix: return `Err` when the path is 512 bytes or longer, or the line is 2048 or longer. The quoting is fine as long as no argument contains `"`.
- **The process may go to HOME instead of the loader (hypothesis).** bevy_horizon's exit hook (`lifecycle.rs`) sets `__nx_applet_exit_mode = 1` when heap pages are still locked, and then hbloader never runs. Threads that are never joined keep pages locked: rayon's global pool, the static `NVF Read Pool`, the crash-log writer threads and the audio thread. Next experiment: trigger a load and check whether `log.txt` ends in `[Exit] PASS` or `[Exit] WARN: heap pages are still locked`.

### 3. CPU time: the engine runs on about one worker thread (verified from code and logs; the effect is a hypothesis)

- **Bevy's compute pool gets 1 thread.** `available_parallelism` is unsupported on Horizon, so the patched bevy_tasks fallback returns 3. Bevy then splits that into IO 1, async 1, compute 1. `task_pools` in `main.rs` only overrides this on Windows (logs: `cpu placement: only done on Windows so far`). Systems run on the main thread plus one worker.
- **Rayon and the read pool get 1 thread each.** Rayon falls back to 1 thread, and the logs show `read pool threads: 1`. The record reads behind the 495 s startup (`crates/fnv-game/src/data.rs:2234-2245`), the nav graph and the physics index all queue on that one rayon worker.
- **Free experiment, no rebuild:** put `RAYON_NUM_THREADS=3` and `NVF_PLAY_TEST_READ_THREADS=2` in `entorno.txt`, and in code give compute 3 threads on Horizon.
- **Priorities.** Every pthread starts at libnx's default priority 0x3B, including the shader-compile pool (`pipeline compile pool: 2 threads`). Try raising the compute workers in `on_thread_spawn`, and try `BH_THREAD_CORES=spread`. The logs show running threads allowed on `0b0111`, so they aren't pinned to one core for good.
- **malloc.** Every allocation goes through newlib's single-lock malloc, because bevy_horizon's small-block cache is only compiled with its `vulkan` feature. bevy-horizon's notes measured a fifth of CPU samples in `_malloc_r`/`_free_r` on another game. Splitting `small_blocks.rs` into its own feature and using it behind `SaysWhenEmpty` is worth trying once a profile shows malloc.
- **Most of each frame isn't in the engine's own spans.** At about 230 ms/frame, the engine's spans add up to about 6 ms. The rest is Bevy systems and scheduling, which only get spans in a `--features profile` build (`bevy/trace`). That's also why `no spans seen` appears: it isn't a bug, and the spans do come back later in the same log. Run once with `BEVY_HORIZON_CPU_PROFILE=1`, and compare `NVF_PLAY_TEST_UPDATE_EXECUTOR=all` with `multi`. Set `BEVY_HORIZON_MEMORY_EVERY=0` while measuring: one `[Memory]` line cost 268 ms in `flush_logs_system`.

### 4. Startup: shader compiles overlap the record reads (verified from logs)

- The first launch spent about 646 s compiling 29 shaders in UAM, with 10–19 s for some small ones. That overlapped the 495 s record read. Later launches hit the cache (`read 768 bytes in 3.8 ms instead of compiling for 534 ms`). Keep `home/cache` between test runs before comparing load times.
- `texture::read 2270` is summed across threads against a 12 s frame, so it's about 19% of that frame. It covers the BSA read under the archive's lock plus zlib inflate (`fnv-vfs/src/lib.rs:735-752`), with no deko3d work. Split the span into read and inflate, and log `fnv-vfs`'s read counters. The later steady-state texture span is only 0.44 ms/frame.

### 5. deko3d backend (verified by reading against deko3d v0.5.0)

- **Likely crash on 3D texture copies.** `dkp_copy_buffer_image` reserves a fixed `begin(cmd, 96)` words (`bridge.c:1584`), but deko3d's copy emits about 28 words per slice. Bevy's 48³ tonemapping LUT needs about 1,344. No `cbAddMem` callback is set, so running out aborts with "out of command memory". `dkp_copy_image` (`begin(cmd, 128)`, line 1601) likely has the same problem. Fix: reserve `32 + 28 * depth`, or better, set `cbAddMem`.
- **Depth/stencil copies.** The adapter advertises `DEPTH_TEXTURE_AND_BUFFER_COPIES`, but the copy drops the aspect and uses the whole format's size. A stencil-only readback of `ZF32_X24S8` copies 8 bytes per texel into a buffer sized for 1. Stop advertising the feature until the aspect is handled.
- **Device lost after 4,096 uploads in one command buffer.** There are 16 arenas of 64 KiB, and each upload is rounded to 256 bytes (`bridge.c:1461`). After that, `require` fails and `dkp_submit` loses the queue.
- **Image descriptor heap of 4,096 slots** (`bridge.c:16`). That's fine for the menu and probably too small for the open world (hypothesis). 65,536 slots cost 2 MiB.
- **`dkp_fence_wait` holds `queue_lock` while it waits** (`bridge.c:1101-1136`), so every submit, present and poll waits behind it. Copy the fence, unlock, wait, then lock again.
- **Compressed texture layer stride** (`commands.rs:207`): `rows / block_height * row` should be `rows * row`, because wgpu already gives `rows` in blocks. This is latent; 2D arrays arrive one layer per region.
- `wgpu_deko3d::take_stats()` already counts block create/destroy, submits and fence waits. Logging it for the first 60 frames is cheap.

### 6. What checked out

- `ffi.rs` and `bridge.c` layouts and signatures, pointer lifetimes, memory block alignment, fence ordering, and no `dkQueueWaitIdle` on the hot path.
- The libc patch matches devkitA64 newlib for `struct stat` (104 bytes), `dirent`, `time_t`, the clocks, the `O_*` flags, errno and `pollfd`. Rust's pthread types are larger than newlib's, which is safe because they're opaque.
- The `threadCreate` wrapper and the `envSetNextLoad` extern declarations match libnx 4.12.0.
- Rerun `scripts/check_libc_abi.sh` against the SDK of the next build anyway, since the Containerfile tracks `latest`.

### Suggested next steps for "Where help is wanted"

1. **CPU:** give compute 3 threads on Horizon and set `RAYON_NUM_THREADS=3`. Then take one warm-cache profile with `BEVY_HORIZON_CPU_PROFILE=1`.
2. **Loading:** keep the shader cache between runs, then raise the rayon and read-pool counts one at a time and split `texture::read` into read and inflate. Fix the copy reservation before bigger textures hit it.
3. **Save loading:** use argv in `run_horizon`, bound the strings, and check `[Exit] PASS` in `log.txt`.
4. **Upstream:** restore the upstream `engine/Cargo.lock` and move the `bevy_horizon` dependency out of the committed manifest before proposing this upstream.
