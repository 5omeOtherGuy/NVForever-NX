//! The reflection gate in bevy_pbr's `pbr_functions` (#2981 reflections;
//! docs/spec-notes/pbr-materials.md "Reflections on authored materials") [design].
//! Plain text and the standard library only, so the shader compile checks
//! (engine/nvf-shader-tests) apply the very same edits before composing.
//!
//! Bevy's `apply_pbr_lighting` adds a view's environment map light (the cube of
//! `EnvironmentMapLight`, shader def `ENVIRONMENT_MAP`, which bevy_pbr sets from the view's
//! key) for every lit shader of that view: terrain, trees and their bark (Bevy's own
//! fragment), grass, water, impact decals and every NIF surface alike. NVForever wants it on
//! authored materials only, so both environment blocks of the function are compiled only
//! where the fragment opts in with the def `NVF_PBR_REFLECT` as well, which only the NIF
//! surface's main pass sets (nvf_assets nif_material.rs, while the run's switch is on). The
//! first block, the ordinary reflection, also skips its cube lookup where its weight
//! (`specular_occlusion`, which the NIF fragment sets to the authored mark times its other
//! factors) is 0, so a legacy NIF shape of a view with a cube reads nothing. The second, the
//! transmitted environment light, compiles where a transmission def is set as well: NIF
//! refraction sets specular transmission (nvf_assets nif_spawn.rs `refraction_material`, and
//! the transmission anchor nif_material.rs makes), so a refracting NIF main pass compiles it
//! with the opt-in. That is harmless today, since nif_material.wesl's REFRACT path returns
//! before any lighting; the gate's fourth edit also skips its cube lookup where the weight is
//! 0, as the first block's, so no non-authored material could read the cube through it.
//!
//! Without `NVF_PBR_REFLECT` the edited text compiles to what it compiled to without
//! `ENVIRONMENT_MAP`: nothing of the environment map is read, whatever the view has.

/// The edits [documented: engine/vendor/bevy_pbr/src/render/pbr_functions.wesl, bevy_pbr
/// 0.20.1, after lights/display_shader.rs `DISPLAY_EDITS`, the sun visibility's and the
/// ambient occlusion's hooks; the ambient occlusion's hook rewrites the environment map light
/// lookup (ssao_lighting/hook.rs `ENV_LIGHT_HOOKED`) but keeps these anchors word for word], in order, each at the
/// first occurrence of its anchor after the last edit: (anchor, replacement).
pub const GATE_EDITS: [(&str, &str); 4] = [
    (
        "    // Environment map light (indirect)\n@if(ENVIRONMENT_MAP) {\n",
        "    // Environment map light (indirect)
    // NVForever reflection gate (nvforever lights/reflection_gate.rs): an opted-in fragment
    // only (NVF_PBR_REFLECT), and no cube lookup where its weight is 0.
@if(ENVIRONMENT_MAP && NVF_PBR_REFLECT) {
    if specular_occlusion > 0.0 {
",
    ),
    (
        "        indirect_light += environment_light.specular * specular_occlusion;\n    }\n}\n",
        "        indirect_light += environment_light.specular * specular_occlusion;\n    }\n    }\n}\n",
    ),
    (
        "@if(ENVIRONMENT_MAP) {\n\n@if(STANDARD_MATERIAL_DIFFUSE_OR_SPECULAR_TRANSMISSION) {\n",
        "// NVForever reflection gate (nvforever lights/reflection_gate.rs): opted-in fragments only.
@if(ENVIRONMENT_MAP && NVF_PBR_REFLECT) {

@if(STANDARD_MATERIAL_DIFFUSE_OR_SPECULAR_TRANSMISSION) {
",
    ),
    (
        "    let transmitted_environment_light = environment_map::environment_map_light(
        &transmissive_environment_light_input,
        &clusterable_object_index_ranges,
        false,
    );
",
        "    // NVForever reflection gate: no cube lookup where the weight is 0 (the light stays zero).
    var transmitted_environment_light: environment_map::EnvironmentMapLight;
    if specular_occlusion > 0.0 {
    transmitted_environment_light = environment_map::environment_map_light(
        &transmissive_environment_light_input,
        &clusterable_object_index_ranges,
        false,
    );
    }
",
    ),
];

/// `source` (lights.rs's patched `pbr_functions`) with [`GATE_EDITS`]; `None` when an anchor
/// is missing (Bevy or an earlier patch changed), and the caller keeps `source` and leaves
/// reflections off. Also `None` if anything but the module's import is left under a plain
/// `@if(ENVIRONMENT_MAP)` afterwards (a new block in a later Bevy would leak the cube to
/// every lit shader).
pub fn gate_patched(source: &str) -> Option<String> {
    let out = apply_edits(source, &GATE_EDITS)?;
    ungated_blocks(&out).is_empty().then_some(out)
}

/// `source` with `edits`, each at the first occurrence of its anchor after the last edit.
fn apply_edits(source: &str, edits: &[(&str, &str)]) -> Option<String> {
    let mut out = String::with_capacity(source.len() + 512);
    let mut rest = source;
    for (anchor, text) in edits {
        let at = rest.find(anchor)?;
        out.push_str(&rest[..at]);
        out.push_str(text);
        rest = &rest[at + anchor.len()..];
    }
    out.push_str(rest);
    Some(out)
}

/// The byte offsets of every `@if(ENVIRONMENT_MAP)` in `source` that does not guard the
/// environment map module's import.
pub fn ungated_blocks(source: &str) -> Vec<usize> {
    const PLAIN: &str = "@if(ENVIRONMENT_MAP)";
    source.match_indices(PLAIN).map(|(at, _)| at).filter(|&at| !source[at + PLAIN.len()..].starts_with(" import ")).collect()
}

