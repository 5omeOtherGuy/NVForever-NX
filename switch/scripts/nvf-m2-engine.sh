#!/bin/bash
# M2: cargo check --release de nvforever para aarch64-nintendo-horizon (bloqueos del engine).
cd "${NVF_ROOT:-$HOME/fnv/nvforever-switch-dk3d}" || exit 90
date +%s > "$HOME/nvf-m2-engine.start"
echo "=== engine check $(date -Is) ===" >> "$HOME/nvf-m2-engine.log"
podman run --rm --log-driver=none \
  -e JOBS=1 \
  -e BEVY_HORIZON_UAM_LIB=/proj/bevy-horizon/deko3d/lib \
  -v bh-cargo-registry:/usr/local/cargo/registry \
  -v "${NVF_ROOT:-$HOME/fnv/nvforever-switch-dk3d}:/proj:z" \
  -w /proj/NVForever/engine \
  bevy-horizon-toolchain:local sh -lc '
    set -e
    export PATH=/opt/devkitpro/devkitA64/bin:$PATH
    # std se arma como su propio workspace y no ve el [patch] de libc: se le mueve el Cargo.lock
    # al libc parcheado antes de compilar, igual que scripts/build.sh de nv-rs.
    STD_LIB="$(rustc --print sysroot)/lib/rustlib/src/rust/library"
    CFG="--config /proj/bevy-horizon/.cargo/config.toml --config /proj/bevy-horizon/.cargo/bevy-0.20.toml"
    cargo update -p libc --precise 0.2.190 $CFG
    cargo update -p libc --manifest-path "$STD_LIB/Cargo.toml" $CFG
    if grep -A2 "^name = \"libc\"" "$STD_LIB/Cargo.lock" | grep -q "^source = "; then
      echo "ERROR: std usaria el libc de crates.io, no el parcheado" >&2
      exit 1
    fi
    echo "=== std: $(grep -A2 "^name = \"libc\"" "$STD_LIB/Cargo.lock" | tr "\n" " ")"
    cargo check --release -j 1 -Z build-std=core,alloc,std -Z json-target-spec \
      --target /proj/bevy-horizon/aarch64-nintendo-horizon.json \
      --config /proj/bevy-horizon/.cargo/config.toml \
      --config /proj/bevy-horizon/.cargo/bevy-0.20.toml \
      -p nvforever --bin nvforever' >> "$HOME/nvf-m2-engine.log" 2>&1
rc=$?
echo "EXIT=$rc" >> "$HOME/nvf-m2-engine.log"
date +%s > "$HOME/nvf-m2-engine.end"
exit $rc
