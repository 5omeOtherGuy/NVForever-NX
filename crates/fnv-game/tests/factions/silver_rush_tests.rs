use super::*;

fn detects(g: &mut Game<'_>, watcher: FormId, actor: FormId) {
    g.detection.pairs.insert(
        (watcher, actor),
        (
            Detection {
                band: Band::Detected,
                value: 5.0,
                ..Default::default()
            },
            g.time,
        ),
    );
}

#[test]
fn the_disabled_customer_cannot_recruit_before_awareness_is_settled() {
    let f = fixture();
    let mut g = game(&f);
    only_near(&mut g, &[COWARD_REF, HELPER_REF]);
    let (customer, guard, player) = (FormId(COWARD_REF), FormId(HELPER_REF), FormId::PLAYER_REF);
    g.start_combat(customer, player);
    // A measured target has cleared the initial scripted acquisition marker.
    fighting(&mut g, customer.0, player.0);
    detects(&mut g, guard, customer);
    assert!(g.unprovoked_scripted_fight(customer, player));
    assert_eq!(g.call_allies(), 0);

    g.world.set_enabled(customer, false).unwrap();
    g.lose_unmeasured(&[guard, player].into_iter().collect());
    assert!(!g.awareness.forced.contains(&(customer, player)));
    assert!(
        g.awareness.state(customer).in_combat(),
        "the fade left a combat entry until settlement"
    );
    assert_eq!(g.call_allies(), 0);
    g.settle_awareness();
    assert!(g.awareness.get(customer).is_none());
    assert!(!g.would_attack(guard, player));
}

#[test]
fn companions_and_guards_stay_out_of_the_unprovoked_player_order() {
    let f = fixture();
    let mut g = game(&f);
    only_near(&mut g, &[COWARD_REF, HELPER_REF, LOAFER_REF]);
    let (customer, guard, mate, player) = (
        FormId(COWARD_REF),
        FormId(HELPER_REF),
        FormId(LOAFER_REF),
        FormId::PLAYER_REF,
    );
    g.extra.entry(mate).or_default().teammate = true;
    detects(&mut g, mate, player);
    detects(&mut g, guard, customer);
    g.start_combat(customer, player);
    assert!(
        g.would_attack(customer, player),
        "the customer's order still runs"
    );
    assert!(!g.would_attack(customer, mate));
    assert!(!g.would_attack(mate, customer));
    g.begin_detection_round();
    g.prepare_round_hostility(&[customer, mate, player]);
    assert_eq!(g.round_hostility(customer, mate), Some(false));
    assert_eq!(g.round_hostility(mate, customer), Some(false));
    g.end_detection_hostility();
    assert_eq!(g.teammates_assist(), 0);
    // A residual projected target must not recruit the guard either.
    fighting(&mut g, customer.0, mate.0);
    assert!(g.unprovoked_scripted_fight(customer, mate));
    assert_eq!(g.call_allies(), 0);
    assert!(!g.would_attack(guard, mate));

    // A direct order against the companion is independent of the player order.
    g.start_combat(customer, mate);
    assert!(!g.unprovoked_scripted_fight(customer, mate));
    assert_eq!(g.call_allies(), 1);
    assert!(g.would_attack(guard, mate));
}

#[test]
fn a_scripted_attacker_that_hits_the_player_triggers_companion_defense() {
    let f = fixture();
    let mut g = game(&f);
    only_near(&mut g, &[COWARD_REF, HELPER_REF, LOAFER_REF]);
    let (customer, guard, mate, player) = (
        FormId(COWARD_REF),
        FormId(HELPER_REF),
        FormId(LOAFER_REF),
        FormId::PLAYER_REF,
    );
    g.extra.entry(mate).or_default().teammate = true;
    detects(&mut g, mate, player);
    detects(&mut g, guard, customer);
    g.start_combat(customer, player);
    assert!(!g.would_attack(mate, customer));
    assert_eq!(g.call_allies(), 0);

    fnv_game::functions::set_actor_value_current(&mut g, player, av::HEALTH, 100.0).unwrap();
    let hit = g.hit(player, 1.0, fnv_game::combat::HitInfo {
        attacker: Some(customer),
        ..Default::default()
    });
    assert!(hit.dealt > 0.0 && !hit.died, "{hit:?}");
    assert!(g.would_attack(mate, customer));
    g.begin_detection_round();
    g.prepare_round_hostility(&[customer, mate, player]);
    assert_eq!(g.round_hostility(mate, customer), Some(true));
    g.end_detection_hostility();
    assert_eq!(g.call_allies(), 1);
    assert!(g.awareness.get(mate).is_some_and(|a| {
        a.alarms.iter().any(|alarm| alarm.owner == customer && alarm.cause == Cause::Ally)
    }));
    assert!(!g.would_attack(guard, player));

    g.stop_combat(customer);
    g.start_combat(customer, player);
    assert!(!g.would_attack(mate, customer), "a fresh order needs its own hit");
}

#[test]
fn an_escort_ignores_a_disabled_attacker_before_awareness_settles() {
    use fnv_game::package::{PackageDef, PackageType, Target, TargetKind};

    let mut f = fixture();
    let (attacker, escort, player) = (FormId(BANDIT_REF), FormId(HELPER_REF), FormId::PLAYER_REF);
    let package = FormId(0x8F0);
    f.data.package_defs.insert(package, PackageDef {
        ty: PackageType::Escort,
        target: Some(Target { kind: TargetKind::Reference(Some(player)), count_distance: 0 }),
        ..Default::default()
    });
    let mut g = game(&f);
    only_near(&mut g, &[BANDIT_REF, HELPER_REF]);
    g.extra.entry(escort).or_default().current_package = Some(package);
    detects(&mut g, escort, player);
    fighting(&mut g, BANDIT_REF, PLAYER);
    g.world.set_enabled(attacker, false).unwrap();
    assert!(g.awareness.get(attacker).is_some_and(|a| a.state.in_combat() && a.targets.contains_key(&player)));

    assert_eq!(g.call_allies(), 0);
    assert!(!g.provocations.holds(escort, attacker));
    assert!(!g.awareness.get(escort).is_some_and(|a| a.alarms.iter().any(|alarm| alarm.owner == attacker)));

    g.world.set_enabled(attacker, true).unwrap();
    assert_eq!(g.escorts_assist(), 1);
    assert!(g.provocations.holds(escort, attacker));
}

#[test]
fn a_real_hit_still_calls_the_guard_and_the_players_companion() {
    let f = fixture();
    let mut g = game(&f);
    only_near(&mut g, &[COWARD_REF, HELPER_REF, LOAFER_REF]);
    let (customer, guard, mate, player) = (
        FormId(COWARD_REF),
        FormId(HELPER_REF),
        FormId(LOAFER_REF),
        FormId::PLAYER_REF,
    );
    g.extra.entry(mate).or_default().teammate = true;
    detects(&mut g, mate, player);
    detects(&mut g, guard, customer);
    g.start_combat(customer, player);
    g.attacked_by(customer, player);
    assert!(g.hurt_by(customer, player, [0.0; 3]));
    assert!(g.would_attack(customer, mate) && g.would_attack(mate, customer));
    assert_eq!(g.call_allies(), 2);
    assert!(g.awareness.get(mate).is_some_and(|a| {
        a.alarms
            .iter()
            .any(|alarm| alarm.owner == customer && alarm.cause == Cause::Ally)
    }));
    assert!(g.would_attack(guard, player));
}
