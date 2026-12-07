# Hello code mod

Install the guest target with `fnvtool codemod doctor --install`, then run
`fnvtool codemod build` from this folder. The command writes `mod.wasm`
and validates it against `codemod.toml`.

The guest logs a greeting during initialization using the code-mod ID,
version, simulation time, and a random number from the host.

To create a standalone project with the same guest, run
`fnvtool codemod new <id>`.
