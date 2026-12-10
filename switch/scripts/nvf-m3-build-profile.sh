#!/bin/bash
# M3: build --release de nvforever para Horizon (con link) y el NRO. Claude, 3/12/2026.
cd "${NVF_ROOT:-$HOME/fnv/nvforever-switch-dk3d}" || exit 90
LOG="$HOME/nvf-m3-build.log"
echo "=== M3 build $(date -Is) ===" >> "$LOG"
podman run --rm --log-driver=none \
  -e BEVY_HORIZON_UAM_LIB=/proj/bevy-horizon/deko3d/lib \
  -e CARGO_PROFILE_RELEASE_LTO=off \
  -e CARGO_PROFILE_RELEASE_DEBUG=0 \
  -e CARGO_PROFILE_RELEASE_STRIP=none \
  -v bh-cargo-registry:/usr/local/cargo/registry \
  -v "${NVF_ROOT:-$HOME/fnv/nvforever-switch-dk3d}:/proj:z" \
  -v "$PWD/NVForever/engine/horizon/Cargo.lock:/proj/NVForever/engine/Cargo.lock:ro" \
  -w /proj/NVForever/engine \
  bevy-horizon-toolchain:local sh -lc '
    set -e
    export PATH=/opt/devkitpro/devkitA64/bin:/opt/devkitpro/tools/bin:$PATH
    STD_LIB="$(rustc --print sysroot)/lib/rustlib/src/rust/library"
    CFG="--config /proj/bevy-horizon/.cargo/config.toml --config /proj/bevy-horizon/.cargo/bevy-0.20.toml"
    cargo update -p libc --manifest-path "$STD_LIB/Cargo.toml" $CFG
    if grep -A2 "^name = \"libc\"" "$STD_LIB/Cargo.lock" | grep -q "^source = "; then
      echo "ERROR: std usaria el libc de crates.io" >&2; exit 1
    fi
    cargo build --release --locked -j 1 --features profile -Z build-std=core,alloc,std,panic_abort -Z json-target-spec \
      --target /proj/bevy-horizon/aarch64-nintendo-horizon.json $CFG \
      -p nvforever --bin nvforever
    OUT=target/aarch64-nintendo-horizon/release
    nacptool --create "NVForever (deko3d)" "NVForever + bevy-horizon" "0.9.0-switch" "$OUT/nvforever.nacp"
    elf2nro "$OUT/nvforever" "$OUT/nvforever.nro" --nacp="$OUT/nvforever.nacp" --icon=/proj/NVForever/switch/icon.jpg
    ls -la "$OUT/nvforever.nro"' >> "$LOG" 2>&1
rc=$?
echo "EXIT=$rc $(date -Is)" >> "$LOG"
exit $rc
