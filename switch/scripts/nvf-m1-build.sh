#!/bin/bash
# M1: build de hello_switch con FEATURES=deko3d (bevy-horizon-deko3d).
# Corre en su propio cgroup para que systemd-oomd no mate la app de escritorio.
cd "${NVF_ROOT:-$HOME/fnv/nvforever-switch-dk3d}/bevy-horizon" || exit 90
date +%s > "$HOME/nvf-m1-build.start"
echo "=== M1 hello_switch $(date -Is) pid=$$ ===" >> "$HOME/nvf-m1-hello.log"
CONTAINER_ENGINE=podman JOBS="${JOBS:-2}" FEATURES=deko3d \
  scripts/build_example.sh hello_switch "NVForever Deko3d Test" >> "$HOME/nvf-m1-hello.log" 2>&1
rc=$?
echo "EXIT=$rc" >> "$HOME/nvf-m1-hello.log"
date +%s > "$HOME/nvf-m1-build.end"
exit $rc
