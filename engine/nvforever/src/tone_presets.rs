//! Visual and tonemapping presets (#4690; docs/design/tonemapping-presets.md): shareable,
//! ENB-style looks for the main view laid on the world camera's tonemapping pass
//! ([`ColorGrading`] and, under linear-light tonemapping, [`Tonemapping`]), bloom/halation
//! (`post.rs`), and post/lens effects (`imagespace.rs`). An optional improvement over the
//! original, not the original game's behaviour [design].
//!
//! - **Default** is built in and carries Bevy's default grading, the rendering mode's own
//!   curve, neutral bloom/sharpening multipliers (`1.0` / `0.0`), and zero post effects, so
//!   vanilla, Enhanced, Physical lighting, and HDR output are unchanged to the bit.
//! - Additional built-in opt-in presets (`AgX Neutral`, `Mojave Filmic`) sit beside Default
//!   as opt-in choices on the `tonemap-preset` row and are never active by default.
//! - User presets are shareable TOML files (`format = 1`, backward-compatible with stage-1
//!   flat tonemapping files) in `<NVForever home>\Tonemapping\` (read at the start;
//!   [`TonePreset::from_toml`]). Editing the active file on disk reloads it live without a
//!   restart (`watch_active_preset`), and **Toggle Visual Preset** (Controls > Additional
//!   Features, unbound by default) compares the active preset against Default live.
//! - The eye adaptation still applies: Bevy's auto exposure adds its exposure to the grading's
//!   [documented: engine/vendor/bevy_post_process/src/auto_exposure/auto_exposure.wesl,
//!   `view.color_grading.exposure += exposure`].

use crate::fly::FlyCam;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::prelude::*;
use bevy::render::view::{ColorGrading, ColorGradingSection};
use nvf_play::bindings::{Bindings, Control, ControlInput};
use nvf_play::settings::{add_choice_list, ChoiceList, Setting};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The built-in default preset's name; a file of this name is left out.
pub const DEFAULT_NAME: &str = "Default";
/// Built-in opt-in preset: Bevy's AgX curve with neutral grading [design].
pub const AGX_NEUTRAL_NAME: &str = "AgX Neutral";
/// Built-in opt-in preset: AgX curve with warm golden Mojave highlight roll-off, dusty
/// desert shadow warmth, and subtle solar halation [design].
pub const MOJAVE_FILMIC_NAME: &str = "Mojave Filmic";
/// The file format this build reads and writes.
pub const FORMAT: i64 = 1;
/// Soft character caps for optional metadata strings [design].
pub const AUTHOR_MAX_CHARS: usize = 120;
pub const DESCRIPTION_MAX_CHARS: usize = 400;
/// The ranges of the values (docs/design/tonemapping-presets.md) [design].
pub const EXPOSURE_RANGE: (f32, f32) = (-3.0, 3.0);
pub const CONTRAST_RANGE: (f32, f32) = (0.5, 1.5);
pub const HIGHLIGHTS_RANGE: (f32, f32) = (0.0, 1.0);
pub const TEMPERATURE_RANGE: (f32, f32) = (-0.5, 0.5);
pub const TINT_RANGE: (f32, f32) = (-0.5, 0.5);
pub const POST_SATURATION_RANGE: (f32, f32) = (0.0, 2.0);
pub const SECTION_SATURATION_RANGE: (f32, f32) = (0.0, 2.0);
pub const SECTION_GAMMA_RANGE: (f32, f32) = (0.5, 2.0);
pub const SECTION_GAIN_RANGE: (f32, f32) = (0.25, 2.0);
pub const SECTION_LIFT_RANGE: (f32, f32) = (-0.25, 0.25);
pub const BLOOM_INTENSITY_RANGE: (f32, f32) = (0.0, 3.0);
pub const BLOOM_THRESHOLD_RANGE: (f32, f32) = (-0.5, 1.0);
pub const BLOOM_HALATION_RANGE: (f32, f32) = (0.0, 0.7);
pub const SHARPENING_RANGE: (f32, f32) = (0.0, 2.0);
pub const WARMTH_RANGE: (f32, f32) = (-1.0, 1.0);
pub const VIGNETTE_RANGE: (f32, f32) = (0.0, 1.0);
pub const FILM_GRAIN_RANGE: (f32, f32) = (0.0, 1.0);
/// How far the highlight roll-off lowers the highlights' gain at its most [design].
pub const HIGHLIGHTS_GAIN_DROP: f32 = 0.5;
/// Interval in real seconds between metadata checks for live reload of the active user
/// preset file (zero work when Default or a built-in preset is active) [design].
const HOT_RELOAD_POLL_SECS: f32 = 0.5;

/// Optional tonemapper curve override carried by a preset [design].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresetCurve {
    /// Keep the rendering mode's own curve (display clip in display-value mode, Tony McMapface
    /// under Physical lighting).
    #[default]
    Default,
    /// Bevy's Tony McMapface 3D LUT (active under Physical lighting or `NVF_TONEMAP=tony`).
    TonyMcMapface,
    /// Bevy's vendored AgX 3D LUT (`AgX-default_contrast.ktx2`).
    AgX,
    /// Bevy's vendored Blender Filmic 3D LUT (`Blender_-11_12.ktx2`).
    BlenderFilmic,
}

impl PresetCurve {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::TonyMcMapface => "tony_mc_mapface",
            Self::AgX => "agx",
            Self::BlenderFilmic => "blender_filmic",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "tony_mc_mapface" | "tonymcmapface" => Ok(Self::TonyMcMapface),
            "agx" => Ok(Self::AgX),
            "blender_filmic" | "blenderfilmic" => Ok(Self::BlenderFilmic),
            other => Err(format!("unknown curve {other:?} (expected default, tony_mc_mapface, agx, or blender_filmic)")),
        }
    }

    /// Bevy's [`Tonemapping`] component for the world camera.
    ///
    /// When `linear_tonemap` is false (display-value mode, where `lights.rs` patches
    /// `TONEMAP_METHOD_TONY_MC_MAPFACE` to `GAME_CLIP` in SDR or `GAME_HDR` in HDR), the
    /// camera stays on `Tonemapping::TonyMcMapface` so display-encoded frames are never
    /// double-curved by a linear-HDR 3D LUT and `GAME_HDR`'s >1.0 headroom stays intact.
    pub fn effective_bevy(self, linear_tonemap: bool) -> Tonemapping {
        if !linear_tonemap {
            return Tonemapping::TonyMcMapface;
        }
        match self {
            Self::Default | Self::TonyMcMapface => Tonemapping::TonyMcMapface,
            Self::AgX => Tonemapping::AgX,
            Self::BlenderFilmic => Tonemapping::BlenderFilmic,
        }
    }

    /// Whether this curve override is held on the mode's own display clip because
    /// linear-light tonemapping is not active.
    pub fn held_by_display_mode(self, linear_tonemap: bool) -> bool {
        !linear_tonemap && self != Self::Default
    }
}

/// Optional per-section grading controls (`[grade.shadows]`, `[grade.midtones]`,
/// `[grade.highlights]`) laid on Bevy's [`ColorGradingSection`] [design].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SectionGrading {
    pub saturation: f32,
    pub gamma: f32,
    pub gain: f32,
    pub lift: f32,
}

impl Default for SectionGrading {
    fn default() -> Self {
        Self { saturation: 1.0, gamma: 1.0, gain: 1.0, lift: 0.0 }
    }
}

impl SectionGrading {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    fn apply_to(self, section: &mut ColorGradingSection, contrast: f32, gain_scale: f32) {
        section.saturation = self.saturation;
        section.contrast = contrast;
        section.gamma = self.gamma;
        section.gain = self.gain * gain_scale;
        section.lift = self.lift;
    }

    fn from_toml_table(table: &toml::Table, prefix: &str) -> Result<Self, String> {
        let d = Self::default();
        let val = |key: &str, default: f32, (lo, hi): (f32, f32)| -> Result<f32, String> {
            parse_clamped_f32(table.get(key), &format!("{prefix}.{key}"), default, (lo, hi))
        };
        Ok(Self {
            saturation: val("saturation", d.saturation, SECTION_SATURATION_RANGE)?,
            gamma: val("gamma", d.gamma, SECTION_GAMMA_RANGE)?,
            gain: val("gain", d.gain, SECTION_GAIN_RANGE)?,
            lift: val("lift", d.lift, SECTION_LIFT_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String, header: &str) {
        if self.is_default() {
            return;
        }
        let d = Self::default();
        out.push_str(&format!("\n[{header}]\n"));
        if self.saturation != d.saturation {
            out.push_str(&format!("saturation = {:?}\n", self.saturation));
        }
        if self.gamma != d.gamma {
            out.push_str(&format!("gamma = {:?}\n", self.gamma));
        }
        if self.gain != d.gain {
            out.push_str(&format!("gain = {:?}\n", self.gain));
        }
        if self.lift != d.lift {
            out.push_str(&format!("lift = {:?}\n", self.lift));
        }
    }
}

/// Optional bloom and halation controls (`[bloom]`) laid on `post.rs` [design].
/// All defaults (`intensity = 1.0, threshold = 0.0, halation = 0.0`) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BloomPreset {
    /// Multiplier on active HDR light glow and enhanced bloom strength (0..=3; 1 = unchanged).
    pub intensity: f32,
    /// Additive offset on the enhanced bloom's threshold (-0.5..=1.0; 0 = unchanged).
    pub threshold: f32,
    /// Low-frequency boost added to HDR light glow for wider halation (0..=0.7; 0 = unchanged).
    pub halation: f32,
}

impl Default for BloomPreset {
    fn default() -> Self {
        Self { intensity: 1.0, threshold: 0.0, halation: 0.0 }
    }
}

impl BloomPreset {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let d = Self::default();
        Ok(Self {
            intensity: parse_clamped_f32(table.get("intensity"), "bloom.intensity", d.intensity, BLOOM_INTENSITY_RANGE)?,
            threshold: parse_clamped_f32(table.get("threshold"), "bloom.threshold", d.threshold, BLOOM_THRESHOLD_RANGE)?,
            halation: parse_clamped_f32(table.get("halation"), "bloom.halation", d.halation, BLOOM_HALATION_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String) {
        if self.is_default() {
            return;
        }
        let d = Self::default();
        out.push_str("\n[bloom]\n");
        if self.intensity != d.intensity {
            out.push_str(&format!("intensity = {:?}\n", self.intensity));
        }
        if self.threshold != d.threshold {
            out.push_str(&format!("threshold = {:?}\n", self.threshold));
        }
        if self.halation != d.halation {
            out.push_str(&format!("halation = {:?}\n", self.halation));
        }
    }
}

/// Optional post / lens controls (`[post]`) laid on `post.rs` (sharpening) and
/// `imagespace.rs` (`imagespace.wesl::photo_look`) [design].
/// All defaults (`sharpening = 1.0, warmth = 0.0, vignette = 0.0, film_grain = 0.0`) are
/// exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostPreset {
    /// Multiplier on active CAS sharpening strength (0..=2; 1 = unchanged; skipped under FSR RCAS).
    pub sharpening: f32,
    /// Post-grade warmth (-1 cool blue to +1 warm orange; 0 = unchanged).
    pub warmth: f32,
    /// Edge darkening towards the corners (0..=1; 0 = off).
    pub vignette: f32,
    /// Animated fine film grain (0..=1; 0 = off).
    pub film_grain: f32,
}

impl Default for PostPreset {
    fn default() -> Self {
        Self { sharpening: 1.0, warmth: 0.0, vignette: 0.0, film_grain: 0.0 }
    }
}

impl PostPreset {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    /// The `[warmth, vignette, film_grain]` triple layered into `ImageSpaceGrade.photo`.
    pub fn finish(self) -> [f32; 3] {
        [self.warmth, self.vignette, self.film_grain]
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let d = Self::default();
        Ok(Self {
            sharpening: parse_clamped_f32(table.get("sharpening"), "post.sharpening", d.sharpening, SHARPENING_RANGE)?,
            warmth: parse_clamped_f32(table.get("warmth"), "post.warmth", d.warmth, WARMTH_RANGE)?,
            vignette: parse_clamped_f32(table.get("vignette"), "post.vignette", d.vignette, VIGNETTE_RANGE)?,
            film_grain: parse_clamped_f32(table.get("film_grain"), "post.film_grain", d.film_grain, FILM_GRAIN_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String) {
        if self.is_default() {
            return;
        }
        let d = Self::default();
        out.push_str("\n[post]\n");
        if self.sharpening != d.sharpening {
            out.push_str(&format!("sharpening = {:?}\n", self.sharpening));
        }
        if self.warmth != d.warmth {
            out.push_str(&format!("warmth = {:?}\n", self.warmth));
        }
        if self.vignette != d.vignette {
            out.push_str(&format!("vignette = {:?}\n", self.vignette));
        }
        if self.film_grain != d.film_grain {
            out.push_str(&format!("film_grain = {:?}\n", self.film_grain));
        }
    }
}

fn parse_clamped_f32(value: Option<&toml::Value>, label: &str, default: f32, (lo, hi): (f32, f32)) -> Result<f32, String> {
    match value {
        None => Ok(default),
        Some(toml::Value::Float(f)) if f.is_finite() => Ok((*f as f32).clamp(lo, hi)),
        Some(toml::Value::Integer(i)) => Ok((*i as f32).clamp(lo, hi)),
        Some(_) => Err(format!("{label} is not a number")),
    }
}

fn parse_optional_text(value: Option<&toml::Value>, label: &str, max_chars: usize) -> Result<Option<String>, String> {
    match value {
        None => Ok(None),
        Some(toml::Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.chars().take(max_chars).collect()))
            }
        }
        Some(_) => Err(format!("{label} is not text")),
    }
}

/// One shareable visual preset: metadata, tonemapping/grading, bloom/halation, and post
/// effects.
#[derive(Clone, Debug, PartialEq)]
pub struct TonePreset {
    pub name: String,
    /// Optional creator credit for shared presets.
    pub author: Option<String>,
    /// Optional short summary of the preset's look.
    pub description: Option<String>,
    /// Optional tonemapping curve (`default`, `tony_mc_mapface`, `agx`, `blender_filmic`).
    pub curve: PresetCurve,
    /// Exposure compensation in EV, before the curve.
    pub exposure: f32,
    /// Contrast of shadows, midtones and highlights alike (1: none).
    pub contrast: f32,
    /// Highlight roll-off, 0 (none) to 1.
    pub highlights: f32,
    /// CIE x white-balance temperature offset (-0.5..=0.5; positive = warmer).
    pub temperature: f32,
    /// CIE y white-balance tint offset (-0.5..=0.5; positive = magenta, negative = green).
    pub tint: f32,
    /// Saturation applied after tonemapping (0..=2; 1: neutral).
    pub post_saturation: f32,
    /// Per-section grading overrides for shadows, midtones, and highlights.
    pub shadows: SectionGrading,
    pub midtones: SectionGrading,
    pub highlights_grade: SectionGrading,
    /// Optional bloom and halation scaling (`[bloom]`).
    pub bloom: BloomPreset,
    /// Optional sharpening, warmth, vignette, and film grain (`[post]`).
    pub post: PostPreset,
}

impl TonePreset {
    /// The built-in Default preset: no change to curve, grading, bloom, or post effects.
    pub fn default_preset() -> Self {
        Self {
            name: DEFAULT_NAME.into(),
            author: None,
            description: None,
            curve: PresetCurve::Default,
            exposure: 0.0,
            contrast: 1.0,
            highlights: 0.0,
            temperature: 0.0,
            tint: 0.0,
            post_saturation: 1.0,
            shadows: SectionGrading::default(),
            midtones: SectionGrading::default(),
            highlights_grade: SectionGrading::default(),
            bloom: BloomPreset::default(),
            post: PostPreset::default(),
        }
    }

    /// Built-in opt-in preset: Bevy's AgX curve with neutral grading for smooth bright-sky
    /// and solar highlight roll-off under Physical lighting [design].
    pub fn agx_neutral_preset() -> Self {
        Self {
            name: AGX_NEUTRAL_NAME.into(),
            description: Some("AgX curve with neutral grading for smooth sky and highlight roll-off.".into()),
            curve: PresetCurve::AgX,
            ..Self::default_preset()
        }
    }

    /// Built-in opt-in preset: AgX curve with subtle warm golden highlight roll-off, open
    /// desert shadow warmth, and gentle solar halation [design]. Keeps linear contrast at 1.0
    /// because Bevy's `ColorGradingSection::contrast` pivots around linear 0.5, which crushes
    /// dark linear shadows above 1.0.
    pub fn mojave_filmic_preset() -> Self {
        Self {
            name: MOJAVE_FILMIC_NAME.into(),
            description: Some("AgX curve with warm golden highlights, dusty desert shadow warmth, and gentle halation.".into()),
            curve: PresetCurve::AgX,
            exposure: 0.0,
            contrast: 1.0,
            highlights: 0.08,
            temperature: 0.018,
            tint: -0.006,
            post_saturation: 1.03,
            shadows: SectionGrading { saturation: 0.96, gamma: 1.02, gain: 1.0, lift: 0.002 },
            midtones: SectionGrading { saturation: 1.03, gamma: 1.0, gain: 1.0, lift: 0.0 },
            highlights_grade: SectionGrading { saturation: 0.95, gamma: 1.0, gain: 1.0, lift: 0.0 },
            bloom: BloomPreset { intensity: 1.08, threshold: 0.0, halation: 0.15 },
            ..Self::default_preset()
        }
    }

    /// All built-in presets in settings-list order: `Default` first, then opt-in looks.
    pub fn builtins() -> [Self; 3] {
        [Self::default_preset(), Self::agx_neutral_preset(), Self::mojave_filmic_preset()]
    }

    /// Whether `name` belongs to a built-in preset (case-insensitive).
    pub fn is_builtin_name(name: &str) -> bool {
        [DEFAULT_NAME, AGX_NEUTRAL_NAME, MOJAVE_FILMIC_NAME].iter().any(|b| b.eq_ignore_ascii_case(name))
    }

    /// The grading the preset lays on the world camera. Default's is Bevy's default.
    pub fn grading(&self) -> ColorGrading {
        let mut g = ColorGrading::default();
        g.global.exposure = self.exposure;
        g.global.temperature = self.temperature;
        g.global.tint = self.tint;
        g.global.post_saturation = self.post_saturation;
        self.shadows.apply_to(&mut g.shadows, self.contrast, 1.0);
        self.midtones.apply_to(&mut g.midtones, self.contrast, 1.0);
        let highlight_rolloff = 1.0 - HIGHLIGHTS_GAIN_DROP * self.highlights;
        self.highlights_grade.apply_to(&mut g.highlights, self.contrast, highlight_rolloff);
        g
    }

    /// The tonemapper component for the world camera (`linear_tonemap`: Physical lighting or
    /// `NVF_TONEMAP=tony`).
    pub fn effective_tonemapping(&self, linear_tonemap: bool) -> Tonemapping {
        self.curve.effective_bevy(linear_tonemap)
    }

    /// A preset file's text: `format`, `name`, optional metadata, `[tonemapping]` (or stage-1
    /// flat keys and `[grade.*]` tables), `[bloom]`, and `[post]`. A value out of its range
    /// is held to it, a missing one takes Default's; the file's stem is the fallback name.
    pub fn from_toml(text: &str, file_stem: &str) -> Result<Self, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
        match table.get("format") {
            Some(toml::Value::Integer(FORMAT)) => {}
            Some(toml::Value::Integer(n)) => return Err(format!("format {n}, this build reads format {FORMAT}")),
            Some(_) => return Err("format is not a whole number".into()),
            None => return Err("no format line".into()),
        }
        let name = match table.get("name") {
            Some(toml::Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
            Some(toml::Value::String(_)) | None => file_stem.trim().to_string(),
            Some(_) => return Err("name is not text".into()),
        };
        if name.is_empty() {
            return Err("name is empty".into());
        }
        if Self::is_builtin_name(&name) {
            return Err(format!("the name {name} is a built-in preset's"));
        }
        let author = parse_optional_text(table.get("author"), "author", AUTHOR_MAX_CHARS)?;
        let description = parse_optional_text(table.get("description"), "description", DESCRIPTION_MAX_CHARS)?;

        let tone_table = match table.get("tonemapping") {
            None => None,
            Some(toml::Value::Table(t)) => Some(t),
            Some(_) => return Err("tonemapping is not a table".into()),
        };
        let grade_table = match table.get("grade") {
            None => None,
            Some(toml::Value::Table(t)) => Some(t),
            Some(_) => return Err("grade is not a table".into()),
        };
        let tone_get = |key: &str| -> Option<&toml::Value> {
            tone_table.and_then(|t| t.get(key)).or_else(|| table.get(key))
        };
        let curve = match tone_get("curve") {
            None => PresetCurve::Default,
            Some(toml::Value::String(s)) => PresetCurve::parse(s)?,
            Some(_) => return Err("curve is not text".into()),
        };
        let d = Self::default_preset();
        let value = |key: &str, default: f32, range: (f32, f32)| -> Result<f32, String> {
            parse_clamped_f32(tone_get(key), key, default, range)
        };
        let section = |key: &str| -> Result<SectionGrading, String> {
            let Some(gt) = grade_table else { return Ok(SectionGrading::default()) };
            match gt.get(key) {
                None => Ok(SectionGrading::default()),
                Some(toml::Value::Table(t)) => SectionGrading::from_toml_table(t, &format!("grade.{key}")),
                Some(_) => Err(format!("grade.{key} is not a table")),
            }
        };
        let bloom = match table.get("bloom") {
            None => BloomPreset::default(),
            Some(toml::Value::Table(t)) => BloomPreset::from_toml_table(t)?,
            Some(_) => return Err("bloom is not a table".into()),
        };
        let post = match table.get("post") {
            None => PostPreset::default(),
            Some(toml::Value::Table(t)) => PostPreset::from_toml_table(t)?,
            Some(_) => return Err("post is not a table".into()),
        };
        Ok(Self {
            name,
            author,
            description,
            curve,
            exposure: value("exposure", d.exposure, EXPOSURE_RANGE)?,
            contrast: value("contrast", d.contrast, CONTRAST_RANGE)?,
            highlights: value("highlights", d.highlights, HIGHLIGHTS_RANGE)?,
            temperature: value("temperature", d.temperature, TEMPERATURE_RANGE)?,
            tint: value("tint", d.tint, TINT_RANGE)?,
            post_saturation: value("post_saturation", d.post_saturation, POST_SATURATION_RANGE)?,
            shadows: section("shadows")?,
            midtones: section("midtones")?,
            highlights_grade: section("highlights")?,
            bloom,
            post,
        })
    }

    /// The preset as a shareable TOML file's text (the format [`Self::from_toml`] reads).
    pub fn to_toml(&self) -> String {
        let name = toml::Value::String(self.name.clone());
        let d = Self::default_preset();
        let mut out = format!(
            "# NVForever visual preset (docs/design/tonemapping-presets.md)\nformat = {FORMAT}\nname = {name}\n"
        );
        if let Some(author) = &self.author {
            let v = toml::Value::String(author.clone());
            out.push_str(&format!("author = {v}\n"));
        }
        if let Some(description) = &self.description {
            let v = toml::Value::String(description.clone());
            out.push_str(&format!("description = {v}\n"));
        }
        out.push_str("\n[tonemapping]\n");
        if self.curve != PresetCurve::Default {
            out.push_str(&format!("curve = {:?}\n", self.curve.as_str()));
        }
        out.push_str(&format!(
            "exposure = {:?}\ncontrast = {:?}\nhighlights = {:?}\n",
            self.exposure, self.contrast, self.highlights
        ));
        if self.temperature != d.temperature {
            out.push_str(&format!("temperature = {:?}\n", self.temperature));
        }
        if self.tint != d.tint {
            out.push_str(&format!("tint = {:?}\n", self.tint));
        }
        if self.post_saturation != d.post_saturation {
            out.push_str(&format!("post_saturation = {:?}\n", self.post_saturation));
        }
        self.shadows.append_toml(&mut out, "grade.shadows");
        self.midtones.append_toml(&mut out, "grade.midtones");
        self.highlights_grade.append_toml(&mut out, "grade.highlights");
        self.bloom.append_toml(&mut out);
        self.post.append_toml(&mut out);
        out
    }

    /// Human-readable one-line summary for `info!` logs. Preserves the exact stage-1 format
    /// when only exposure/contrast/highlights are set.
    fn log_summary(&self, linear_tonemap: bool) -> String {
        let mut parts = Vec::new();
        if self.curve != PresetCurve::Default {
            if self.curve.held_by_display_mode(linear_tonemap) {
                parts.push(format!("curve {} (display clip kept)", self.curve.as_str()));
            } else {
                parts.push(format!("curve {}", self.curve.as_str()));
            }
        }
        parts.push(format!("exposure {:+.2} EV", self.exposure));
        parts.push(format!("contrast {:.2}", self.contrast));
        parts.push(format!("highlights {:.2}", self.highlights));
        if !self.bloom.is_default() {
            parts.push(format!("bloom x{:.2} halation {:.2}", self.bloom.intensity, self.bloom.halation));
        }
        if !self.post.is_default() {
            parts.push(format!(
                "post sharp x{:.2} warmth {:+.2} vig {:.2} grain {:.2}",
                self.post.sharpening, self.post.warmth, self.post.vignette, self.post.film_grain
            ));
        }
        format!("{} ({})", self.name, parts.join(", "))
    }
}

/// Disk provenance for a loaded user preset file, used for live hot-reload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetSource {
    pub path: PathBuf,
    pub stamp: Option<(SystemTime, u64)>,
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some((modified, meta.len()))
}

/// The presets' folder in a home.
pub fn presets_dir(home: &Path) -> PathBuf {
    home.join("Tonemapping")
}

/// Result of scanning `<NVForever home>\Tonemapping\` for user preset files.
pub struct LoadedPresets {
    pub presets: Vec<TonePreset>,
    pub sources: HashMap<String, PresetSource>,
    pub bad: Vec<(PathBuf, String)>,
}

/// The presets in `dir` with their disk provenance for live reload, sorted by name without
/// regard to case, plus the unreadable ones with why.
pub fn read_dir_with_sources(dir: &Path) -> LoadedPresets {
    let mut found = Vec::new();
    let mut sources = HashMap::new();
    let mut bad = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return LoadedPresets { presets: found, sources, bad };
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("toml")))
        .collect();
    paths.sort();
    for path in paths {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        let stamp = file_stamp(&path);
        let parsed = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| TonePreset::from_toml(&t, &stem));
        match parsed {
            Ok(p) if found.iter().any(|q: &TonePreset| q.name.eq_ignore_ascii_case(&p.name)) => {
                bad.push((path, format!("the name {} is taken by an earlier file", p.name)));
            }
            Ok(p) => {
                sources.insert(p.name.to_ascii_lowercase(), PresetSource { path, stamp });
                found.push(p);
            }
            Err(e) => bad.push((path, e)),
        }
    }
    found.sort_by_key(|p| p.name.to_ascii_lowercase());
    LoadedPresets { presets: found, sources, bad }
}

/// The presets in `dir`, by name (case kept, sorted without regard to case), the unreadable
/// ones with why. Two files of one name: the first in file-name order is kept.
#[cfg(test)]
pub fn read_dir(dir: &Path) -> (Vec<TonePreset>, Vec<(PathBuf, String)>) {
    let loaded = read_dir_with_sources(dir);
    (loaded.presets, loaded.bad)
}

/// Outcome of polling the active user preset file for live reload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReloadOutcome {
    /// Active preset is built-in, bypassed, missing provenance, or unchanged on disk.
    Unchanged,
    /// Active file preset was re-read and applied live.
    Reloaded { name: String, path: PathBuf },
    /// Active file changed on disk but failed to load; previous preset stays active.
    Failed { path: PathBuf, error: String },
}

/// The presets this run knows, the active one, and session-only A/B bypass state.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct TonePresets {
    /// The file presets (built-in presets are not among them).
    pub presets: Vec<TonePreset>,
    /// The active preset's name.
    pub active: String,
    /// Session-only A/B comparison bypass: when true, [`Self::effective_preset`] returns
    /// `Default` while keeping [`Self::active`] intact for toggling back and INI saving.
    pub bypassed: bool,
    /// Disk paths and file stamps keyed by lowercased preset name for live reload.
    pub sources: HashMap<String, PresetSource>,
}

impl Default for TonePresets {
    fn default() -> Self {
        Self { presets: Vec::new(), active: DEFAULT_NAME.into(), bypassed: false, sources: HashMap::new() }
    }
}

impl TonePresets {
    /// Built-in presets (`Default` first, then opt-in looks), followed by the files' presets.
    pub fn names(&self) -> Vec<String> {
        TonePreset::builtins()
            .into_iter()
            .map(|p| p.name)
            .chain(self.presets.iter().map(|p| p.name.clone()))
            .collect()
    }

    /// The preset of this name (any case), built-in presets among them.
    pub fn find(&self, name: &str) -> Option<TonePreset> {
        if let Some(builtin) = TonePreset::builtins().into_iter().find(|p| p.name.eq_ignore_ascii_case(name)) {
            return Some(builtin);
        }
        self.presets.iter().find(|p| p.name.eq_ignore_ascii_case(name)).cloned()
    }

    /// The selected preset (Default when its name is gone). Ignores [`Self::bypassed`].
    pub fn active_preset(&self) -> TonePreset {
        self.find(&self.active).unwrap_or_else(TonePreset::default_preset)
    }

    /// The preset applied to rendering this frame: `Default` while [`Self::bypassed`] is true,
    /// otherwise [`Self::active_preset`].
    pub fn effective_preset(&self) -> TonePreset {
        if self.bypassed {
            TonePreset::default_preset()
        } else {
            self.active_preset()
        }
    }

    /// The preset applied to the main world camera: `Default` while inside the character
    /// creator studio (`in_studio`) or bypassed, otherwise [`Self::active_preset`].
    pub fn effective_for_scene(&self, in_studio: bool) -> TonePreset {
        if in_studio {
            TonePreset::default_preset()
        } else {
            self.effective_preset()
        }
    }

    /// Whether a non-Default preset is active and can be toggled for A/B comparison.
    pub fn can_toggle_bypass(&self) -> bool {
        !self.active_preset().name.eq_ignore_ascii_case(DEFAULT_NAME)
    }

    /// Make the preset of this name active and clear any A/B bypass; false: no such preset.
    pub fn pick(&mut self, name: &str) -> bool {
        match self.find(name) {
            Some(p) => {
                self.active = p.name;
                self.bypassed = false;
                true
            }
            None => false,
        }
    }

    /// Flip A/B bypass for the active preset. Returns `None` when `Default` is active (nothing
    /// to compare against); otherwise returns `Some((active_name, now_bypassed))`.
    pub fn toggle_bypass(&mut self) -> Option<(&str, bool)> {
        if !self.can_toggle_bypass() {
            return None;
        }
        self.bypassed = !self.bypassed;
        Some((&self.active, self.bypassed))
    }

    /// Check the active file preset's metadata and reload it live if it changed on disk.
    /// Keeps the previous working preset active if a save fails to parse or collides with
    /// another preset's name.
    pub fn reload_active_from_disk(&mut self) -> ReloadOutcome {
        if self.bypassed {
            return ReloadOutcome::Unchanged;
        }
        let key = self.active.to_ascii_lowercase();
        let Some(source) = self.sources.get(&key) else {
            return ReloadOutcome::Unchanged;
        };
        let path = source.path.clone();
        let new_stamp = file_stamp(&path);
        if new_stamp.is_none() || new_stamp == source.stamp {
            return ReloadOutcome::Unchanged;
        }
        if let Some(s) = self.sources.get_mut(&key) {
            s.stamp = new_stamp;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        let parsed = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| TonePreset::from_toml(&t, &stem));
        let updated = match parsed {
            Ok(p) => p,
            Err(error) => return ReloadOutcome::Failed { path, error },
        };
        let new_key = updated.name.to_ascii_lowercase();
        let current_idx = self.presets.iter().position(|p| p.name.eq_ignore_ascii_case(&self.active));
        let collision = self
            .presets
            .iter()
            .enumerate()
            .any(|(i, p)| Some(i) != current_idx && p.name.eq_ignore_ascii_case(&updated.name));
        if collision {
            return ReloadOutcome::Failed { path, error: format!("the name {} is already taken by another preset", updated.name) };
        }
        let Some(idx) = current_idx else {
            return ReloadOutcome::Unchanged;
        };
        let new_name = updated.name.clone();
        self.presets[idx] = updated;
        self.active = new_name.clone();
        if new_key != key {
            if let Some(src) = self.sources.remove(&key) {
                self.sources.insert(new_key, src);
            }
            self.presets.sort_by_key(|p| p.name.to_ascii_lowercase());
        }
        ReloadOutcome::Reloaded { name: new_name, path }
    }
}

pub struct TonePresetsPlugin;

impl Plugin for TonePresetsPlugin {
    fn build(&self, app: &mut App) {
        let mut state = TonePresets::default();
        if let Some(home) = fnv_install::EngineHome::default_root() {
            let dir = presets_dir(&home);
            seed_test_preset(&dir);
            let loaded = read_dir_with_sources(&dir);
            for (path, why) in &loaded.bad {
                warn!("tonemapping presets: {} left out: {why}", path.display());
            }
            if !loaded.presets.is_empty() {
                info!("tonemapping presets: {} in {}", loaded.presets.len(), dir.display());
            }
            state.presets = loaded.presets;
            state.sources = loaded.sources;
        }
        app.insert_resource(state)
            .add_systems(
                Update,
                (
                    toggle_visual_preset.run_if(resource_exists::<Bindings>),
                    watch_active_preset,
                )
                    .before(crate::imagespace::update_grade),
            )
            .add_systems(PostUpdate, apply_preset);
        add_choice_list(
            app,
            Setting {
                key: "tonemap-preset",
                group: "Graphics",
                label: "Tonemapping preset",
                note: "Visual look preset: tonemapping, colour grading, bloom and post effects. Default is the shipped look. Presets live in NVForever's Tonemapping folder.",
                switches: "",
                get: |_| false,
                set: |_, _| {},
                slider: None,
            },
            ChoiceList {
                names: |w| w.get_resource::<TonePresets>().map_or_else(|| TonePreset::builtins().into_iter().map(|p| p.name).collect(), TonePresets::names),
                chosen: |w| w.get_resource::<TonePresets>().map_or_else(|| DEFAULT_NAME.to_string(), |s| s.active_preset().name),
                pick: |w, name| w.get_resource_mut::<TonePresets>().is_some_and(|mut s| s.pick(name)),
                save: |w| w.get_resource::<TonePresets>().map_or_else(|| DEFAULT_NAME.to_string(), |s| s.active_preset().name),
                load: |w, text| {
                    let Some(mut s) = w.get_resource_mut::<TonePresets>() else { return false };
                    if !s.pick(text.trim()) {
                        info!("tonemapping presets: {} is not in the folder; Default", text.trim());
                        s.active = DEFAULT_NAME.into();
                        s.bypassed = false;
                    }
                    true
                },
                ask_keep: false,
            },
        );
    }
}

/// The smoke tests' preset (test aid `NVF_PLAY_TEST_TONE_PRESET=1`, only under an explicit
/// `NVFOREVER_HOME`, as the ground pack's aid: never into a player's home).
pub const TEST_PRESET_NAME: &str = "Smoke Dusk";

fn seed_test_preset(dir: &Path) {
    if !std::env::var("NVF_PLAY_TEST_TONE_PRESET").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    if !explicit_home(std::env::var_os("NVFOREVER_HOME")) {
        warn!("NVF_PLAY_TEST_TONE_PRESET: needs an explicit, non-empty NVFOREVER_HOME; nothing written");
        return;
    }
    let preset = TonePreset { name: TEST_PRESET_NAME.into(), exposure: 0.5, contrast: 1.1, highlights: 0.3, ..TonePreset::default_preset() };
    let path = dir.join("smoke-dusk.toml");
    match std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, preset.to_toml())) {
        Ok(()) => info!("NVF_PLAY_TEST_TONE_PRESET: wrote {}", path.display()),
        Err(e) => warn!("NVF_PLAY_TEST_TONE_PRESET: {}: {e}", path.display()),
    }
}

/// Whether `NVFOREVER_HOME`'s value names a home of the run's own: set and not empty.
/// `fnv_install` takes an empty value for unset, the player's default home [design, #5135;
/// as nvf_assets `ground_pack_home`].
fn explicit_home(value: Option<std::ffi::OsString>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

/// Handle the optional rebindable **Toggle Visual Preset** binding (A/B comparison against
/// Default). Unbound by default; reads keyboard, mouse, and controller bindings through
/// [`ControlInput`] during active play (`PlayState::Playing`).
fn toggle_visual_preset(
    input: ControlInput,
    play_state: Option<Res<State<nvf_play::PlayState>>>,
    mut state: ResMut<TonePresets>,
    mut messages: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
) {
    if play_state.as_deref().is_some_and(|s| *s.get() != nvf_play::PlayState::Playing) {
        return;
    }
    if !input.just_pressed(Control::ToggleVisualPreset) {
        return;
    }
    // Check via immutable ref first so pressing the key on Default never triggers change detection.
    if !state.as_ref().can_toggle_bypass() {
        return;
    }
    let Some((name, bypassed)) = state.toggle_bypass() else { return };
    let text = if bypassed {
        info!("tonemapping presets: {name} bypassed (showing Default)");
        format!("Visual preset bypassed (Default; was {name})")
    } else {
        info!("tonemapping presets: {name} restored");
        format!("Visual preset: {name}")
    };
    if let Some(m) = messages.as_mut() {
        m.push(nvf_play::script_events::Note { text, icon: None, seconds: Some(2.5) });
    }
}

/// Poll the active user preset file every [`HOT_RELOAD_POLL_SECS`] seconds for live authoring
/// edits. Performs zero filesystem work when Default or a built-in preset is active, and
/// only marks [`TonePresets`] changed when a file actually reloads.
fn watch_active_preset(
    time: Res<Time<Real>>,
    mut elapsed: Local<f32>,
    mut state: ResMut<TonePresets>,
    mut messages: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
) {
    let cur = state.as_ref();
    if cur.bypassed || cur.sources.is_empty() || TonePreset::is_builtin_name(&cur.active) {
        *elapsed = 0.0;
        return;
    }
    *elapsed += time.delta_secs();
    if *elapsed < HOT_RELOAD_POLL_SECS {
        return;
    }
    *elapsed = 0.0;
    // Bypass change detection while polling so unchanged or failed checks never trigger
    // `apply_preset` or `sync_post_effects_preset`; call `set_changed()` only on reload.
    match state.bypass_change_detection().reload_active_from_disk() {
        ReloadOutcome::Unchanged => {}
        ReloadOutcome::Reloaded { name, path } => {
            state.set_changed();
            info!("tonemapping presets: reloaded {name} from {}", path.display());
            if let Some(m) = messages.as_mut() {
                m.push(nvf_play::script_events::Note {
                    text: format!("Visual preset reloaded: {name}"),
                    icon: None,
                    seconds: Some(2.5),
                });
            }
        }
        ReloadOutcome::Failed { path, error } => {
            warn!("tonemapping presets: reload of {} failed (keeping previous): {error}", path.display());
        }
    }
}

/// Lay the effective preset's grading and (when linear-light tonemapping is active) curve on
/// the world camera when the preset, creator studio state, or camera changes; logged once a
/// change.
fn apply_preset(
    state: Res<TonePresets>,
    creator: Option<Res<nvf_play::creator::CreatorMenu>>,
    mut was_studio: Local<bool>,
    mut cams: Query<(Ref<FlyCam>, &mut ColorGrading, Option<&mut Tonemapping>)>,
) {
    let in_studio = creator.as_deref().is_some_and(nvf_play::creator::CreatorMenu::in_studio);
    let studio_changed = in_studio != *was_studio && state.can_toggle_bypass() && !state.bypassed;
    *was_studio = in_studio;
    let state_changed = state.is_changed() || studio_changed;
    let mut linear_tonemap = None;
    let mut shown = false;
    for (cam, mut grading, tonemapping) in &mut cams {
        if !state_changed && !cam.is_added() {
            continue;
        }
        let linear = *linear_tonemap.get_or_insert_with(crate::lights::linear_tonemap_active);
        let preset = state.effective_for_scene(in_studio);
        let want_grading = preset.grading();
        if *grading != want_grading {
            *grading = want_grading;
        }
        if let Some(mut tm) = tonemapping {
            let want_tm = preset.effective_tonemapping(linear);
            if *tm != want_tm {
                *tm = want_tm;
            }
        }
        if !shown {
            info!("tonemapping presets: {}", preset.log_summary(linear));
            shown = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #5135: the test preset is written only under a non-empty `NVFOREVER_HOME`; an empty one
    /// is the player's home.
    #[test]
    fn the_test_preset_wants_a_non_empty_home() {
        assert!(!explicit_home(None) && !explicit_home(Some("".into())));
        assert!(explicit_home(Some("smoke-home".into())));
    }

    #[test]
    fn default_is_bevys_default_grading_curve_bloom_and_post() {
        let d = TonePreset::default_preset();
        assert_eq!(d.grading(), ColorGrading::default());
        assert_eq!(d.curve, PresetCurve::Default);
        assert_eq!(d.effective_tonemapping(true), Tonemapping::TonyMcMapface);
        assert_eq!(d.effective_tonemapping(false), Tonemapping::TonyMcMapface);
        assert!(d.bloom.is_default());
        assert!(d.post.is_default());
        assert_eq!(TonePresets::default().active, DEFAULT_NAME);
        assert!(!TonePresets::default().bypassed);
    }

    #[test]
    fn curve_override_is_guarded_in_display_value_mode() {
        assert_eq!(PresetCurve::AgX.effective_bevy(true), Tonemapping::AgX);
        assert_eq!(PresetCurve::BlenderFilmic.effective_bevy(true), Tonemapping::BlenderFilmic);
        assert_eq!(PresetCurve::TonyMcMapface.effective_bevy(true), Tonemapping::TonyMcMapface);
        assert!(!PresetCurve::AgX.held_by_display_mode(true));

        // Display-value mode (SDR GAME_CLIP or HDR GAME_HDR): keep TonyMcMapface slot so
        // display-encoded scenes are never double-curved and >1.0 HDR headroom stays intact.
        assert_eq!(PresetCurve::AgX.effective_bevy(false), Tonemapping::TonyMcMapface);
        assert_eq!(PresetCurve::BlenderFilmic.effective_bevy(false), Tonemapping::TonyMcMapface);
        assert_eq!(PresetCurve::TonyMcMapface.effective_bevy(false), Tonemapping::TonyMcMapface);
        assert!(PresetCurve::AgX.held_by_display_mode(false));
        assert!(!PresetCurve::Default.held_by_display_mode(false));
    }

    #[test]
    fn a_preset_sets_exposure_contrast_and_highlight_gain() {
        let p = TonePreset { name: "Dusk".into(), exposure: 0.5, contrast: 1.2, highlights: 0.4, ..TonePreset::default_preset() };
        let g = p.grading();
        assert_eq!(g.global.exposure, 0.5);
        assert_eq!((g.shadows.contrast, g.midtones.contrast, g.highlights.contrast), (1.2, 1.2, 1.2));
        assert!((g.highlights.gain - 0.8).abs() < 1e-6);
        assert_eq!((g.shadows.gain, g.midtones.gain), (1.0, 1.0));
        assert_eq!(p.log_summary(false), "Dusk (exposure +0.50 EV, contrast 1.20, highlights 0.40)");
    }

    #[test]
    fn extended_grading_bloom_and_post_round_trip_and_clamp() {
        let stage1_flat = TonePreset::from_toml(
            "format = 1\nname = \"Legacy Dusk\"\nexposure = 0.5\ncontrast = 1.1\nhighlights = 0.3\n[grade.shadows]\nsaturation = 0.9\n",
            "legacy",
        )
        .unwrap();
        assert_eq!(stage1_flat.name, "Legacy Dusk");
        assert_eq!((stage1_flat.exposure, stage1_flat.contrast, stage1_flat.highlights), (0.5, 1.1, 0.3));
        assert_eq!(stage1_flat.shadows.saturation, 0.9);
        assert!(stage1_flat.bloom.is_default() && stage1_flat.post.is_default());

        let rich = TonePreset {
            name: "Custom \"Desert\"".into(),
            author: Some("Courier".into()),
            description: Some("Warm sunset look with gentle halation.".into()),
            curve: PresetCurve::BlenderFilmic,
            exposure: -0.2,
            contrast: 1.08,
            highlights: 0.15,
            temperature: 0.06,
            tint: 0.01,
            post_saturation: 1.05,
            shadows: SectionGrading { saturation: 0.95, gamma: 0.97, gain: 1.02, lift: 0.005 },
            midtones: SectionGrading::default(),
            highlights_grade: SectionGrading { saturation: 0.9, gamma: 1.05, gain: 0.95, lift: 0.0 },
            bloom: BloomPreset { intensity: 1.35, threshold: -0.1, halation: 0.25 },
            post: PostPreset { sharpening: 0.8, warmth: 0.15, vignette: 0.12, film_grain: 0.04 },
        };
        assert_eq!(TonePreset::from_toml(&rich.to_toml(), "x").unwrap(), rich);

        let wild = TonePreset::from_toml(
            "format = 1\n[tonemapping]\ncurve = \"AGX\"\nexposure = 9\ncontrast = 0\nhighlights = -1\ntemperature = 3\ntint = -3\npost_saturation = 9\n[grade.shadows]\nsaturation = -1\ngamma = 9\ngain = 0\nlift = 5\n[bloom]\nintensity = 9\nthreshold = -9\nhalation = 5\n[post]\nsharpening = 9\nwarmth = -5\nvignette = 5\nfilm_grain = -1\n",
            "Wild",
        )
        .unwrap();
        assert_eq!(
            (wild.name.as_str(), wild.curve, wild.exposure, wild.contrast, wild.highlights, wild.temperature, wild.tint, wild.post_saturation),
            ("Wild", PresetCurve::AgX, 3.0, 0.5, 0.0, 0.5, -0.5, 2.0)
        );
        assert_eq!((wild.shadows.saturation, wild.shadows.gamma, wild.shadows.gain, wild.shadows.lift), (0.0, 2.0, 0.25, 0.25));
        assert_eq!(wild.bloom, BloomPreset { intensity: 3.0, threshold: -0.5, halation: 0.7 });
        assert_eq!(wild.post, PostPreset { sharpening: 2.0, warmth: -1.0, vignette: 1.0, film_grain: 0.0 });
    }

    #[test]
    fn broken_or_foreign_files_are_refused_with_a_reason() {
        assert!(TonePreset::from_toml("exposure = 1\n", "a").unwrap_err().contains("format"));
        assert!(TonePreset::from_toml("format = 2\n", "a").unwrap_err().contains("format 2"));
        assert!(TonePreset::from_toml("format = 1\nexposure = \"bright\"\n", "a").unwrap_err().contains("exposure"));
        assert!(TonePreset::from_toml("format = 1\nname = \"default\"\n", "a").unwrap_err().contains("built-in"));
        assert!(TonePreset::from_toml("format = 1\nname = \"AgX Neutral\"\n", "a").unwrap_err().contains("built-in"));
        assert!(TonePreset::from_toml("format = 1\nname = \"mojave filmic\"\n", "a").unwrap_err().contains("built-in"));
        assert!(TonePreset::from_toml("format = 1\n", "   ").unwrap_err().contains("empty"));
        assert!(TonePreset::from_toml("format = 1\nauthor = 42\n", "a").unwrap_err().contains("author"));
        assert!(TonePreset::from_toml("format = 1\ndescription = 42\n", "a").unwrap_err().contains("description"));
        assert!(TonePreset::from_toml("format = 1\ncurve = \"aces\"\n", "a").unwrap_err().contains("curve"));
        assert!(TonePreset::from_toml("format = 1\ntonemapping = 1\n", "a").unwrap_err().contains("tonemapping"));
        assert!(TonePreset::from_toml("format = 1\nbloom = 1\n", "a").unwrap_err().contains("bloom"));
        assert!(TonePreset::from_toml("format = 1\npost = 1\n", "a").unwrap_err().contains("post"));
        assert!(TonePreset::from_toml("format = 1\n[bloom]\nintensity = \"high\"\n", "a").unwrap_err().contains("bloom.intensity"));
        assert!(TonePreset::from_toml("format = 1\n[post]\nvignette = \"soft\"\n", "a").unwrap_err().contains("post.vignette"));
        assert!(TonePreset::from_toml("format = [", "a").is_err());
    }

    #[test]
    fn the_folder_lists_good_files_by_name_and_names_the_bad_ones() {
        let dir = std::env::temp_dir().join(format!("nvf-tone-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.toml"), "format = 1\nname = \"bright\"\nexposure = 1\n").unwrap();
        std::fs::write(dir.join("a.toml"), "format = 1\nname = \"Amber\"\n").unwrap();
        std::fs::write(dir.join("c.toml"), "format = 1\nname = \"BRIGHT\"\n").unwrap();
        std::fs::write(dir.join("d.toml"), "not toml [").unwrap();
        std::fs::write(dir.join("e.txt"), "format = 1\n").unwrap();
        let (found, bad) = read_dir(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Amber", "bright"]);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad.iter().any(|(p, why)| p.ends_with("c.toml") && why.contains("taken")));
    }

    #[test]
    fn picking_and_bypass_toggle_behave_cleanly() {
        let mut s = TonePresets {
            presets: vec![TonePreset { name: "Dusk".into(), exposure: 1.0, ..TonePreset::default_preset() }],
            ..Default::default()
        };
        assert_eq!(s.names(), [DEFAULT_NAME, AGX_NEUTRAL_NAME, MOJAVE_FILMIC_NAME, "Dusk"]);
        assert_eq!(s.toggle_bypass(), None, "Default has nothing to bypass");
        assert!(s.pick("mojave filmic"));
        assert_eq!(s.active, MOJAVE_FILMIC_NAME);
        assert_eq!(s.effective_preset().name, MOJAVE_FILMIC_NAME);

        // Toggle bypass on: effective becomes Default, active stays Mojave Filmic.
        assert_eq!(s.toggle_bypass(), Some((MOJAVE_FILMIC_NAME, true)));
        assert_eq!(s.active_preset().name, MOJAVE_FILMIC_NAME);
        assert_eq!(s.effective_preset(), TonePreset::default_preset());

        // Toggle bypass off: Mojave Filmic returns.
        assert_eq!(s.toggle_bypass(), Some((MOJAVE_FILMIC_NAME, false)));
        assert_eq!(s.effective_preset().name, MOJAVE_FILMIC_NAME);

        // Picking another preset clears bypass.
        assert_eq!(s.toggle_bypass(), Some((MOJAVE_FILMIC_NAME, true)));
        assert!(s.pick("dusk"));
        assert!(!s.bypassed);
        assert_eq!(s.effective_preset().name, "Dusk");

        assert!(!s.pick("Noon"));
        assert_eq!(s.active, "Dusk");
        s.active = "Gone".into();
        assert_eq!(s.active_preset(), TonePreset::default_preset());
    }

    #[test]
    fn live_reload_updates_on_save_and_keeps_previous_on_syntax_error() {
        let dir = std::env::temp_dir().join(format!("nvf-tone-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("live.toml");
        std::fs::write(&file, "format = 1\nname = \"Live Look\"\n[tonemapping]\nexposure = 0.2\n").unwrap();
        let loaded = read_dir_with_sources(&dir);
        assert!(loaded.bad.is_empty());
        let mut state = TonePresets { presets: loaded.presets, sources: loaded.sources, ..Default::default() };
        assert!(state.pick("Live Look"));
        assert_eq!(state.reload_active_from_disk(), ReloadOutcome::Unchanged);

        // Edit with different length so file_stamp changes immediately even on coarse FS timestamps.
        std::fs::write(
            &file,
            "format = 1\nname = \"Live Look\"\n[tonemapping]\nexposure = 0.75\n[post]\nvignette = 0.2\n",
        )
        .unwrap();
        match state.reload_active_from_disk() {
            ReloadOutcome::Reloaded { name, .. } => assert_eq!(name, "Live Look"),
            other => panic!("expected Reloaded, got {other:?}"),
        }
        assert_eq!(state.effective_preset().exposure, 0.75);
        assert_eq!(state.effective_preset().post.vignette, 0.2);

        // Case-only rename keeps active casing in sync.
        std::fs::write(&file, "format = 1\nname = \"live look\"\n[tonemapping]\nexposure = 0.5\n").unwrap();
        match state.reload_active_from_disk() {
            ReloadOutcome::Reloaded { name, .. } => assert_eq!(name, "live look"),
            other => panic!("expected Reloaded, got {other:?}"),
        }
        assert_eq!(state.active, "live look");

        // Mid-edit broken syntax: returns Failed once and preserves the last working preset.
        std::fs::write(&file, "format = [broken").unwrap();
        assert!(matches!(state.reload_active_from_disk(), ReloadOutcome::Failed { .. }));
        assert_eq!(state.effective_preset().exposure, 0.5, "previous working preset preserved");
        assert_eq!(state.reload_active_from_disk(), ReloadOutcome::Unchanged, "same broken stamp does not spam");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watch_active_preset_only_marks_changed_on_actual_reload() {
        let dir = std::env::temp_dir().join(format!("nvf-tone-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("smoke-dusk.toml");
        let seed = TonePreset { name: TEST_PRESET_NAME.into(), exposure: 0.5, contrast: 1.1, highlights: 0.3, ..TonePreset::default_preset() };
        std::fs::write(&file, seed.to_toml()).unwrap();
        let loaded = read_dir_with_sources(&dir);
        assert!(loaded.bad.is_empty(), "{:?}", loaded.bad);
        let mut state = TonePresets { presets: loaded.presets, sources: loaded.sources, ..Default::default() };
        assert!(state.pick(TEST_PRESET_NAME));

        #[derive(Resource, Default)]
        struct ChangeCount(u32);
        let mut app = App::new();
        app.insert_resource(Time::<Real>::default());
        app.insert_resource(state);
        app.insert_resource(ChangeCount::default());
        app.add_systems(
            Update,
            (
                watch_active_preset,
                |s: Res<TonePresets>, mut c: ResMut<ChangeCount>| {
                    if s.is_changed() {
                        c.0 += 1;
                    }
                },
            )
                .chain(),
        );
        // Frame 1: initial insert marks changed once.
        app.update();
        assert_eq!(app.world().resource::<ChangeCount>().0, 1);

        // Advance time past HOT_RELOAD_POLL_SECS with unchanged file: must NOT mark changed.
        app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        assert_eq!(app.world().resource::<ChangeCount>().0, 1, "unchanged poll must not trigger change detection");

        // Write a broken file and advance time: must NOT mark changed.
        std::fs::write(&file, "format = [broken").unwrap();
        app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        assert_eq!(app.world().resource::<ChangeCount>().0, 1, "failed poll must not trigger change detection");

        // Write a valid update and advance time: MUST mark changed once.
        std::fs::write(&file, "format = 1\nname = \"Smoke Dusk\"\n[tonemapping]\nexposure = 0.9\n").unwrap();
        app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        assert_eq!(app.world().resource::<ChangeCount>().0, 2, "successful reload marks changed once");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_for_scene_bypasses_in_creator_studio() {
        let mut s = TonePresets::default();
        assert!(s.pick(MOJAVE_FILMIC_NAME));
        assert_eq!(s.effective_for_scene(false).name, MOJAVE_FILMIC_NAME);
        assert_eq!(s.effective_for_scene(true), TonePreset::default_preset());
    }

    #[test]
    fn apply_preset_updates_grading_and_restores_default_on_bypass() {
        let mut app = App::new();
        app.insert_resource(TonePresets::default());
        app.add_systems(Update, apply_preset);
        let cam = app
            .world_mut()
            .spawn((FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 }, ColorGrading::default(), Tonemapping::TonyMcMapface))
            .id();
        app.update();
        assert_eq!(*app.world().get::<ColorGrading>(cam).unwrap(), ColorGrading::default());

        assert!(app.world_mut().resource_mut::<TonePresets>().pick(MOJAVE_FILMIC_NAME));
        app.update();
        assert_eq!(*app.world().get::<ColorGrading>(cam).unwrap(), TonePreset::mojave_filmic_preset().grading());

        assert!(app.world_mut().resource_mut::<TonePresets>().toggle_bypass().is_some());
        app.update();
        assert_eq!(*app.world().get::<ColorGrading>(cam).unwrap(), ColorGrading::default());
        assert_eq!(*app.world().get::<Tonemapping>(cam).unwrap(), Tonemapping::TonyMcMapface);
    }
}
