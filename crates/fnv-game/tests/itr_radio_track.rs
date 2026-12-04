use super::{fixture, game};
use fnv_game::Game;
use fnv_sim::{FormId, World};

#[test]
fn itr_radio_track_distinguishes_paths_stations_and_radio_off() {
    let fixture = fixture();
    let mut g = game(&fixture);
    let track = (FormId(0x801), FormId(0x811), "radio/a.wav", false);
    g.report_itr_radio_track(Some(track));
    assert!(g.console_out.is_empty());
    let handler = r#"SetEventHandler "ITR:OnRadioTrackChange" (Begin Function {string_var file, int injected}
PrintC "%z|%g" file injected
End)"#;
    g.run_source(handler, Default::default()).unwrap();

    g.report_itr_radio_track(Some(track));
    g.report_itr_radio_track(Some(track));
    assert_eq!(g.console_out, ["radio/a.wav|0"]);
    let ordinary = (track.0, track.1, "radio/b.wav", false);
    let injected = (ordinary.0, ordinary.1, ordinary.2, true);
    g.report_itr_radio_track(Some(ordinary));
    g.report_itr_radio_track(Some(injected));
    g.report_itr_radio_track(Some(injected));
    g.report_itr_radio_track(Some((FormId(0x802), injected.1, injected.2, true)));
    g.report_itr_radio_track(None);
    g.report_itr_radio_track(None);
    g.report_itr_radio_track(Some(track));
    assert_eq!(&g.console_out[1..], [
        "radio/b.wav|0", "radio/b.wav|1", "radio/b.wav|1", "|0", "radio/a.wav|0",
    ]);

    let snapshot = g.snapshot();
    let world = World::restore(g.world.forms, g.world.placed, &snapshot.sim).unwrap();
    let mut loaded = Game::restore(g.data, world, g.cfg, &snapshot).unwrap();
    loaded.put_session(g.take_session());
    // Lambda handlers belong to the old game, so register a fresh listener.
    loaded.run_source(handler, Default::default()).unwrap();
    loaded.report_itr_radio_track(Some(track));
    assert_eq!(loaded.console_out, ["radio/a.wav|0"]);
}
