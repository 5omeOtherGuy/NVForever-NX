# Visual and tonemapping presets (#4690)

Shareable, ENB-style looks for the main view: a preset is one human-readable TOML file
controlling tonemapping, colour grading, bloom/halation, and post effects, picked on the
settings page, reloaded live when edited on disk, toggled A/B against Default with an
optional keybind, and shared as one small file. An optional improvement over the original,
not the original game's behaviour [design, #4690]. Off by default: the built-in **Default**
preset changes nothing, so every rendering mode keeps its shipped look to the bit.

## Where a preset acts

The main view's default tonemapper curve is one of two today (`nvforever` `lights.rs`
`ToneCurve`):

- **Clipped**: the display-value look (the original's lighting), the light clipped at white
  (`GAME_CLIP`; `GAME_HDR` with HDR output, `docs/design/hdr-output.md`).
- **Tony McMapface**: Bevy's linear-light curve, under Physical lighting
  (`graphics-enhanced.md` §3.25) or `NVF_TONEMAP=tony`.

A preset acts on five existing main-view stages:

1. **Tonemapping and colour grading** (`tone_presets.rs`): applied through Bevy's own
   `ColorGrading` on the world camera (`bevy::render::view::ColorGrading`), which runs
   before the curve [documented: `engine/vendor/bevy_core_pipeline/src/tonemapping.wesl`
   `tone_mapping`]. Eye adaptation still applies on top: Bevy's auto exposure adds its
   exposure to the grading's [documented:
   `engine/vendor/bevy_post_process/src/auto_exposure/auto_exposure.wesl`,
   `view.color_grading.exposure += exposure`]. When a preset requests a curve override
   (`agx`, `blender_filmic`, `tony_mc_mapface`), the world camera's `Tonemapping`
   component switches live **only when a linear-light curve is active** (Physical lighting
   or `NVF_TONEMAP=tony`). In display-value mode, the camera keeps the mode's own slot so
   display-encoded scenes are never double-curved and HDR output's unclipped `GAME_HDR`
   headroom is preserved; all grading, bloom, and post values still apply. (Display-value
   shader inputs that pre-invert the tonemapper via `tone_input.wesl` keep Tony
   McMapface's inverse under linear-light curve overrides, so switching curves visibly
   reshapes sky and highlight roll-off as intended.)
2. **Bloom and halation** (`post.rs`): scales the HDR light glow's strength and adds
   optional low-frequency halation (`Bloom::low_frequency_boost`), and scales the enhanced
   bloom's strength and threshold offset on `PostEffects`. Respects the player's own
   graphics switches: if bloom or light glow is off in Graphics settings, a preset never
   forces it on.
3. **Post / lens effects** (`post.rs`, `imagespace.rs`): scales CAS sharpening on
   `PostEffects` (never doubling over FSR's RCAS) and lays optional post-grade warmth,
   vignette, and film grain through `imagespace.wesl`'s `photo_look` pass, composing
   cleanly when Photo Mode is open.
4. **Time-of-day and interior/exterior lighting** (`sky.rs`, `physical_ibl.rs`, `ssao.rs`):
   multiplies direct sun/moon (or interior directional) illuminance, sky dome & physical
   IBL intensity, ambient brightness, and ambient occlusion strength separately for
   exterior **day**, **sunrise/sunset**, **night**, and **interior** scenes, blending
   smoothly across sun elevation (`<= -6°` night, `-6°..+4°` night→sunset, `+4°..+18°`
   sunset→day, `>= +18°` day).
5. **Eye adaptation and atmosphere** (`eye_adapt.rs`, `sky.rs`, `aerial.rs`, `haze.rs`,
   `shafts.rs`, `medium_air_light.rs`): adds an optional EV bias and speed multiplier to
   eye adaptation, scales fog density, desert haze density, sky dome saturation (with
   horizon fog and aerial perspective aligned; water and reflection sky consumers stay
   unscaled), and light shafts / volumetric light strength while respecting off switches
   in Graphics settings.

**Default** carries Bevy's default grading, the mode's own curve, neutral (`1.0` / `0.0`)
bloom, sharpening, lighting, adaptation, and atmosphere multipliers, and zero post
effects, so vanilla, Enhanced, Physical lighting, and HDR output are unchanged to the bit.

Other views (the Pip-Boy, 3D scopes' lenses, the character creator studio, minigames) take
no visual preset.

## Built-in opt-in presets

Beside **Default**, two built-in opt-in presets ship in the `tonemap-preset` list (never
active by default; selecting one is strictly opt-in) [design]:

- **Default**: unchanged mode curve, neutral `ColorGrading::default()`, neutral bloom and
  post effects.
- **AgX Neutral**: `curve = "agx"` with neutral grading — smoother bright-sky and solar
  highlight roll-off under Physical lighting without altering base-game `WTHR` hues.
- **Mojave Filmic**: `curve = "agx"` with subtle warm golden highlight roll-off, dusty
  desert shadow warmth, and gentle solar halation.

## The values (`format = 1`)

All fields beyond `format` are optional; omitted keys take Default's values. Existing
stage-1 files with flat top-level `exposure`, `contrast`, and `highlights` (or `[grade.*]`
tables) continue to load identically alongside the sectioned layout below.

### Metadata (top level)

| Key | Type | Default | What it does |
|---|---|---|---|
| `format` | integer | required (`1`) | Format version; newer versions are refused with a logged reason |
| `name` | string | file stem | Preset display name (built-in names are reserved) |
| `author` | string | none | Optional creator credit for shared presets |
| `description` | string | none | Optional short summary of the preset's look |

### `[tonemapping]` (also accepted at top level for stage-1 compatibility)

| Value | Range | Default | What it does |
|---|---|---|---|
| `curve` | `default` / `tony_mc_mapface` / `agx` / `blender_filmic` | `default` | Optional tonemapper curve on the world camera (active under Physical lighting / linear tonemapping) |
| `exposure` | -3 … +3 EV | 0 | Exposure compensation, before the curve: `ColorGrading.global.exposure` |
| `contrast` | 0.5 … 1.5 | 1 | Contrast of shadows, midtones and highlights alike (`ColorGradingSection::contrast`, `0.5 + (c - 0.5) * contrast` in linear light — under Physical lighting, keep near `1.0` or pair with `[grade.shadows] lift` so dark linear shadows do not crush) |
| `highlights` | 0 … 1 | 0 | Highlight roll-off: the highlights' gain lowered by up to half (`highlights.gain *= 1 - 0.5 x`), so bright light reaches the curve's shoulder later |
| `temperature` | -0.5 … +0.5 | 0 | CIE x white balance offset (`ColorGrading.global.temperature`; positive = warmer) |
| `tint` | -0.5 … +0.5 | 0 | CIE y white balance offset (`ColorGrading.global.tint`; positive = magenta, negative = green) |
| `post_saturation` | 0 … 2 | 1 | Saturation applied after the tonemapper curve (`ColorGrading.global.post_saturation`) |

Optional per-section sub-tables (`[grade.shadows]`, `[grade.midtones]`,
`[grade.highlights]`):

| Value | Range | Default | What it does |
|---|---|---|---|
| `saturation` | 0 … 2 | 1 | Pre-tonemap saturation for that luminance section |
| `gamma` | 0.5 … 2 | 1 | ASC CDL gamma (`1 / gamma` exponent: `> 1` lifts that section, `< 1` darkens it) |
| `gain` | 0.25 … 2 | 1 | ASC CDL linear multiplier for that section (multiplied by highlight roll-off on highlights) |
| `lift` | -0.25 … +0.25 | 0 | ASC CDL additive offset for that section |

### `[bloom]`

| Value | Range | Default | What it does |
|---|---|---|---|
| `intensity` | 0 … 3 | 1 | Multiplier on active bloom and HDR light-glow strength (`0` silences glow; `1` unchanged) |
| `threshold` | -0.5 … +1.0 | 0 | Additive offset on the enhanced bloom's threshold (`0` unchanged) |
| `halation` | 0 … 0.7 | 0 | Low-frequency boost added to HDR light glow for wider solar/lamp halation (`0` unchanged) |

### `[post]`

| Value | Range | Default | What it does |
|---|---|---|---|
| `sharpening` | 0 … 2 | 1 | Multiplier on active CAS sharpening strength (`0` off; `1` unchanged; skipped while FSR RCAS runs) |
| `warmth` | -1 … +1 | 0 | Post-grade warmth shift (`-1` cool blue to `+1` warm orange; `0` unchanged) |
| `vignette` | 0 … 1 | 0 | Edge darkening towards the corners (`0` off) |
| `film_grain` | 0 … 1 | 0 | Animated fine film grain (`0` off) |

### `[lighting]` (time-of-day & interior/exterior)

Base multipliers may be set directly under `[lighting]` (inherited by all four periods),
under `[lighting.exterior]` (inherited by exterior `day`, `sunset`, and `night`), or per
period in `[lighting.exterior.day]`, `[lighting.exterior.sunset]`,
`[lighting.exterior.night]`, and `[lighting.interior]`:

| Value | Range | Default | What it does |
|---|---|---|---|
| `sun` | 0 … 3 | 1 | Direct sun/moon (or interior directional) illuminance multiplier |
| `sky` | 0 … 3 | 1 | Sky dome brightness (including physical sky), aligned horizon fog & aerial perspective, and exterior physical IBL multiplier *(unused in `[lighting.interior]`, where the dome is hidden and IBL reads `ambient` only; water and reflection sky consumers stay unscaled; when an authored PBR pack mounts `ReflectionCube`, `sky` still scales the dome while reflection-cube IBL intensity stays fixed)* |
| `ambient` | 0 … 3 | 1 | Ambient light brightness and physical IBL multiplier *(combined `sky × ambient` IBL multiplier is capped at `4.0`; when an authored PBR pack mounts `ReflectionCube`, reflection-cube IBL intensity stays fixed)* |
| `ao` | 0 … 2 | 1 | Ambient occlusion strength multiplier (respects AO off switch) |

### `[adaptation]`

| Value | Range | Default | What it does |
|---|---|---|---|
| `ev_bias` | -2 … +2 EV | 0 | Exposure bias added to eye adaptation's target luminance (respects Eye adaptation off switch) |
| `speed` | 0.1 … 4 | 1 | Multiplier on eye adaptation brighten/darken speed (clamped to `0.25..=40` EV/s; leaves instant `Eye Adapt Speed <= 0` image spaces instant) |

### `[atmosphere]`

| Value | Range | Default | What it does |
|---|---|---|---|
| `fog_density` | 0 … 3 | 1 | Fog distance/density multiplier (`0` clears fog while leaving desert haze intact; non-zero values scale fog near/far by `1 / fog_density`, which also scales desert haze reach proportionally) |
| `haze` | 0 … 3 | 1 | Desert haze density multiplier (respects Desert haze off switch) |
| `sky_saturation` | 0 … 2 | 1 | Sky dome saturation multiplier outdoors (`1` unchanged; horizon fog and aerial perspective follow) |
| `shafts` | 0 … 3 | 1 | Light shafts and volumetric light strength multiplier (respects off switches; volumetric air strength is capped at `2.0`) |

### `[lut]` (optional `.cube` 3D LUT)

| Value | Range | Default | What it does |
|---|---|---|---|
| `file` | relative `.cube` path | none | Adobe `.cube` 3D LUT (`LUT_3D_SIZE` 2…65, optional `DOMAIN_MIN`/`DOMAIN_MAX` or `LUT_3D_INPUT_RANGE` defaulting to `0..1`, RGB triples ordered R fastest then G then B `[documented: Adobe Cube LUT Specification 1.0]`) inside `<NVForever home>\Tonemapping\`. The path is checked as text, the same on every platform: relative, `/` or `\` as separators, no `:`, no `< > " \| ? *`, no control characters, no empty, `.` or `..` segment, no segment ending in a dot or a space, no Windows device name as a segment (`CON`, `PRN`, `AUX`, `NUL`, `COM1`…, `LPT1`…), ending in `.cube`. The folder and the file must both resolve and the file must lie inside the folder: a link pointing out of it is refused, and so is anything that does not resolve. At most 32 MiB; 1D LUTs and a `DOMAIN` that is not finite or narrower than 1/1024 are refused |
| `strength` | 0 … 1 | 1 | Blend weight between the ungraded picture (`0`) and the 3D LUT (`1`). Applied post-tonemap before `ImageSpaceGrade` so Pip-Boy screen pixels, IMAD fades, VATS, and letterbox bars stay intact; with HDR output a channel above `1.0` is held to 1 for the lookup (the LUT is read at 1 on that axis) and the part above 1 is added back unchanged: a LUT that maps white to off-white tints highlights as well. Continuous at `1.0`; like `ImageSpaceGrade` the LUT works on the picture held to 1 (with SDR output nothing is above 1). Zero GPU work when absent or `0` |

All values and ranges are `[design]`.

Display calibration and hardware quality settings are never part of a preset: HDR output's
paper white and peak brightness (`hdr-output.md`), resolution, and graphics quality tiers
stay local to each player's machine so a shared preset never overrides another screen's
calibration or performance settings.

## The file

One preset per file, in `<NVForever home>\Tonemapping\<name>.toml`
(`docs/design/install-layout.md`; never the game's folders), human-readable and editable by
hand:

```toml
# NVForever visual preset (docs/design/tonemapping-presets.md)
format = 1
name = "Warm dusk"
author = "Example"
description = "Golden sunset highlights with soft halation and subtle vignette."

[tonemapping]
curve = "agx"
exposure = 0.3
contrast = 1.1
highlights = 0.2
temperature = 0.04
post_saturation = 1.04

[grade.shadows]
saturation = 0.96
lift = 0.002

[bloom]
intensity = 1.15
halation = 0.2

[post]
sharpening = 0.9
vignette = 0.1
film_grain = 0.03
```

- `format` is 1; a file of a newer format is listed as unreadable, not guessed at.
- A value out of its range is held to it; a missing value takes Default's.
- A file that does not parse is left out of the list, with a log line naming it and why.
- Built-in names (`Default`, `AgX Neutral`, `Mojave Filmic`) are reserved; a file using a
  built-in name is left out.

The active preset is the settings row `tonemap-preset` (Graphics › Lighting and Effects),
kept in `NVForever.ini` by its name, so the look comes back after a restart. A name no
longer on disk falls back to Default.

## Live reload and A/B toggle

- **Live file reload**: while a user file preset is active, `tone_presets.rs` checks its
  file metadata every 0.5 s (zero filesystem work on Default or built-in presets). Saving
  an edit applies the new values immediately without a restart and posts a short corner
  notice. If a mid-edit save fails to parse or collides with a reserved name, the previous
  working look stays active on screen and a warning is logged once until the next save.
  (Renaming a preset's `name` inside the file updates the active session immediately; pick
  it again in Settings if the new name should also be saved to `NVForever.ini`.)
- **Instant A/B toggle**: **Toggle Visual Preset** (Controls › Additional Features, unbound
  by default [design]) switches live between the active preset and **Default** for quick
  side-by-side comparison. Picking a preset on the settings page clears bypass.
- **`.cube` reload and cost** [design]: while the active preset names a `.cube`, `lut.rs`
  checks the file's metadata every 0.5 s and loads it again when it changes; a save that
  fails to load keeps the last good LUT on screen and logs once. The loaded LUT and its
  texture stay while the A/B toggle, the creator studio or a preset without a LUT turns the
  pass off, so turning it back on reads nothing and its first frame is graded. Known cost: a
  new load (a preset naming a different `.cube`, or a save on disk) reads and parses the file
  on the main thread (a 65^3 file is 274,625 lines), a short hitch; the first LUT loaded for a
  screen format waits for its pipeline to compile, and frames until then are ungraded.

## Stages

1. **The shareable preset file, live apply, live reload, and A/B toggle**: presets read
   from `<NVForever home>\Tonemapping\`, built-in opt-in looks, tonemapping/grading +
   bloom/halation + post effects applied live, hot-reload on save, and an unbound A/B
   comparison binding.
2. **Time-of-day and interior/exterior lighting & atmosphere** (this page's `[lighting]`,
   `[adaptation]`, and `[atmosphere]` sections): separate exterior day/sunset/night and
   interior multipliers for direct light, sky/ambient bounce, eye adaptation, AO, fog,
   haze, sky saturation, and light shafts / volumetric air.
3. **Optional `.cube` 3D LUTs** (this page's `[lut]` section, `lut.rs` and `lut.wesl`):
   a preset may name a `.cube` file in the Tonemapping folder, applied after tonemapping
   at a set strength and reloaded live when the file changes on disk.

An in-game preset editor (live sliders over the game, duplicate/save/cancel) together with
single-file preset import and export is a later, separate piece, not part of these stages.
