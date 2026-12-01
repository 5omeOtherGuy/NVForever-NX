//! What a NIF shape's properties say for its material, where the engine (nvf-assets
//! `nif_spawn.rs`) and `fnvtool pbr survey` must read them alike: the shader flags the
//! height-map rules ask, a shape's own height map (texture-set slot 3), the blend mode of an
//! NiAlphaProperty and the double-sided draw mode of an NiStencilProperty. Pure functions of
//! the decoded field values; the walk over a model's blocks stays with each caller.
//!
//! Flag meanings are nif.xml's [documented: nif.xml BSShaderFlags, AlphaFlags,
//! StencilDrawMode]; the counts quoted are from the base game's archives (docs/spec-notes/nif.md
//! §6).

use crate::height::AlphaClass;

/// Whether a BSShaderPPLightingProperty's flags ask for parallax: BSShaderFlags bit 11
/// "Parallax_Shader_Index_15" [documented: nif.xml BSShaderFlags]. Bit 28
/// "Parallax_Occlusion" is not asked: no shape of the base game or its DLC sets it, and all
/// 510 shapes with a slot-3 texture set bit 11 [observed: the per-shape survey of upstream
/// issue #2979, counts only; docs/spec-notes/nif.md §6 "Parallax height maps"].
pub fn parallax_flag(shader_flags: i64) -> bool {
    shader_flags & (1 << 11) != 0
}

/// The shape is a decal: BSShaderFlags bit 26 "Decal_Single_Pass" or bit 27
/// "Dynamic_Decal_Single_Pass" [documented: nif.xml BSShaderFlags; docs/spec-notes/nif.md §6
/// "Decal flags"].
pub fn is_decal(shader_flags: i64) -> bool {
    shader_flags & (1 << 26 | 1 << 27) != 0
}

/// The shape bends what lies behind it instead of being drawn: BSShaderFlags bit 15
/// "Refraction" [documented: nif.xml BSShaderFlags; docs/spec-notes/explosion-effects.md §7].
pub fn refracts(shader_flags: i64) -> bool {
    shader_flags & (1 << 15) != 0
}

/// The game's own height map of a shape (#2979): texture-set slot 3 ("height"
/// [documented: nif.xml BSShaderTextureSet]) when the lit shader property has the parallax
/// flag ([`parallax_flag`]: `parallax`); `None` without the flag, on an unlit shape or with
/// an empty slot. `textures` are the slots as they stand (a record's texture set replaces
/// slot 3 as it replaces the others).
pub fn game_height_slot(textures: &[String], parallax: bool, unlit: bool) -> Option<&str> {
    textures.get(3).filter(|t| parallax && !unlit && !t.is_empty()).map(String::as_str)
}

/// When both test and blend are set, a threshold of this or more draws alpha-tested (the test
/// cuts the shape: weapon parts), a lower one blended (the test only trims nearly
/// transparent texels: dirty glass) [hypothesis, from `crates/fnv-nif/examples/alpha_survey.rs`,
/// docs/spec-notes/nif.md §6 "Alpha"].
pub const BLEND_TEST_CUT: i64 = 64;

/// How an NiAlphaProperty draws a shape ([`nif_alpha`]); the engine maps it one to one to
/// Bevy's `AlphaMode` (nvf-assets `nif_spawn::alpha_mode`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NifAlpha {
    Opaque,
    /// Alpha-tested: alpha at or above the cutoff (0 to 1) is drawn.
    Mask(f32),
    Blend,
    Add,
    Multiply,
}

impl NifAlpha {
    /// The class the height gate asks ([`AlphaClass`]).
    pub fn class(self) -> AlphaClass {
        match self {
            NifAlpha::Opaque => AlphaClass::Opaque,
            NifAlpha::Mask(_) => AlphaClass::Tested,
            NifAlpha::Blend | NifAlpha::Add | NifAlpha::Multiply => AlphaClass::Blended,
        }
    }
}

/// Blend mode for NiAlphaProperty `flags` and `threshold` [documented: nif.xml AlphaFlags:
/// bit 0 blend, bits 1-4 source and 5-8 destination factor (AlphaFunction: 0 ONE, 1 ZERO,
/// 2 SRC_COLOR, 4 DEST_COLOR, 6 SRC_ALPHA, 7 INV_SRC_ALPHA, ...), bit 9 alpha test, bits
/// 10-12 the test function (4 GREATER, 6 GREATER_EQUAL, ...)]. Fixed modes stand for the
/// factors, the nearest: destination ONE is additive, a source of ZERO or DEST_COLOR
/// multiplies. Blend and test together draw tested from a threshold of [`BLEND_TEST_CUT`]
/// up, blended below; additive stays additive. The mask keeps alpha at or above its cutoff,
/// so GREATER moves the cutoff half a step above the threshold.
pub fn nif_alpha(flags: i64, threshold: i64) -> NifAlpha {
    let (src, dst) = ((flags >> 1) & 0xF, (flags >> 5) & 0xF);
    let (blend, test) = (flags & 1 != 0, flags & 0x200 != 0);
    let strict = (flags >> 10) & 7 == 4;
    let cutoff = (threshold as f32 + if strict { 0.5 } else { 0.0 }) / 255.0;
    match (blend, test, src, dst) {
        (true, _, _, 0) => NifAlpha::Add,
        (false, true, _, _) => NifAlpha::Mask(cutoff),
        (true, true, _, _) if threshold >= BLEND_TEST_CUT => NifAlpha::Mask(cutoff),
        (true, _, 1 | 4, _) => NifAlpha::Multiply,
        (true, ..) => NifAlpha::Blend,
        _ => NifAlpha::Opaque,
    }
}

/// Whether an NiStencilProperty draw mode draws both faces: `3` `DRAW_BOTH` [documented:
/// nif.xml StencilDrawMode: 0 `DRAW_CCW_OR_BOTH`, 1 `DRAW_CCW`, 2 `DRAW_CW`, 3 `DRAW_BOTH`];
/// only the low two bits count.
pub fn stencil_double_sided(draw_mode: i64) -> bool {
    draw_mode & 3 == 3
}
