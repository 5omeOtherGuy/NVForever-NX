# Hello code mod

Install the guest target with `fnvtool codemod doctor --install`, then run
`fnvtool codemod build` from this folder. The command writes `mod.wasm`
and validates it against `codemod.toml`.

The guest logs a greeting during initialization using the code-mod ID,
version, simulation time, and a random number from the host. It registers
`Hello_Add a b` and stores the number of successful calls in the save.
Use `fnvtool codemod watch . --once` for a non-interactive build and check,
or `fnvtool codemod package .` to make a mod-manager ZIP in the parent directory. Use `--out` for a different
location outside the input directory.

To create a standalone project with the same guest, run
`fnvtool codemod new <id>`.
