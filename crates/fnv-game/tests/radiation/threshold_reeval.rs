use super::*;

#[test]
fn idle_loaded_npc_radiation_stages_follow_overrides_with_no_incoming_rads() {
    assert_idle_radiation_stages(FormId(BYSTANDER_REF), FormId(BYSTANDER));
}

#[test]
fn idle_loaded_leveled_npc_radiation_stages_follow_overrides_with_no_incoming_rads() {
    assert_idle_radiation_stages(FormId(LEVELED_BYSTANDER_REF), FormId(BYSTANDER_LIST));
}

fn assert_idle_radiation_stages(npc: FormId, base: FormId) {
    let f = fixture();
    let mut g = game(&f, 1600.0, 0.0);
    g.cfg.frame_seconds = 0.25;
    // Both bystanders are outside the marker's 500-unit radius.
    assert_eq!(g.world.get(npc).unwrap().base, base);
    set_actor_value_current(&mut g, npc, RAD_LEVEL, 60.0).unwrap();
    g.awareness.actors.insert(npc, Default::default());
    assert!(g.loaded_cells.contains(&FormId(CELL)));
    assert!(g.present(npc) && !g.is_dead(npc));
    g.settle_awareness();
    assert!(!g.awareness.actors.contains_key(&npc));
    g.tweaks.character_radiation = true;
    g.tweaks.character_radiation_stages = true;

    let has_stage = |g: &Game| g.extra[&npc].spells.contains(&FormId(SICK));
    // An active stage alone is enough to get checked against the authored threshold.
    g.add_spell(npc, FormId(SICK));
    assert!(has_stage(&g));
    g.tick();
    assert!(!has_stage(&g));
    run_stmt(&mut g, "SetHardcoreStageThreshold Rad1 50");
    g.tick();
    assert!(!has_stage(&g), "the idle pass should skip ticks before the next game second");
    for _ in 0..3 {
        g.tick();
    }
    assert!(has_stage(&g));

    g.awareness.actors.insert(npc, Default::default());
    g.settle_awareness();
    assert!(!g.awareness.actors.contains_key(&npc));
    run_stmt(&mut g, "SetHardcoreStageThreshold Rad1 200");
    g.tick();
    assert!(has_stage(&g), "an actor dropping out of awareness waits for the next idle pass");
    for _ in 0..3 {
        g.tick();
    }
    assert!(!has_stage(&g));
    assert_eq!(actor_value(&mut g, npc, RAD_LEVEL).unwrap(), 60.0);
}
