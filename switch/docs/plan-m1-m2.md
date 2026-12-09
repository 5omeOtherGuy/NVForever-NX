# Plan de M1 y M2 (propuesto el 2026-12-02, antes de compilar para la consola)

Este plan se escribió con el paso 0 cerrado (`docs/pasos/00.md`) y sin haber compilado nada para
`aarch64-nintendo-horizon` todavía. Todo lo que dice "medido" está en este equipo; lo que es
estimación dice "estimado".

## Lo que ya está en el equipo (medido)

| Pieza | Estado |
|---|---|
| `~/fnv/nvforever-switch-dk3d/NVForever` | worktree de NVForever en `268478841` |
| `~/fnv/repos/bevy-horizon-deko3d` | el zip `bevy-horizon-deko3d.zip` descomprimido, **sin git**, más `deko3d/lib` ya construido el 25/11: `libuam.a` (6.478.888 B), `libdeko3d_bh.a` (3.400.196 B), `libdeko3dd_bh.a` |
| `patches/` del deko3d | `bevy-0.18`, `wgpu` 29, `wgpu-hal`, `naga`, `rustix`, `polling`, `uam`, `deko3d`… **no hay `bevy-0.20`** |
| `~/fnv/repos/bevy-horizon` (variante NVK) | ya tiene `patches/bevy-0.20/` y features `bevy_0_20`/`render_0_20`: es la referencia para portar |
| Imágenes podman | `localhost/bevy-horizon-toolchain:local` (10 días), `localhost/bevy-horizon-uam:local` (6 días) |
| `crates/wgpu_deko3d` | backend deko3d para **wgpu 30** vía `Cargo.wgpu-30.toml` + `scripts/vendor_deko3d.sh` |
| Rama `switch-nvk-intento-2026-11` | los parches resueltos del intento NVK (gating del engine), como referencia |

Dato importante del deko3d: `crates/bevy_horizon` sólo declara `bevy_0_18` y `bevy_0_19`; NVForever
usa **Bevy 0.20.1**. Ese es el trabajo real de M2, no el backend.

---

## M1 — `hello_switch` con `FEATURES=deko3d` en la consola

Objetivo: probar la cadena deko3d de punta a punta con el ejemplo, antes de meter el engine.

1. **Traer bevy-horizon al proyecto.** Copiar `~/fnv/repos/bevy-horizon-deko3d` a
   `~/fnv/nvforever-switch-dk3d/bevy-horizon` con `cp -a` (sin git: no hay repo que versionar).
   Así el engine podrá depender de `../../../bevy-horizon/crates/bevy_horizon` igual que en el
   intento anterior (desde `engine/nvforever` eso resuelve a `nvforever-switch-dk3d/bevy-horizon`).
   Las libs de `deko3d/lib` ya están: **no** hay que correr `scripts/build_uam.sh`.
2. **Build del ejemplo** (segundo plano, log propio, cgroup propio para no repetir el oomd):

   ```
   cd ~/fnv/nvforever-switch-dk3d/bevy-horizon
   CONTAINER_ENGINE=podman JOBS=2 FEATURES=deko3d scripts/build_example.sh hello_switch
   ```

   Salida esperada: `hello_switch.nro` en la raíz del repo. Si falla por `libuam.a`/`libdeko3d_bh.a`,
   el mensaje lo dice y se rehace `scripts/build_uam.sh` (imagen `bevy-horizon-uam:local` ya está).
   Estimado: 10–25 min con `JOBS=2` (Bevy 0.19 completo; no hay medición previa en este equipo).
3. **Subir por FTP** a `sdmc:/switch/nvforever-dk3d/hello/hello_switch.nro` y verificar el SHA-256
   bajando el archivo de la SD. La carpeta `sdmc:/switch/nvforever-dk3d/` es **nuestra**; el juego
   de `sdmc:/switch/fnv-game-link/Data` no se toca.
4. **Corrida: la abre el usuario a mano.** No se navega el HOME con botones y no se lanza el NRO.
   Aviso «listo para abrir» y arranco un **monitor pasivo**: consulta sys-agent `:6000` hasta ver
   el titleId, saca capturas, y al terminar baja `log.txt` (y reportes de crash nuevos).
   Evidencia esperada: cubo girando, stick lo gira, (A) cambia el color, (−)+(+) muestra FPS,
   (+) sale y el log termina en `[Exit] PASS`.
5. Nota en `docs/pasos/01.md` con las capturas, el log y el SHA.

**Riesgo principal:** el primer arranque compila 33 shaders con UAM en la consola (6,1 s medidos en
la doc de bevy-horizon) y escribe la caché en `sdmc:/.deko3d/shader_cache`. El segundo arranque es
el que se parece a lo definitivo.

---

## M2 — `nvforever` compila para `aarch64-nintendo-horizon` con deko3d

Objetivo de M2: `cargo check --release -p nvforever --bin nvforever` **verde** para Horizon, sin
openssl, sin `raw_vulkan_init`, sin features de escritorio, usando `bevy_horizon` con `deko3d` y
`wgpu_deko3d` vendorizado. Después el build completo y el NRO.

### M2.a — `bevy_horizon` con Bevy 0.20 en la variante deko3d

Portar desde `~/fnv/repos/bevy-horizon` (variante NVK, ya hecho) a la copia del proyecto:

- `patches/bevy-0.20/`: `wgpu` 30.0.1, `wgpu-core`, `wgpu-core-deps-*`, `bevy_asset`, `bevy_tasks`,
  `polling`, `rustix` 1.1.5 (sockaddr de newlib), `bevy_macro_utils` (leer
  `[target.*.dependencies]`). **`wgpu-hal` y `naga` no**: el engine los vendoriza / el deko3d trae
  los suyos, y Cargo rechaza parchear dos veces.
- `.cargo/bevy-0.20.toml` con la tabla `[patch]` adaptada a esta copia.
- `crates/bevy_horizon`: features `bevy_0_20` y `render_0_20` con sus `extern crate … as …`, y
  `lib.rs` exigiendo exactamente una de las tres.
- `crates/wgpu_deko3d`: usar el manifiesto de wgpu 30 (`Cargo.wgpu-30.toml` → `Cargo.toml` del
  vendor) y el feature `wgpu-30`.
- Verificación barata: `cargo check` de la sonda `~/fnv/repos/horizon-probe-020` apuntando a la
  copia nueva (2 min medidos en el intento anterior con NVK; con deko3d debería ser parecido).

### M2.b — vendorizar deko3d en el engine

- `scripts/vendor_deko3d.sh ~/fnv/nvforever-switch-dk3d/NVForever/engine` → deja
  `engine/third_party/wgpu_deko3d` (fuente + `native/` + `build.rs` + manifiesto de wgpu 30).
- El engine ya vendoriza `wgpu-hal` 30 en `engine/vendor/wgpu-hal`: hay que sumarle los dos
  accesores que el backend necesita (`BufferBinding::buffer`, `InstanceError::new`) si no están.
- `BEVY_HORIZON_UAM_LIB` apuntando a `nvforever-switch-dk3d/bevy-horizon/deko3d/lib`.

### M2.c — gating del engine (reusar lo resuelto, no reinventarlo)

Todo esto ya está resuelto en la rama `switch-nvk-intento-2026-11` y se trae archivo por archivo
con `git show switch-nvk-intento-2026-11:<ruta>`:

- `bevy` partido por target en `nvforever`, `nvf-assets`, `nvf-play`, `nvf-viewer`
  (`[target.'cfg(target_os = "horizon")']` con `bevy = "=0.20.1"` sin `default_platform`).
- `nvf-dlss-files` y `winit` (icono) fuera en Horizon; stubs `dlss_horizon.rs`,
  `dlss_download_horizon.rs`, `window_icon_horizon.rs` montados con `#[path]`.
- `nvf-play/src/cursor_horizon.rs`, sin `custom_cursor`.
- `handoff.rs`: `ParkedLoop` y `placement` con versión Horizon.
- `#[global_allocator]` del engine gateado (en Horizon manda el de `bevy_horizon`).
- Link: `-lgcc`, `sysbase`, wraps de `threadCreate`/`fchmod`/`rename`/`rmdir`, `libloading`/`ash`
  fuera.
- `main`: `bevy_horizon::init_switch_logging` + `HorizonPlugin` + `deko3d::render_creation()` en
  `RenderPlugin`; `std::env::args()` vacío en NRO → anteponer `nvforever`.
- `engine/Cargo.lock` tiene que fijar las versiones parcheadas (`bevy_macro_utils`, `rustix 1.1.5`).

Diferencia con el intento NVK: **se enciende `deko3d` y no `vulkan`**, no hay `raw_vulkan_init` ni
NVK, y el backend es `wgpu_deko3d` en vez de wgpu-hal/Vulkan.

### M2.d — build y NRO

1. `cargo check --release -p nvforever --bin nvforever --target aarch64-nintendo-horizon` dentro
   del contenedor (rápido: 1–3 min si el `target/` está caliente).
2. Build completo con `scripts/build_game.sh` (`game_dir=engine`, `package=nvforever`,
   `bin=nvforever`, `JOBS=2`, `CARGO_ARGS` con los features del engine). El NRO sale en
   `engine/target/aarch64-nintendo-horizon/release/nvforever.nro`.
3. Nota en `docs/pasos/02.md` con el exit, el tamaño del NRO y los errores reales.

**Estimado:** el check es barato; el build completo, con `JOBS=2` en 2 núcleos y compilando std +
Bevy + engine + UAM, es de **1,5 a 2,5 h** (el intento NVK tardó 106 min en un full con std). Va en
segundo plano con log y sin cortarlo.

---

## Decisiones que necesito antes de empezar

1. **Espacio.** `/` está al 93 % con **16 G libres**. `engine/target/aarch64-nintendo-horizon`
   tiene **43 G** de artefactos del intento viejo (que no se retoma). Para M2 conviene borrarla;
   no se borra nada sin autorización.
2. **Alcance de M1.** ¿M1 se queda en `hello_switch` (como está escrito), o querés que M1 ya incluya
   el NRO de NVForever que arranca y escribe log (lo que acá llamamos M3)? El plan de arriba asume
   lo primero.
