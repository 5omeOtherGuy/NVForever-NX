//! The repairs a load makes to a save an earlier build left stuck (`save_repairs`, #6059).

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::{
    game::{Game, GameConfig, InstKey},
    save_repairs, GameData,
};
use fnv_script::{vm::Value, FunctionTable};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const VISITED: FormId = FormId(0x800);
const SCRIPT: FormId = FormId(0x801);
const QUEST: FormId = FormId(0x802);
const DOOR_BASE: FormId = FormId(0x803);
const CELL: FormId = FormId(0x804);
const DOOR: FormId = FormId(0x805);
/// `L38EntranceOpen`'s index in the quest's script.
const OPEN_VAR: u32 = 1;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

/// The records the repair names, by the Editor IDs FalloutNV.esm gives them.
fn fixture() -> Fixture {
    let player = record(b"NPC_", 0, 7, &[sub(b"EDID", z("Player"))]);
    let glob = record(b"GLOB", 0, VISITED.0, &[sub(b"EDID", z("VStoryEventVisitsLucky38")), sub(b"FNAM", vec![b's']), sub(b"FLTV", 0f32.to_le_bytes().to_vec())]);
    let scpt = record(b"SCPT", 0, SCRIPT.0, &[vec![sub(b"EDID", z("VDialogueLucky38EntranceScript"))], unit(1, &[], &[(OPEN_VAR, "L38EntranceOpen", 1)], &[])].concat());
    let quest = record(
        b"QUST",
        0,
        QUEST.0,
        &[sub(b"EDID", z("VDialogueLucky38Entrance")), sub(b"SCRI", SCRIPT.0.to_le_bytes().to_vec()), sub(b"DATA", [vec![1, 50, 0, 0], 0f32.to_le_bytes().to_vec()].concat())],
    );
    let door_base = record(b"DOOR", 0, DOOR_BASE.0, &[sub(b"EDID", z("Lucky38EntranceDoor"))]);
    let door = record(b"REFR", 0, DOOR.0, &[sub(b"EDID", z("Lucky38EntranceDoorActor")), sub(b"NAME", DOOR_BASE.0.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])]);
    let cell = record(b"CELL", 0, CELL.0, &[sub(b"EDID", z("Lucky38Exterior"))]);
    let children = group(CELL.0.to_le_bytes(), 6, &group(CELL.0.to_le_bytes(), 9, &door));
    let bytes = [
        tes4(),
        top(b"GLOB", &glob),
        top(b"NPC_", &player),
        top(b"SCPT", &scpt),
        top(b"QUST", &quest),
        top(b"DOOR", &door_base),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, children].concat()))),
    ]
    .concat();
    let plugins = vec![Plugin::parse(&bytes, "SaveRepairsTest.esm".into()).unwrap()];
    let order = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let path = root.join("script/functions.json");
    let catalogue = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let forms = FormStore::build(&order, &schema);
    let refs = RefTable::build(&order, &schema);
    let data = GameData::build(&order, &schema, FunctionTable::load(&path).unwrap(), &catalogue, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() })
}

fn door_open(g: &mut Game<'_>) -> bool {
    g.world.get(DOOR).unwrap().open
}

fn open_var(g: &Game<'_>) -> f64 {
    g.var(InstKey::Quest { quest: QUEST }, OPEN_VAR as u16).num()
}

#[test]
fn a_save_inside_the_lucky_38_without_its_door_opened_gets_it_opened_once() {
    let f = fixture();
    let mut g = game(&f);
    // Never been inside: nothing to repair.
    assert!(save_repairs::after_restore(&mut g).is_empty());
    assert!(!door_open(&mut g));

    // Been inside past Victor on a build whose door did not block (#1541): the door and
    // the variable are set as Victor's lines set them, and the door is to be drawn again.
    g.world.set_global(VISITED, 1.0).unwrap();
    assert_eq!(save_repairs::after_restore(&mut g), vec![DOOR]);
    assert!(door_open(&mut g));
    assert_eq!(open_var(&g), 1.0);
    // Made once: a second load changes nothing.
    assert!(save_repairs::after_restore(&mut g).is_empty());
}

#[test]
fn a_save_whose_door_was_opened_by_victor_is_left_alone() {
    let f = fixture();
    let mut g = game(&f);
    g.world.set_global(VISITED, 1.0).unwrap();
    g.store(InstKey::Quest { quest: QUEST }, Some(SCRIPT), OPEN_VAR as u16, Value::Num(1.0), "test", false);
    assert!(save_repairs::after_restore(&mut g).is_empty());
    assert!(!door_open(&mut g), "a door the player's own game left closed again stays closed");
}
