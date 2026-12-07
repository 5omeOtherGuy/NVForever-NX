//! #6142: the character revision and a trait whose ability's script effect adds with
//! ModActorValue in ScriptEffectStart only (Old World Blues' Skilled).

use crate::data::{GameData, PerkDef, PerkEffect, PerkEntry};
use crate::functions::Ctx;
use crate::game::{ActiveEffect, Game, GameConfig, InstKey};
use fnv_esm::{LoadOrder, Schema};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const P: FormId = FormId::PLAYER_REF;
const SKILLED: FormId = FormId(0x0000_7001);
const SKILLED_AE: FormId = FormId(0x0000_7002);
const SKILLED_BE: FormId = FormId(0x0000_7003);
/// Barter's actor value code.
const BARTER: u16 = 32;

fn empty_game() -> (GameData, FormStore, RefTable) {
    let plugins: &[fnv_esm::Plugin] = &[];
    let lo = LoadOrder::new(plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let path = root.join("script/functions.json");
    let catalog: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalog, &refs);
    (data, forms, refs)
}

fn ctx(unit: &str, inst: Option<InstKey>) -> Ctx {
    Ctx { unit: unit.into(), opcode: 0, on: Some(P), self_ref: None, action_ref: None, quest: None, inst, in_condition: false }
}

/// The trait's ability starts: an active effect from SKILLED_AE on the player, and its
/// script's ScriptEffectStart, `player.ModActorValue Barter 5`.
fn skilled_starts(g: &mut Game, id: u32) {
    g.effects.push(ActiveEffect {
        id,
        target: P,
        source: SKILLED_AE,
        effect: SKILLED_BE,
        index: 0,
        magnitude: 0,
        duration: 0.0,
        elapsed: 0.0,
        permanent: true,
        caster: None,
        script: None,
        change: None,
        usage: 0.0,
        worn: None,
        inactive: false,
    });
    crate::functions::actor::add_modifier(g, P, BARTER, 5.0).unwrap();
    crate::revision::note_ability_mod(g, &ctx("OldWorldBlues.esm|SCPT 0x01012EBB", Some(InstKey::Effect { id })), P, BARTER, 5.0);
}

fn ability_ends(g: &mut Game, id: u32) {
    g.effects.retain(|e| e.id != id);
}

fn barter_mod(g: &Game) -> f64 {
    g.extra.get(&P).and_then(|x| x.av_permanent.get(&BARTER)).copied().unwrap_or(0.0)
}

fn data_with_skilled() -> (GameData, FormStore, RefTable) {
    let (mut data, forms, refs) = empty_game();
    data.spell_types.insert(SKILLED_AE, crate::abilities::SPELL_ABILITY);
    data.perks.insert(
        SKILLED,
        PerkDef {
            name: "Skilled".into(),
            description: String::new(),
            icon: None,
            is_trait: true,
            min_level: 0,
            ranks: 1,
            playable: true,
            hidden: false,
            conditions: Some(Vec::new()),
            entries: vec![PerkEntry { rank: 0, priority: 0, ordinal: 0, effect: PerkEffect::Ability(SKILLED_AE) }],
        },
    );
    data.perk_ability_spells.insert(SKILLED_AE);
    (data, forms, refs)
}

#[test]
fn a_trait_retaken_at_the_revision_adds_its_script_bonus_once() {
    let (data, forms, refs) = data_with_skilled();
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.player.perks.insert(SKILLED, 1);
    skilled_starts(&mut g, 1);
    assert_eq!(barter_mod(&g), 5.0);
    // The revision script's RemovePerk takes the trait and what its script added.
    let rev = ctx(crate::revision::REVISION_UNIT, None);
    crate::revision::take_back_trait_mods(&mut g, &rev, SKILLED);
    g.player.perks.remove(&SKILLED);
    ability_ends(&mut g, 1);
    assert_eq!(barter_mod(&g), 0.0);
    // Taken again in the trait menu: a new effect, its Start adds +5 once more.
    g.player.perks.insert(SKILLED, 1);
    skilled_starts(&mut g, 2);
    assert_eq!(barter_mod(&g), 5.0, "+5 once, not +10");
}

#[test]
fn a_trait_dropped_at_the_revision_leaves_no_bonus_and_others_keep_theirs() {
    let (data, forms, refs) = data_with_skilled();
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.player.perks.insert(SKILLED, 1);
    skilled_starts(&mut g, 1);
    // A ModActorValue of the player's own (a quest's reward), not an ability's.
    crate::functions::actor::add_modifier(&mut g, P, BARTER, 3.0).unwrap();
    crate::revision::note_ability_mod(&mut g, &ctx("FalloutNV.esm|SCPT 0x00000001", None), P, BARTER, 3.0);
    // Outside the revision a RemovePerk takes nothing back.
    crate::revision::take_back_trait_mods(&mut g, &ctx("FalloutNV.esm|SCPT 0x00000002", None), SKILLED);
    assert_eq!(barter_mod(&g), 8.0);
    crate::revision::take_back_trait_mods(&mut g, &ctx(crate::revision::REVISION_UNIT, None), SKILLED);
    g.player.perks.remove(&SKILLED);
    ability_ends(&mut g, 1);
    assert_eq!(barter_mod(&g), 3.0, "the quest's +3 stays, Skilled's +5 is gone");
}
