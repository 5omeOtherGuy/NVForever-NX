mod support;

use bevy_shader::ShaderDefVal;
use support::Compiler;

#[test]
fn depth_effects_compile_without_runtime_sample_count_queries() {
    let mut compiler = Compiler::with_ambient_occlusion_hook();
    for samples in [1, 2, 4, 8] {
        for (shader, features) in [
            ("water", &["DEPTH_PREPASS", "VIEW_TRANSMISSION_TEXTURE"][..]),
            ("shafts", &["SOURCE"][..]),
            ("ssgi", &[][..]),
            ("medium_air_compose", &[][..]),
        ] {
            let mut features = features.to_vec();
            if samples > 1 {
                features.push("MULTISAMPLED");
            }
            let compiled = compiler.compile_with_defs(
                &format!("nvforever/{shader}.wesl"),
                &features,
                &[ShaderDefVal::UInt("NVF_DEPTH_SAMPLES".into(), samples)],
            );
            for function in compiled.module.functions.iter().map(|(_, f)| f)
                .chain(compiled.module.entry_points.iter().map(|e| &e.function))
            {
                assert!(
                    !function.expressions.iter().any(|(_, e)| matches!(e,
                        naga::Expression::ImageQuery { query: naga::ImageQuery::NumSamples, .. })),
                    "{shader}, {samples} samples: UAM cannot compile a runtime sample-count query"
                );
            }
        }
    }
}
