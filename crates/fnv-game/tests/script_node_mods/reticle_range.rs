use super::{query, with_game, XVal};
use fnv_game::functions::senses::Reticle;

#[test]
fn only_the_second_argument_caps_the_reticle_range() {
    with_game(|g| {
        g.senses.reticle = Some(Reticle { start: [0.0; 3], dir: [1.0, 0.0, 0.0], hit: Some(120.0), limb: None });
        for (call, expected) in [
            ("GetReticleRange", 120.0),
            ("GetReticleRange 19", 120.0),
            ("GetReticleRange 19 80.5", 80.5),
            ("GetReticleRange 19 300", 120.0),
            ("GetReticleRange 19 0", 120.0),
        ] {
            let script = format!("SetFunctionValue ({call})");
            assert!(g.run_source(&format!("eval ({call})"), Default::default()).unwrap().is_empty(), "{call}");
            assert_eq!(query(g, &script), XVal::Num(expected), "{call}");
        }
        g.senses.reticle.as_mut().unwrap().hit = None;
        assert_eq!(query(g, "SetFunctionValue (GetReticleRange 19 80.5)"), XVal::Num(-1.0));
    });
}
