# Check depth and stencil copy validation

Run this probe without game data. It checks three `StencilOnly` transfers on a
`Depth32FloatStencil8` texture. It then checks color upload and readback byte for
byte, including one pixel that changes only if the depth and stencil tests work.

## Run on a Linux host

From `switch/bevy-horizon`, run against a Vulkan driver with `DEPTH32FLOAT_STENCIL8`
and `DEPTH_TEXTURE_AND_BUFFER_COPIES`. Mesa llvmpipe works.

```sh
cargo run --manifest-path probes/depth_stencil_copy/Cargo.toml
```

The probe first checks that the requests pass validation. It then hides the copy
flag on a second adapter from the same driver and checks that each request fails
with the missing-flag error. This exercises wgpu 30 validation without deko3d.

## Run on a physical Switch

Use the [Switch build environment](../../docs/building.md) with the patched
libc in the Rust sysroot lockfile and the deko3d and UAM libraries from
`scripts/build_uam.sh`. From `switch/bevy-horizon`, build the standalone NRO:

```sh
cargo build --release --manifest-path probes/depth_stencil_copy/Cargo.toml \
    -Z build-std=core,alloc,std,panic_abort -Z json-target-spec \
    --target aarch64-nintendo-horizon.json
out=probes/depth_stencil_copy/target/aarch64-nintendo-horizon/release
elf2nro "$out/depth_stencil_copy" "$out/depth_stencil_copy.nro"
```

Launch the NRO and check the SD card log. It must name deko3d, report a missing
copy flag for all three transfers, and end with `color upload/readback and
depth/stencil rendering passed`.
