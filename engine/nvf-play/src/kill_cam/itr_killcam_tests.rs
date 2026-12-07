use super::*;
use crate::sim::SimState;

#[test]
fn itr_killcam_events_follow_the_first_playing_shot_and_the_final_end() {
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    rt.game.run_source(r#"SetEventHandler "ITR:OnKillCamStart" (Begin Function {ref target}
if target == player
PrintC "start player"
endif
End)
SetEventHandler "ITR:OnKillCamEnd" (Begin Function {}
PrintC "end"
End)"#, Default::default()).unwrap();
    let (forms, refs) = (rt.game.world.forms, rt.game.world.placed);
    let mut sim = SimState { forms, refs, world: fnv_sim::World::new(forms, refs, Default::default()) };
    let mut step = |before, cam: &KillCam| {
        tell_itr_killcam(rt, &mut sim, before, itr_playing_target(cam));
        std::mem::take(&mut rt.game.console_out)
    };
    assert!(step(None, &KillCam::default()).is_empty());
    assert!(step(None, &KillCam::test_with_attack_show()).is_empty());

    let mut cam = KillCam::test_with_kill_show();
    let show = cam.show.as_mut().unwrap();
    show.target = FormId::PLAYER_REF;
    assert!(step(None, &cam).is_empty(), "a pending sequence has no playing shot");
    cam.show.as_mut().unwrap().playing = Some(Playing {
        def: own_shot(), model: None, real: 0.0, length: 1.0, out_for: 0.0,
        origin: Vec3::ZERO, forward: Vec3::Y, look: Vec3::Y, first_turn: Quat::IDENTITY, imod: None,
    });
    assert_eq!(step(None, &cam), ["start player"]);
    let before = itr_playing_target(&cam);
    assert!(step(before, &cam).is_empty());
    cam.show = None;
    assert_eq!(step(before, &cam), ["end"]);
    assert!(step(None, &cam).is_empty());
}
