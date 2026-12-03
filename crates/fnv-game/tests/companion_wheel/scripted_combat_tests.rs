use super::*;

#[test]
fn a_passive_companion_waits_for_provocation_of_a_scripted_player_order() {
    let f = fixture();
    let mut g = game(&f);
    let (mate, customer, player) = (companion(), FormId(OTHER_REF), FormId::PLAYER_REF);
    g.extra.entry(mate).or_default().teammate = true;
    g.store(
        fnv_game::game::InstKey::Ref { reference: mate },
        Some(FormId(SCRIPT)),
        AGGRESSIVE,
        fnv_script::vm::Value::Num(0.0),
        "test",
        false,
    );
    assert!(g.is_passive_teammate(mate));
    g.start_combat(customer, player);
    assert!(g.unprovoked_scripted_fight(customer, player));
    assert!(!g.would_attack(mate, customer));
    assert!(g.hurt_by(customer, player, [0.0; 3]));
    assert!(g.would_attack(mate, customer));
}
