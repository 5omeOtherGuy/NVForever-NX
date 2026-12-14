//! Physical PBR lighting (the Physical lighting row): `pbr_lighting.wesl` with OpenPBR
//! `Fd_OrenNayar` EON diffuse, reciprocal dielectric coupling, desktop 0.045 roughness
//! floor, physical inverse-square attenuation, `pbr_functions.wesl` with procedural
//! `ENVIRONMENT_MAP` IBL and Frostbite specular AO, and `fog.wesl` with linear
//! Beer-Lambert extinction/inscattering, validated by Naga across all world shaders.

mod support;
use support::{Compiled, Compiler};

/// Whether the composed module declares group 0, binding `binding`.
fn binds(compiled: &Compiled, binding: u32) -> bool {
    compiled
        .module
        .global_variables
        .iter()
        .any(|(_, g)| g.binding.as_ref().is_some_and(|b| b.group == 0 && b.binding == binding))
}

#[test]
fn switch_pbr_shadow_samplers_fit_fragment_budget() {
    let mut compiler = Compiler::with_physical_pbr();
    for alpha in [false, true] {
        let mut defs = vec![
            "NVF_PHYSICAL_PBR",
            "PCSS_SAMPLERS_AVAILABLE",
            "SHADOW_FILTER_METHOD_TEMPORAL",
            "PBR_SPECULAR_TEXTURES_SUPPORTED",
            "ENVIRONMENT_MAP",
            "TONEMAP_IN_SHADER",
            "TONEMAP_METHOD_NONE",
            "NVF_SUN_VISIBILITY",
            "NVF_RTGI_VOLUME",
            "NVF_AERIAL_LUT",
        ];
        if alpha {
            defs.push("BLEND_ALPHA");
        }
        let compiled = compiler.compile("bevy_pbr/render/pbr.wesl", &defs);
        let samplers = compiled.module.global_variables.iter().filter(|(_, variable)| {
            matches!(compiled.module.types[variable.ty].inner, naga::TypeInner::Sampler { .. })
        }).count();
        assert!(samplers <= 16, "alpha={alpha}: {samplers} fragment samplers exceed the Switch limit");
        let shadow_samplers = compiled.module.global_variables.iter().filter(|(_, variable)| {
            variable.binding.as_ref().is_some_and(|b| b.group == 0 && [3, 4, 6, 7].contains(&b.binding))
                && matches!(compiled.module.types[variable.ty].inner, naga::TypeInner::Sampler { .. })
        }).count();
        assert_eq!(shadow_samplers, 3, "point and directional PCSS must share a linear sampler to leave room for material samplers");
    }
}

fn has_fn(compiled: &Compiled, needle: &str) -> bool {
    compiled
        .module
        .functions
        .iter()
        .any(|(_, f)| f.name.as_deref().is_some_and(|n| n.contains(needle)))
}

#[test]
fn every_world_material_compiles_with_physical_pbr() {
    let mut compiler = Compiler::with_physical_pbr();
    for (shader, extra) in [
        ("nvf_assets/nif_material.wesl", &["NVF_PHYSICAL_PBR"][..]),
        ("nvf_assets/nif_material.wesl", &["NVF_PHYSICAL_PBR", "NIF_SURFACE_BLEND"][..]),
        ("nvf_assets/nif_material.wesl", &["NVF_PHYSICAL_PBR", "MAY_DISCARD"][..]),
        ("nvf_assets/nif_material.wesl", &["NVF_PHYSICAL_PBR", "FIRST_PERSON_DEPTH"][..]),
        (
            "nvf_assets/nif_material.wesl",
            &["NVF_PHYSICAL_PBR", "FIRST_PERSON_DEPTH", "SHADE_LIGHT"][..],
        ),
        ("nvforever/terrain.wesl", &["NVF_PHYSICAL_PBR"][..]),
        ("nvforever/grass.wesl", &[][..]),
        // Canopy shading (part 3b of #3828's split).
        ("nvforever/grass.wesl", &["NVF_PHYSICAL_PBR", "NVF_CANOPY", "VERTEX_UVS_B", "VERTEX_COLORS"][..]),
        ("nvforever/tree.wesl", &["TREE_LEAVES"][..]),
        ("nvforever/tree.wesl", &["TREE_LEAVES", "NVF_PHYSICAL_PBR", "NVF_CANOPY", "VERTEX_UVS_B", "VERTEX_COLORS"][..]),
        ("nvforever/tree.wesl", &["TREE_LEAVES", "NVF_CROWN_SHADOW"][..]),
        ("bevy_pbr/render/pbr.wesl", &[][..]),
    ] {
        for env_map in [false, true] {
            for on in [false, true] {
                let mut defs = extra.to_vec();
                defs.push("DISTANCE_FOG");
                if env_map {
                    defs.push("ENVIRONMENT_MAP");
                }
                if on {
                    defs.push("NVF_AMBIENT_OCCLUSION");
                }
                let compiled = compiler.compile(shader, &defs);
                assert_eq!(
                    binds(&compiled, 43),
                    on,
                    "{shader} {defs:?}: the uniform at binding 43"
                );
                let first_person = defs.contains(&"FIRST_PERSON_DEPTH");
                assert_eq!(
                    binds(&compiled, 44),
                    on && !first_person,
                    "{shader} {defs:?}: the texture at binding 44"
                );
                assert!(
                    has_fn(&compiled, "Fd_OrenNayar"),
                    "{shader} {defs:?}: Fd_OrenNayar present in Naga module"
                );
                assert!(
                    has_fn(&compiled, "nvf_dielectric_E"),
                    "{shader} {defs:?}: nvf_dielectric_E present in Naga module"
                );
                assert_eq!(
                    has_fn(&compiled, "nvf_specular_ao"),
                    env_map && on,
                    "{shader} {defs:?}: nvf_specular_ao present iff ENVIRONMENT_MAP && NVF_AMBIENT_OCCLUSION"
                );
                assert_eq!(
                    has_fn(&compiled, "nvf_physical_occlusion"),
                    on && !first_person,
                    "{shader} {defs:?}: nvf_physical_occlusion present iff NVF_AMBIENT_OCCLUSION && !FIRST_PERSON_DEPTH"
                );
                // Physical lighting adds linear light: the plain multi-bounce fit, never the
                // display-value sum's decoded one (ssao_lighting.wesl, #5169).
                assert_eq!(
                    has_fn(&compiled, "nvf_ao_multibounce_linear"),
                    on,
                    "{shader} {defs:?}: the linear multi-bounce fit iff NVF_AMBIENT_OCCLUSION"
                );
                assert!(
                    !has_fn(&compiled, "nvf_ao_multibounce_display"),
                    "{shader} {defs:?}: no display-value multi-bounce under Physical lighting"
                );
                assert!(
                    compiled
                        .module
                        .entry_points
                        .iter()
                        .any(|e| e.stage == naga::ShaderStage::Fragment),
                    "{shader} {defs:?}: a fragment entry point"
                );
            }
        }
    }
}

#[test]
fn sky_shader_validates_with_and_without_premultiply_alpha() {
    let mut compiler = Compiler::with_physical_pbr();
    for defs in [&[][..], &["PREMULTIPLY_ALPHA", "BLEND_PREMULTIPLIED_ALPHA"][..]] {
        let compiled = compiler.compile("nvforever/sky.wesl", defs);
        assert!(
            has_fn(&compiled, "tony_inverse_rgb"),
            "nvforever/sky.wesl {defs:?}: tony_inverse_rgb present in Naga module"
        );
        assert!(
            has_fn(&compiled, "eval_physical_sky"),
            "nvforever/sky.wesl {defs:?}: eval_physical_sky present in Naga module"
        );
        assert!(
            compiled
                .module
                .entry_points
                .iter()
                .any(|e| e.stage == naga::ShaderStage::Fragment),
            "nvforever/sky.wesl {defs:?}: a fragment entry point"
        );
    }
}

#[test]
fn imagespace_shader_validates_under_physical_pbr() {
    let mut compiler = Compiler::with_physical_pbr();
    compiler.register(
        "bevy_core_pipeline/fullscreen_vertex_shader.wesl",
        "struct FullscreenVertexOutput {\n    @builtin(position) position: vec4<f32>,\n    @location(0) uv: vec2<f32>,\n};\n".into(),
    );
    let compiled = compiler.compile("nvforever/imagespace.wesl", &[]);
    assert!(binds(&compiled, 0) && binds(&compiled, 2), "screen and grade bindings present");
    assert!(
        compiled
            .module
            .entry_points
            .iter()
            .any(|e| e.stage == naga::ShaderStage::Fragment),
        "nvforever/imagespace.wesl: a fragment entry point"
    );
}

#[test]
fn blend_multiply_decals_attenuate_with_fog_transmittance() {
    for physical_pbr in [false, true] {
        let mut compiler = if physical_pbr {
            Compiler::with_physical_pbr()
        } else {
            Compiler::with_ambient_occlusion_hook()
        };
        for defs in [
            &["BLEND_MULTIPLY"][..],
            &["BLEND_MULTIPLY", "DISTANCE_FOG"][..],
        ] {
            let mut full_defs = defs.to_vec();
            if physical_pbr {
                full_defs.push("NVF_PHYSICAL_PBR");
            }
            let compiled = compiler.compile("nvf_assets/nif_material.wesl", &full_defs);
            assert!(
                compiled
                    .module
                    .entry_points
                    .iter()
                    .any(|e| e.stage == naga::ShaderStage::Fragment),
                "physical={physical_pbr} {full_defs:?}: fragment validates"
            );
        }
    }
}

/// #5367: Physical lighting keeps the sky's diffuse light ungated (`ENVIRONMENT_MAP`) on every
/// surface, in a run without the reflection cube (the physical loop as it is) and in one with
/// it (the reflection pairing after the loop, nvforever lights/reflection_gate.rs
/// `PHYSICAL_PAIR_EDITS`: the cube's specular for an opted-in fragment with a weight, the
/// sky's diffuse cube along the reflection for every other). Both compile for a NIF with the
/// opt-in (authored or not; authoredness is a uniform), one without it, and terrain, with
/// and without the ambient occlusion's def.
#[test]
fn physical_lighting_with_authored_reflections_keeps_decoupled_ibl() {
    for (pairing, mut compiler) in [(false, Compiler::with_physical_pbr()), (true, Compiler::with_physical_pbr_and_pairing())] {
        for (shader, extra) in [
            ("nvf_assets/nif_material.wesl", &["NVF_PHYSICAL_PBR", "NVF_PBR_REFLECT"][..]),
            ("nvf_assets/nif_material.wesl", &["NVF_PHYSICAL_PBR", "NVF_PBR_REFLECT", "NVF_PBR_METAL"][..]),
            ("nvf_assets/nif_material.wesl", &["NVF_PHYSICAL_PBR"][..]),
            ("nvforever/terrain.wesl", &["NVF_PHYSICAL_PBR"][..]),
        ] {
            for env_map in [false, true] {
                let mut defs = extra.to_vec();
                defs.extend(["DISTANCE_FOG", "NVF_AMBIENT_OCCLUSION"]);
                if env_map {
                    defs.push("ENVIRONMENT_MAP");
                }
                let compiled = compiler.compile(shader, &defs);
                assert!(
                    compiled.module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Fragment),
                    "pairing={pairing} {shader} {defs:?}: a fragment entry point"
                );
                assert_eq!(
                    has_fn(&compiled, "nvf_specular_ao"),
                    env_map,
                    "pairing={pairing} {shader} {defs:?}: physical IBL specular AO active iff ENVIRONMENT_MAP"
                );
                assert_eq!(
                    has_fn(&compiled, "nvf_ambient_ratio"),
                    !env_map,
                    "pairing={pairing} {shader} {defs:?}: flat ambient fallback compiled only without ENVIRONMENT_MAP"
                );
                // Without the ambient occlusion's def the pairing's stand-in takes the plain
                // occlusion: it compiles as well.
                defs.retain(|d| *d != "NVF_AMBIENT_OCCLUSION");
                let compiled = compiler.compile(shader, &defs);
                assert!(
                    compiled.module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Fragment),
                    "pairing={pairing} {shader} {defs:?}: a fragment entry point"
                );
            }
        }
    }
}

/// #5131: Physical lighting with reflections off (no gate, the sky's image-based light on the
/// view): an authored metal is metallic (nvf-assets authored.rs `authored_metallic`), so the
/// NIF main pass's metal def (`NVF_PBR_METAL`, nif_material.rs `METAL_DEF`) compiles the
/// own-cube test and the metal gain's lift (`nvf_view_has_cube`, `nvf_metal_base`) in a view
/// with an environment map, and the hold alone without one; without the def neither.
#[test]
fn physical_lighting_without_reflections_keeps_the_metal_gain() {
    let mut compiler = Compiler::with_physical_pbr();
    for (extra, wanted) in [
        (&["NVF_PHYSICAL_PBR", "NVF_PBR_METAL", "ENVIRONMENT_MAP"][..], true),
        (&["NVF_PHYSICAL_PBR", "NVF_PBR_METAL", "ENVIRONMENT_MAP", "FIRST_PERSON_DEPTH", "SHADE_LIGHT"][..], true),
        (&["NVF_PHYSICAL_PBR", "NVF_PBR_METAL"][..], false),
        (&["NVF_PHYSICAL_PBR", "ENVIRONMENT_MAP"][..], false),
    ] {
        let mut defs = extra.to_vec();
        defs.push("DISTANCE_FOG");
        let compiled = compiler.compile("nvf_assets/nif_material.wesl", &defs);
        assert!(
            compiled.module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Fragment),
            "{defs:?}: a fragment entry point"
        );
        assert_eq!(has_fn(&compiled, "nvf_metal_base"), wanted, "{defs:?}: the metal gain's lift");
        assert_eq!(has_fn(&compiled, "nvf_view_has_cube"), wanted, "{defs:?}: the own-cube test");
    }
}

/// Whether a function whose name contains `name_part` holds an `f32` literal equal to
/// `target` (within `1e-6`); false when no such function is in the module.
fn function_has_f32_literal(compiled: &Compiled, name_part: &str, target: f32) -> bool {
    compiled.module.functions.iter().any(|(_, f)| {
        f.name.as_deref().is_some_and(|n| n.contains(name_part))
            && f.expressions.iter().any(|(_, e)| matches!(e, naga::Expression::Literal(naga::Literal::F32(v)) if (*v - target).abs() < 1e-6))
    })
}

/// #5133: under Physical lighting the player's flashlight on first-person shapes
/// (`FIRST_PERSON_DEPTH`) takes the display sum's share, in the point and the spot light
/// loop alike: the diffuse part `nvf_first_person_diffuse` (the display helper's own text),
/// the specular part evaluated again alone and scaled as `DISPLAY_EDITS` scale it; the
/// subsurface terms (skin, foliage, hair, cloth) take the diffuse scale. Other shapes keep
/// the plain line.
#[test]
fn the_physical_light_loop_scales_the_flashlight_on_first_person_shapes() {
    use support::production_display_shader as shader;
    let diffuse = shader::FIRST_PERSON_FLASHLIGHT_DIFFUSE;
    let specular = shader::FIRST_PERSON_FLASHLIGHT_SPECULAR;
    let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let source = std::fs::read_to_string(engine.join("vendor/bevy_pbr/src/render/pbr_functions.wesl")).expect("vendored pbr_functions.wesl");
    let patched = shader::physical_patched(&shader::unix_lines(&source)).expect("physical_patched applies");

    assert!(!patched.contains("NVF_FIRST_PERSON_HELPERS"), "the helpers' mark is replaced");
    assert_eq!(patched.matches("fn nvf_is_flashlight(").count(), 1, "the flashlight's mark, once");
    assert_eq!(patched.matches("fn nvf_first_person_diffuse(").count(), 1, "the diffuse scale's helper, once");
    assert_eq!(
        patched.matches(&format!("let nvf_fp_scale = select(1.0, {diffuse:.2}, nvf_is_flashlight(light_id));")).count(),
        1,
        "the diffuse scale is the Rust constant"
    );
    assert_eq!(
        patched.matches(&format!("let nvf_fp_specular = select(1.0, {specular:.2}, nvf_is_flashlight(light_id));")).count(),
        1,
        "the specular scale is the Rust constant"
    );
    for (kind, call) in [
        ("point", "lighting::point_light(light_id, &lighting_input, false, true)"),
        ("spot", "lighting::spot_light(light_id, &lighting_input, false)"),
    ] {
        let plain = format!("        @if(!FIRST_PERSON_DEPTH)\n        direct_light += light_contrib * shadow; // nvf_physical_{kind}\n");
        assert_eq!(patched.matches(&plain).count(), 1, "{kind}: other shapes keep the plain line");
        let scaled = format!("nvf_fp_contrib = nvf_first_person_physical(light_id, light_contrib, {call});");
        assert_eq!(patched.matches(&scaled).count(), 1, "{kind}: the flashlight's share on first-person shapes");
        let added = format!("        @if(FIRST_PERSON_DEPTH)\n        direct_light += nvf_fp_contrib * shadow; // nvf_physical_{kind}\n");
        assert_eq!(patched.matches(&added).count(), 1, "{kind}: the scaled light is what is added");
    }

    let sss = support::production_sss_hook::hook_patched(&patched, true).expect("the subsurface hook applies");
    for term in [
        "nvf_skin_pt_ao * nvf_first_person_diffuse(light_id);",
        "nvf_skin_sp_ao * nvf_first_person_diffuse(light_id);",
        "nvf_foliage_pt_ao * nvf_first_person_diffuse(light_id);",
        "nvf_foliage_sp_ao * nvf_first_person_diffuse(light_id);",
        "nvf_hair_pt_ao * nvf_first_person_diffuse(light_id);",
        "nvf_hair_sp_ao * nvf_first_person_diffuse(light_id);",
        "nvf_outfit_pt_ao * nvf_first_person_diffuse(light_id);",
        "nvf_outfit_sp_ao * nvf_first_person_diffuse(light_id);",
    ] {
        // The skin's term and its diffuse share (NVF_SKIN_SPLIT) both.
        let want = if term.starts_with("nvf_skin") { 2 } else { 1 };
        assert_eq!(sss.matches(term).count(), want, "{term}");
    }

    // Composed and validated: the scales are in the first-person shaders and not elsewhere.
    let mut compiler = Compiler::with_physical_pbr();
    let mut sss_compiler = Compiler::with_sss(true);
    for first_person in [false, true] {
        let mut defs = vec!["NVF_PHYSICAL_PBR", "DISTANCE_FOG"];
        if first_person {
            defs.extend(["FIRST_PERSON_DEPTH", "SHADE_LIGHT"]);
        }
        let compiled = compiler.compile("nvf_assets/nif_material.wesl", &defs);
        assert_eq!(function_has_f32_literal(&compiled, "nvf_first_person_diffuse", diffuse), first_person, "{defs:?}: diffuse scale");
        assert_eq!(function_has_f32_literal(&compiled, "nvf_first_person_physical", specular), first_person, "{defs:?}: specular scale");
    }

    // The subsurface hooks' terms call the diffuse scale from the light loop itself (the
    // point and spot lights' terms; the skin's diffuse share too under NVF_SKIN_SPLIT), on
    // first-person shapes and elsewhere alike (where it is 1): skin, split skin, hair and
    // cloth.
    let textured = ["NVF_PHYSICAL_PBR", "VERTEX_UVS", "VERTEX_UVS_A", "STANDARD_MATERIAL_BASE_COLOR_TEXTURE"];
    let variants: [(Vec<&'static str>, usize); 4] = [
        (vec!["NVF_PHYSICAL_PBR", "DISTANCE_FOG", "NVF_SKIN_SSS"], 2),
        (vec!["NVF_PHYSICAL_PBR", "DISTANCE_FOG", "NVF_SKIN_SSS", "NVF_SKIN_SPLIT", "DEPTH_PREPASS", "NVF_SKIN_ALBEDO"], 4),
        ([&textured[..], &["NVF_HAIR"][..]].concat(), 2),
        ([&textured[..], &["NVF_OUTFIT"][..]].concat(), 2),
    ];
    for (base, hooked_calls) in variants {
        for first_person in [false, true] {
            let mut defs = base.clone();
            if first_person {
                defs.extend(["FIRST_PERSON_DEPTH", "SHADE_LIGHT"]);
            }
            let compiled = sss_compiler.compile("nvf_assets/nif_material.wesl", &defs);
            assert!(compiled.module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Fragment), "{defs:?}: a fragment entry point");
            assert_eq!(
                count_calls_to(&compiled, "nvf_apply_pbr_lighting", "nvf_first_person_diffuse"),
                hooked_calls,
                "{defs:?}: the subsurface terms take the flashlight's diffuse scale"
            );
            assert_eq!(function_has_f32_literal(&compiled, "nvf_first_person_diffuse", diffuse), first_person, "{defs:?}: the scale is 0.15 on first-person shapes only");
        }
    }
}

/// How many calls functions whose names contain `caller_part` make, directly, to functions
/// whose names contain `callee_part` (first_person_shade_light.rs has the same walk).
fn count_calls_to(compiled: &Compiled, caller_part: &str, callee_part: &str) -> usize {
    let callees: Vec<_> = compiled
        .module
        .functions
        .iter()
        .filter(|(_, f)| f.name.as_deref().is_some_and(|n| n.contains(callee_part)))
        .map(|(h, _)| h)
        .collect();
    fn walk(block: &naga::Block, callees: &[naga::Handle<naga::Function>]) -> usize {
        block
            .iter()
            .map(|stmt| match stmt {
                naga::Statement::Call { function, .. } if callees.contains(function) => 1,
                naga::Statement::Block(b) => walk(b, callees),
                naga::Statement::If { accept, reject, .. } => walk(accept, callees) + walk(reject, callees),
                naga::Statement::Switch { cases, .. } => cases.iter().map(|c| walk(&c.body, callees)).sum(),
                naga::Statement::Loop { body, continuing, .. } => walk(body, callees) + walk(continuing, callees),
                _ => 0,
            })
            .sum()
    }
    compiled
        .module
        .functions
        .iter()
        .filter(|(_, f)| f.name.as_deref().is_some_and(|n| n.contains(caller_part)))
        .map(|(_, f)| walk(&f.body, &callees))
        .sum()
}

/// Physical directional PCSS (`nvf_sample_directional_pcss`) compiles and validates under
/// Naga with point-sampled depth loads (`nvf_load_directional_depth`), receiver-plane bias,
/// and all combinations of `PCSS_SAMPLERS_AVAILABLE`, `TEMPORAL_JITTER`,
/// `SHADOW_FILTER_METHOD_TEMPORAL`, and `NO_ARRAY_TEXTURES_SUPPORT` (#6076).
#[test]
fn directional_pcss_compiles_across_temporal_and_array_variants() {
    let mut compiler = Compiler::with_physical_pbr();
    for pcss in [false, true] {
        for temporal_jitter in [false, true] {
            for shadow_temporal in [false, true] {
                for no_array in [false, true] {
                    let mut defs = vec!["NVF_PHYSICAL_PBR"];
                    if pcss {
                        defs.push("PCSS_SAMPLERS_AVAILABLE");
                    }
                    if temporal_jitter {
                        defs.push("TEMPORAL_JITTER");
                    }
                    if shadow_temporal {
                        defs.push("SHADOW_FILTER_METHOD_TEMPORAL");
                    }
                    if no_array {
                        defs.push("NO_ARRAY_TEXTURES_SUPPORT");
                    }
                    let compiled = compiler.compile("bevy_pbr/render/pbr.wesl", &defs);
                    assert!(
                        has_fn(&compiled, "nvf_sample_directional_pcss"),
                        "{defs:?}: nvf_sample_directional_pcss present"
                    );
                    assert_eq!(
                        has_fn(&compiled, "nvf_load_directional_depth"),
                        pcss,
                        "{defs:?}: nvf_load_directional_depth called iff PCSS_SAMPLERS_AVAILABLE"
                    );
                }
            }
        }
    }
}

#[test]
fn every_world_material_compiles_with_physical_aerial_lut() {
    let mut compiler = Compiler::with_physical_pbr();
    for (shader, extra) in [
        ("nvf_assets/nif_material.wesl", &["NVF_PHYSICAL_PBR"][..]),
        ("nvforever/terrain.wesl", &["NVF_PHYSICAL_PBR"][..]),
        ("nvforever/grass.wesl", &["NVF_PHYSICAL_PBR"][..]),
        ("nvforever/tree.wesl", &["TREE_LEAVES", "NVF_PHYSICAL_PBR"][..]),
        ("bevy_pbr/render/pbr.wesl", &[][..]),
    ] {
        for aerial in [false, true] {
            let mut defs = extra.to_vec();
            defs.push("DISTANCE_FOG");
            if aerial {
                defs.push("NVF_AERIAL_LUT");
            }
            let compiled = compiler.compile(shader, &defs);
            for binding in [53u32, 54, 55] {
                assert_eq!(
                    binds(&compiled, binding),
                    aerial,
                    "{shader} {defs:?}: physical aerial binding {binding}"
                );
            }
            assert_eq!(
                has_fn(&compiled, "nvf_apply_physical_aerial"),
                aerial,
                "{shader} {defs:?}: nvf_apply_physical_aerial present iff NVF_AERIAL_LUT"
            );
            assert!(
                compiled
                    .module
                    .entry_points
                    .iter()
                    .any(|e| e.stage == naga::ShaderStage::Fragment),
                "{shader} {defs:?}: a fragment entry point"
            );
        }
    }
}

/// #6075: grass.wesl's backlit-scrub fallback (Physical lighting, subsurface scattering off)
/// takes the sun as the surface's own light loop does: the contact shadow where the view has
/// it, and the sun visibility (clouds K, terrain T) where the view has it. Each combination
/// composes and validates, and the fallback reads the combiner only with its def.
#[test]
fn grass_scrub_translucency_reads_the_combined_sun_visibility() {
    let mut compiler = Compiler::with_physical_pbr();
    for sun in [false, true] {
        for contact in [false, true] {
            let mut defs = vec!["NVF_PHYSICAL_PBR", "NVF_CANOPY", "DISTANCE_FOG"];
            if sun {
                defs.extend(["NVF_SUN_VISIBILITY", "NVF_CLOUD_VISIBILITY", "NVF_TERRAIN_VISIBILITY"]);
            }
            if contact {
                defs.extend(["CONTACT_SHADOWS", "DEPTH_PREPASS"]);
            }
            let compiled = compiler.compile("nvforever/grass.wesl", &defs);
            assert_eq!(has_fn(&compiled, "nvf_sun_visibility"), sun, "{defs:?}: the sun visibility combiner");
            assert_eq!(has_fn(&compiled, "nvf_terrain_visibility"), sun, "{defs:?}: the terrain term");
            assert_eq!(has_fn(&compiled, "calculate_contact_shadow"), contact, "{defs:?}: the contact shadow");
            assert!(
                compiled.module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Fragment),
                "{defs:?}: a fragment entry point"
            );
        }
    }
}
