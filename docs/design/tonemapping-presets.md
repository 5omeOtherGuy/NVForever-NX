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

A preset acts on three existing main-view stages:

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
   headroom is preserved; all grading, bloom, and post values still apply.

   **The sky under a curve override.** What writes display values into the HDR picture
   first runs them through the inverse of the main view's curve (`nvf_assets`
   `tone_input.wesl` `to_tonemap_input`, coded by `lights.rs` `ToneCurve`), so that the
   curve gives the colour back: the weather's colours on the sky meshes' cloud layers and
   stars (`sky.rs`, `sky.wesl`), and, with `NVF_TONEMAP=tony` only, the sky dome, the
   volumetric clouds (`volumetric_clouds.rs`) and the reflection sky's clouds
   (`reflection/clouds.rs`); under Physical lighting those three are linear light already
   and skip it [documented: `sky.wesl` header, `volumetric_clouds.rs` `compose_uniform`].
   `ToneCurve` knows only the display clip and Tony McMapface, and a preset does not change
   it: under an AgX or Blender Filmic override these inputs keep Tony McMapface's inverse
   and then go through the other curve, so they do not come back as the weather gives
   them; their colours shift with the curve [documented: `lights.rs` `tone_curve`; the
   size of the shift is not measured]. Inverse tables for the other curves are not part of
   stage 1.
2. **Bloom and halation** (`post.rs`): scales the HDR light glow's strength and adds
   optional low-frequency halation (`Bloom::low_frequency_boost`), and scales the enhanced
   bloom's strength and threshold offset on `PostEffects`. Respects the player's own
   graphics switches: if bloom or light glow is off in Graphics settings, a preset never
   forces it on.
3. **Post / lens effects** (`post.rs`, `imagespace.rs`): scales CAS sharpening on
   `PostEffects` (never doubling over FSR's RCAS) and lays optional post-grade warmth,
   vignette, and film grain through `imagespace.wesl`'s `photo_look` pass, composing
   cleanly when Photo Mode is open.

**Default** carries Bevy's default grading, the mode's own curve, neutral (`1.0` / `0.0`)
bloom and sharpening multipliers, and zero post effects, so vanilla, Enhanced, Physical
lighting, and HDR output are unchanged to the bit.

Other views (the Pip-Boy's menus as drawn into their own image, 3D scopes' lenses, the
character creator studio, minigames) take no visual preset. The Pip-Boy on the arm is not
one of them: the arms rig, the Pip-Boy model and the menus' image on its screen are drawn
in the main view, so they get the active preset's grading, curve, vignette and grain like
the rest of the view [documented: `engine/nvforever/src/main.rs`, the world camera's
`RenderLayers` include `sky::ARMS_LAYER`; `pipboy_arm.rs`].

## Built-in opt-in presets

Beside **Default**, two built-in opt-in presets ship in the `tonemap-preset` list (never
active by default; selecting one is strictly opt-in) [design]:

- **Default**: unchanged mode curve, neutral `ColorGrading::default()`, neutral bloom and
  post effects.
- **AgX Neutral**: `curve = "agx"` with neutral grading: AgX's highlight roll-off for the
  sun and bright light under Physical lighting. The weather's (`WTHR`) sky colours shift
  with it, as with any curve override (the sky under a curve override, above).
- **Mojave Filmic**: `curve = "agx"` with subtle warm golden highlight roll-off, dusty
  desert shadow warmth, and gentle solar halation.

## The values (`format = 1`)

All fields beyond `format` are optional; omitted keys take Default's values.

**Files of 0.9.0 and files for 0.9.0.** The released stage 1 (0.9.0) wrote and read only
`format`, `name` and three flat top-level keys, `exposure`, `contrast` and `highlights`
[documented: `tone_presets.rs` at tag v0.9.0, `from_toml` / `to_toml`]. Such a file loads
here unchanged, with one exception: a file named `AgX Neutral` or `Mojave Filmic` (any
case), which 0.9.0 accepted, is now left out because those names became built-ins; its log
line says so, and a saved pick of that name in `NVForever.ini` now gets the built-in. This
build writes those three keys at the top level too, and the newer keys in their tables, so
a file made here still gives its exposure, contrast and highlights on 0.9.0; 0.9.0 ignores
the other sections (curve, white balance, `[grade.*]`, `[bloom]`, `[post]`). This build
reads the three keys in either place (`[tonemapping]` wins when both have one).

Keys and tables this build does not read (a typo such as `[grade.shadow]`, `[Bloom]` or
`intesity`, or a newer build's section) are ignored, and the file still loads; each load of
the file logs one warning naming them, an unknown table once by its name, not its contents.

### Metadata (top level)

| Key | Type | Default | What it does |
|---|---|---|---|
| `format` | integer | required (`1`) | Format version; newer versions are refused with a logged reason |
| `name` | string | file stem | Preset display name (built-in names are reserved) |
| `author` | string | none | Optional creator credit for shared presets |
| `description` | string | none | Optional short summary of the preset's look |

### `[tonemapping]` (also read at the top level; `exposure`, `contrast` and `highlights` are written there)

| Value | Range | Default | What it does |
|---|---|---|---|
| `curve` | `default` / `tony_mc_mapface` / `agx` / `blender_filmic` | `default` | Optional tonemapper curve on the world camera (active under Physical lighting / linear tonemapping) |
| `exposure` | -3 … +3 EV | 0 | Exposure compensation, before the curve: `ColorGrading.global.exposure` |
| `contrast` | 0.5 … 1.5 | 1 | Contrast of shadows, midtones and highlights alike (`ColorGradingSection::contrast`, `0.5 + (c - 0.5) * contrast` in linear light [documented: `engine/vendor/bevy_core_pipeline/src/tonemapping.wesl` `sectional_color_grading`] — under Physical lighting, keep near `1.0` or pair with `[grade.shadows] lift` so dark linear shadows do not crush) |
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
exposure = 0.3
contrast = 1.1
highlights = 0.2

[tonemapping]
curve = "agx"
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
  built-in name is left out with a log line. For `AgX Neutral` and `Mojave Filmic`, which
  became built-ins after 0.9.0, the line says the name is now a built-in's and that the
  built-in is used for it.
- Keys and tables this build does not read are ignored with one warning per load naming
  them (the values, above).

The active preset is the settings row `tonemap-preset` (Graphics › Lighting and Effects),
kept in `NVForever.ini` by its name, so the look comes back after a restart. A name no
longer on disk falls back to Default.

## Live reload and A/B toggle

- **Live file reload**: while a user file preset is active, `tone_presets.rs` checks its
  file metadata every 0.5 s (zero filesystem work on Default or built-in presets). Saving
  an edit applies the new values immediately without a restart and posts a short corner
  notice. If a mid-edit save fails to parse or collides with a reserved name, the previous
  working look stays active on screen and a warning is logged once until the next save. If
  the save cannot be read (the file held by the editor or a virus scanner), the previous
  look stays, one warning is logged, and the file is read again at each check until it
  can be, so the save is not lost.
  (Renaming a preset's `name` inside the file updates the active session immediately; pick
  it again in Settings if the new name should also be saved to `NVForever.ini`.)
- **Instant A/B toggle**: **Toggle Visual Preset** (Controls › Additional Features, unbound
  by default [design]) switches live between the active preset and **Default** for quick
  side-by-side comparison. Picking a preset on the settings page clears bypass. Toggling
  a preset with a curve override switches the camera's `Tonemapping`; with no HDR camera
  the curve is part of the mesh pipelines' key [documented:
  `engine/vendor/bevy_pbr/src/render/mesh.rs`, `TONEMAP_IN_SHADER`], so that
  re-specialises the mesh pipelines and the first toggle each way may hitch [hypothesis].
  (Physical lighting always keeps the view HDR; `NVF_TONEMAP=tony` without light glow, an
  upscaler, volumetric clouds, HDR output and the other rows that need it does not
  [documented: `graphics.rs`, the main view's `Hdr`].)

## Stages

1. **The shareable preset file, live apply, live reload, and A/B toggle** (this page's
   values): presets read from `<NVForever home>\Tonemapping\`, built-in opt-in looks,
   tonemapping/grading + bloom/halation + post effects applied live, hot-reload on save,
   and an unbound A/B comparison binding.
2. **Time-of-day and interior/exterior lighting & atmosphere**: separate exterior
   day/sunset/night and interior multipliers for direct light, sky/ambient bounce, eye
   adaptation, AO, fog, and volumetric air.
3. **In-game panel, import/export, and optional `.cube` 3D LUTs** (building with `#4690`
   stages 2–3): live sliders over the game, duplicate/save/cancel, single-file import and
   export, and optional 3D LUT support.
