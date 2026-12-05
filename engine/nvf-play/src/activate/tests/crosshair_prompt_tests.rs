//! Production activation ray -> registered source -> injected tile -> draw pieces.
use super::*;
use crate::script::ScriptState;
use crate::tiles::draw::{Look, Select, pieces};
use fnv_script::vm::XVal;
use fnv_ui::MemSource;

fn query(a: &mut App, body: &str) -> XVal {
    let mut script = a.world_mut().resource_mut::<ScriptState>();
    let g = &mut script.rt.as_mut().unwrap().game;
    let source = format!("Begin Function {{}}\n{body}\nEnd\n");
    let compiled = fnv_script::compile::compile_runtime(
        &source,
        &g.data.table,
        &fnv_game::game::GameEnv { g: &*g },
    );
    assert!(
        compiled.errors().next().is_none(),
        "physical-prompt-compile: {:?}",
        compiled.diags
    );
    g.run_query(&source, Default::default())
        .unwrap_or_else(|e| panic!("physical-prompt-source: {body}: {e}"))
}

fn prompt_scene() -> App {
    let mut a = scene(&[(CHEST_REF, 60.0)]);
    let mut script = ScriptState::over_no_plugins();
    let g = &mut script.rt.as_mut().unwrap().game;
    g.cfg.strict = true;
    let files = MemSource::default()
        .with("menus/prompt.xml", r#"<menu name="HUDMainMenu"><_calls>0</_calls><_iconAlpha>0</_iconAlpha><_icon></_icon><rect name="Prompt"><visible>1</visible><width>300</width><height>50</height><text name="Title"><visible>1</visible><font>1</font><string>Supply cache</string><width>200</width><height>20</height></text></rect></menu>"#)
        .with("menus/owned/icon.xml", r#"<image name="Icon"><visible>1</visible><width>30</width><height>30</height><alpha><copy src="io()" trait="_iconAlpha"/></alpha><filename><copy src="io()" trait="_icon"/></filename></image>"#);
    g.ui_tree.load_menu(&files, "menus/prompt.xml").unwrap();
    g.ui_files = Some(Box::new(files));
    a.insert_resource(script);
    assert_eq!(
        query(
            &mut a,
            "SetFunctionValue (InjectUIXML \"HUDMainMenu/Prompt\" \"data/menus/owned/icon.xml\")"
        ),
        XVal::Num(1.0)
    );
    query(
        &mut a,
        "SetEventHandler \"OnCrosshairOn\" (Begin Function {ref looked}
ModUIFloat \"HUDMainMenu/_calls\" 1
if GetCrosshairRef == looked
SetUIStringAlt \"HUDMainMenu/_icon\" \"textures/owned/current-target.dds\"
SetUIFloat \"HUDMainMenu/_iconAlpha\" 255
endif
End)",
    );
    a
}

#[test]
fn actual_target_ray_refreshes_prompt_image_and_parent_hiding_stays_effective() {
    let mut a = prompt_scene();
    a.update();
    assert_eq!(target(&a), Some((CHEST_REF, Source::Collision)));
    assert_eq!(
        query(&mut a, "SetFunctionValue (GetCrosshairRef == 0x302)"),
        XVal::Num(1.0),
        "real target getter is a baseline positive control"
    );
    assert_eq!(
        query(
            &mut a,
            "SetFunctionValue (GetUIFloat \"HUDMainMenu/_calls\")"
        ),
        XVal::Num(1.0),
        "physical-prompt: collision acquisition must run the registered image callback"
    );
    {
        let mut script = a.world_mut().resource_mut::<ScriptState>();
        let ui = &mut script.rt.as_mut().unwrap().game.ui_tree;
        ui.update();
        let menu = ui.find_tile("HUDMainMenu").unwrap();
        let measure = |_: f64, text: &str, _: Option<f64>| (text.len() as f64 * 8.0, 20.0);
        let (drawn, _) = pieces(
            ui,
            menu,
            &measure,
            Select::Whole {
                kept: &[],
                strip: None,
            },
            false,
        );
        let icon = ui.find_tile("HUDMainMenu/Prompt/Icon").unwrap();
        assert!(drawn.iter().any(|p| p.tile == icon && p.colour[3] == 1.0 && matches!(&p.look, Look::Picture { name, .. } if name == "textures/owned/current-target.dds")), "real draw pieces must contain the callback's current image: {drawn:?}");
        assert!(
            drawn
                .iter()
                .any(|p| matches!(&p.look, Look::Text { string, .. } if string == "Supply cache"))
        );
    }
    a.update();
    assert_eq!(
        query(
            &mut a,
            "SetFunctionValue (GetUIFloat \"HUDMainMenu/_calls\")"
        ),
        XVal::Num(1.0)
    );
    query(&mut a, "SetUIFloat \"HUDMainMenu/Prompt/visible\" 0");
    {
        let mut script = a.world_mut().resource_mut::<ScriptState>();
        let ui = &mut script.rt.as_mut().unwrap().game.ui_tree;
        ui.update();
        let menu = ui.find_tile("HUDMainMenu").unwrap();
        let icon = ui.find_tile("HUDMainMenu/Prompt/Icon").unwrap();
        assert!(
            !pieces(
                ui,
                menu,
                &|_, _, _| (8.0, 20.0),
                Select::Whole {
                    kept: &[],
                    strip: None
                },
                false
            )
            .0
            .iter()
            .any(|p| p.tile == icon),
            "callback must not defeat genuine parent hiding"
        );
    }
    a.world_mut()
        .resource_mut::<PhysState>()
        .world
        .remove_ref(CHEST_REF);
    a.update();
    assert_eq!(
        query(&mut a, "SetFunctionValue (GetCrosshairRef == 0)"),
        XVal::Num(1.0)
    );
    assert_eq!(
        query(
            &mut a,
            "SetFunctionValue (GetUIFloat \"HUDMainMenu/_calls\")"
        ),
        XVal::Num(1.0)
    );
    a.world_mut().resource_mut::<PhysState>().world.add_ref(
        &RefPose {
            form_id: DOOR_REF,
            position: [80.0, 0.0, 100.0],
            rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
        },
        &[boxed(10.0)],
    );
    a.update();
    assert_eq!(target(&a), Some((DOOR_REF, Source::Collision)));
    assert_eq!(
        query(
            &mut a,
            "SetFunctionValue (GetUIFloat \"HUDMainMenu/_calls\")"
        ),
        XVal::Num(2.0)
    );
    assert_eq!(
        query(&mut a, "SetFunctionValue (GetCrosshairRef == 0x304)"),
        XVal::Num(1.0)
    );
}

#[test]
fn actual_target_ray_dispatches_on_crosshair_off_on_switch_and_leave() {
    let mut a = scene(&[(CHEST_REF, 60.0)]);
    let mut script = ScriptState::over_no_plugins();
    let g = &mut script.rt.as_mut().unwrap().game;
    g.cfg.strict = true;
    let files = MemSource::default().with(
        "menus/prompt_off.xml",
        r#"<menu name="HUDMainMenu"><_seq>0</_seq><_onCalls>0</_onCalls><_offCalls>0</_offCalls><_onOrder>0</_onOrder><_offOrder>0</_offOrder><_offZero>0</_offZero></menu>"#,
    );
    g.ui_tree.load_menu(&files, "menus/prompt_off.xml").unwrap();
    g.ui_files = Some(Box::new(files));
    a.insert_resource(script);
    query(
        &mut a,
        r#"SetEventHandler "OnCrosshairOn" (Begin Function {ref looked}
ModUIFloat "HUDMainMenu/_seq" 1
ModUIFloat "HUDMainMenu/_onCalls" 1
SetUIFloat "HUDMainMenu/_onOrder" (GetUIFloat "HUDMainMenu/_seq")
End)
SetEventHandler "OnCrosshairOff" (Begin Function {ref left}
ModUIFloat "HUDMainMenu/_seq" 1
ModUIFloat "HUDMainMenu/_offCalls" 1
SetUIFloat "HUDMainMenu/_offOrder" (GetUIFloat "HUDMainMenu/_seq")
SetUIFloat "HUDMainMenu/_offZero" (GetCrosshairRef == 0)
SetModLocalData "ray.off_ref" left
End)"#,
    );

    // Frame 1: acquire CHEST_REF (On only, no Off).
    a.update();
    assert_eq!(target(&a), Some((CHEST_REF, Source::Collision)));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_onCalls\")"), XVal::Num(1.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_offCalls\")"), XVal::Num(0.0));

    // Frame 2: steady target fires nothing.
    a.update();
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_onCalls\")"), XVal::Num(1.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_offCalls\")"), XVal::Num(0.0));

    // Frame 3: swap CHEST_REF -> DOOR_REF in one frame: OnCrosshairOff(CHEST_REF) before OnCrosshairOn(DOOR_REF).
    {
        let mut phys = a.world_mut().resource_mut::<PhysState>();
        phys.world.remove_ref(CHEST_REF);
        phys.world.add_ref(
            &RefPose {
                form_id: DOOR_REF,
                position: [80.0, 0.0, 100.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
            },
            &[boxed(10.0)],
        );
    }
    a.update();
    assert_eq!(target(&a), Some((DOOR_REF, Source::Collision)));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_offCalls\")"), XVal::Num(1.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_onCalls\")"), XVal::Num(2.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_offOrder\")"), XVal::Num(2.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_onOrder\")"), XVal::Num(3.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetModLocalData \"ray.off_ref\")"), XVal::Ref(CHEST_REF));

    // Frame 4: remove DOOR_REF: OnCrosshairOff(DOOR_REF) with GetCrosshairRef == 0.
    a.world_mut().resource_mut::<PhysState>().world.remove_ref(DOOR_REF);
    a.update();
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_offCalls\")"), XVal::Num(2.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_onCalls\")"), XVal::Num(2.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_offZero\")"), XVal::Num(1.0));
    assert_eq!(query(&mut a, "SetFunctionValue (GetModLocalData \"ray.off_ref\")"), XVal::Ref(DOOR_REF));

    // Frame 5: empty steady frame does not re-fire.
    a.update();
    assert_eq!(query(&mut a, "SetFunctionValue (GetUIFloat \"HUDMainMenu/_offCalls\")"), XVal::Num(2.0));
}

const VALUE: &str = "HUDMainMenu/Info/justify_right_text:0";
const WEIGHT: &str = "HUDMainMenu/Info/justify_right_text:1";
const COLA: u32 = 0x901;
const MUG: u32 = 0x902;

fn item_prompt_scene() -> App {
    let mut app = scene(&[]);
    let sim = app.world().resource::<SimState>();
    let mut forms = FormStore {
        bases: sim.forms.bases.clone(),
        sigs: sim.forms.sigs.clone(),
        ..Default::default()
    };
    // `RefTable` has private fields (its base-form index): no struct update from here.
    let mut refs = RefTable::default();
    refs.refs = sim.refs.refs.clone();
    for (id, name, value) in [(COLA, "Nuka-Cola", 20), (MUG, "Coffee Mug", 1)] {
        let mut data = item(ItemKind::Misc);
        if let BaseData::Item(item) = &mut data {
            item.value = Some(value);
            item.weight = Some(1.0);
        }
        forms.bases.insert(FormId(id), base(id, Some(name), data));
        refs.refs.insert(FormId(id), placed(id, id, CELL_EXT));
    }
    let forms = Box::leak(Box::new(forms));
    let refs = Box::leak(Box::new(refs));
    app.insert_resource(SimState { forms, refs, world: World::new(forms, refs, SimConfig::default()) });
    let mut script = ScriptState::over_no_plugins();
    let game = &mut script.rt.as_mut().unwrap().game;
    let source = MemSource::default().with("menus/item_prompt.xml", r#"<menu name="HUDMainMenu">
        <template name="template_justify_right_text"><text name="justify_right_text"><visible>0</visible></text></template>
        <rect name="Info"/>
        <_calls>0</_calls><_value></_value><_weight></_weight>
        <_offValue></_offValue><_offWeight></_offWeight>
    </menu>"#);
    game.ui_tree.load_menu(&source, "menus/item_prompt.xml").unwrap();
    fnv_game::ui_hud::build(&mut game.ui_tree);
    game.ui_files = Some(Box::new(source));
    app.insert_resource(script);
    app.insert_resource(State::new(PlayState::Playing));
    query(&mut app, &format!(r#"SetEventHandler "OnCrosshairOn" (Begin Function {{ref looked}}
ModUIFloat "HUDMainMenu/_calls" 1
SetModLocalData "r5901.ref" looked
SetUIStringAlt "HUDMainMenu/_value" (GetUIString "{VALUE}/string")
SetUIStringAlt "HUDMainMenu/_weight" (GetUIString "{WEIGHT}/string")
End)"#));
    query(&mut app, &format!(r#"SetEventHandler "OnCrosshairOff" (Begin Function {{ref looked}}
SetUIStringAlt "HUDMainMenu/_offValue" (GetUIString "{VALUE}/string")
SetUIStringAlt "HUDMainMenu/_offWeight" (GetUIString "{WEIGHT}/string")
End)"#));
    app
}

fn set_ray_target(app: &mut App, old: Option<u32>, new: Option<u32>) {
    let mut phys = app.world_mut().resource_mut::<PhysState>();
    if let Some(old) = old {
        phys.world.remove_ref(old);
    }
    if let Some(new) = new {
        phys.world.add_ref(
            &RefPose { form_id: new, position: [60.0, 0.0, 100.0], rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], scale: 1.0 },
            &[boxed(10.0)],
        );
    }
}

fn read_string(app: &mut App, path: &str) -> XVal {
    query(app, &format!(r#"SetFunctionValue (GetUIString "{path}")"#))
}

fn assert_callback_figures(app: &mut App, value: &str, weight: &str) {
    assert_eq!(read_string(app, "HUDMainMenu/_value"), XVal::Str(value.into()));
    assert_eq!(read_string(app, "HUDMainMenu/_weight"), XVal::Str(weight.into()));
}

fn hud_snapshot(app: &mut App, tiled: bool, stats: Option<(&str, &str, bool)>) {
    use fnv_game::ui_hud::{self, Frame, Prompt, Shown, Texts};
    let mut script = app.world_mut().resource_mut::<ScriptState>();
    let game = &mut script.rt.as_mut().unwrap().game;
    let shown = Shown { root: true, info: stats.is_some(), ..Default::default() };
    let texts = Texts {
        radiation_word: String::new(),
        radiation_value: String::new(),
        xp_label: String::new(),
        xp_level_up: String::new(),
        needs: Default::default(),
        sneak: None,
        prompt_key: None,
        prompt_verb: None,
        frame: Frame {
            prompt: stats.map(|(value, weight, item)| Prompt {
                name: "Fixture".into(), value: value.into(), weight: weight.into(),
                empty: false, locked: false, lock_text: String::new(), item, height: 42.0,
            }),
            ..Default::default()
        },
    };
    if tiled {
        ui_hud::write_game(game, shown, &texts);
    } else {
        ui_hud::defer(game, shown, texts, None);
    }
}

#[test]
fn crosshair_callbacks_read_first_frame_item_stats_with_eager_and_deferred_hud() {
    for tiled in [false, true] {
        let mut app = item_prompt_scene();
        app.update();
        set_ray_target(&mut app, None, Some(COLA));
        hud_snapshot(&mut app, tiled, None);
        app.update();
        assert_callback_figures(&mut app, "20", "1");
        assert_eq!(query(&mut app, &format!(r#"SetFunctionValue (GetUIFloat "{VALUE}/visible")"#)), XVal::Num(0.0));

        set_ray_target(&mut app, Some(COLA), Some(MUG));
        hud_snapshot(&mut app, tiled, Some(("20", "1", true)));
        app.update();
        assert_eq!(read_string(&mut app, "HUDMainMenu/_offValue"), XVal::Str("20".into()));
        assert_eq!(read_string(&mut app, "HUDMainMenu/_offWeight"), XVal::Str("1".into()));
        assert_callback_figures(&mut app, "1", "1");
        assert_eq!(query(&mut app, &format!(r#"SetFunctionValue (GetUIFloat "{VALUE}/visible")"#)), XVal::Num(1.0));

        query(&mut app, &format!(r#"SetUIStringAlt "{VALUE}/string" "script value""#));
        app.update();
        assert_eq!(query(&mut app, r#"SetFunctionValue (GetUIFloat "HUDMainMenu/_calls")"#), XVal::Num(2.0));
        assert_eq!(read_string(&mut app, &format!("{VALUE}/string")), XVal::Str("script value".into()));

        set_ray_target(&mut app, Some(MUG), Some(CHEST_REF));
        hud_snapshot(&mut app, tiled, Some(("1", "1", true)));
        app.update();
        assert_callback_figures(&mut app, "1", "1");
        hud_snapshot(&mut app, tiled, Some(("--", "--", false)));
        assert_eq!(read_string(&mut app, &format!("{VALUE}/string")), XVal::Str("--".into()));
        assert_eq!(query(&mut app, &format!(r#"SetFunctionValue (GetUIFloat "{VALUE}/visible")"#)), XVal::Num(0.0));

        set_ray_target(&mut app, Some(CHEST_REF), None);
        hud_snapshot(&mut app, tiled, None);
        app.update();
        assert_eq!(read_string(&mut app, &format!("{WEIGHT}/string")), XVal::Str("--".into()));
        assert_eq!(query(&mut app, r#"SetFunctionValue (GetUIFloat "HUDMainMenu/_calls")"#), XVal::Num(3.0));
    }
}

fn assert_hud_figures(app: &mut App, value: &str, weight: &str) {
    assert_eq!(read_string(app, &format!("{VALUE}/string")), XVal::Str(value.into()));
    assert_eq!(read_string(app, &format!("{WEIGHT}/string")), XVal::Str(weight.into()));
}

#[test]
fn crosshair_prompt_suppression_retains_both_strings_with_eager_and_deferred_hud() {
    for eager in [false, true] {
        for suppression in ["disabled interaction", "scope", "true sights", "rollover"] {
            let mut app = item_prompt_scene();
            hud_snapshot(&mut app, eager, Some(("prior value", "prior weight", true)));
            match suppression {
                "disabled interaction" => {
                    let mut script = app.world_mut().resource_mut::<ScriptState>();
                    script.rt.as_mut().unwrap().game.gaps.interaction_disabled.insert(FormId(COLA));
                }
                "scope" => {
                    app.insert_resource(crate::aim_zoom::Scope { on: true, ..Default::default() });
                }
                "true sights" => {
                    app.insert_resource(crate::aim_zoom::TrueSights(true));
                }
                "rollover" => {
                    app.insert_resource(crate::control::ControlLocks { rollover: true, ..Default::default() });
                }
                _ => unreachable!(),
            }
            set_ray_target(&mut app, None, Some(COLA));
            app.update();
            assert_eq!(target(&app).is_none(), suppression == "disabled interaction", "{suppression}");
            assert_callback_figures(&mut app, "20", "1");
            assert!(!crate::tiles::settle_hud_for_test(app.world_mut(), eager), "{suppression}");
            assert_hud_figures(&mut app, "prior value", "prior weight");
            assert_eq!(query(&mut app, &format!(r#"SetFunctionValue (GetUIFloat "{VALUE}/visible")"#)), XVal::Num(0.0));

            set_ray_target(&mut app, Some(COLA), None);
            app.update();
            assert_eq!(target(&app), None);
            assert!(!crate::tiles::settle_hud_for_test(app.world_mut(), eager));
            assert_hud_figures(&mut app, "prior value", "prior weight");
        }
    }
}

#[test]
fn crosshair_prompt_suppression_preserves_explicit_callback_writes() {
    for eager in [false, true] {
        let mut app = item_prompt_scene();
        hud_snapshot(&mut app, eager, Some(("prior value", "prior weight", true)));
        app.insert_resource(crate::control::ControlLocks { rollover: true, ..Default::default() });
        query(&mut app, &format!(r#"SetEventHandler "OnCrosshairOn" (Begin Function {{ref looked}}
SetUIStringAlt "{VALUE}/string" "20"
SetUIStringAlt "{WEIGHT}/string" "script weight"
End)"#));
        set_ray_target(&mut app, None, Some(COLA));
        app.update();
        assert_callback_figures(&mut app, "20", "1");
        assert!(!crate::tiles::settle_hud_for_test(app.world_mut(), eager));
        assert_hud_figures(&mut app, "20", "script weight");

        app.world_mut().remove_resource::<crate::control::ControlLocks>();
        assert!(crate::tiles::settle_hud_for_test(app.world_mut(), eager));
        assert_hud_figures(&mut app, "20", "1");
    }
}

#[test]
fn crosshair_callback_uses_raw_item_when_the_prompt_picker_prefers_a_nearer_box() {
    let mut app = item_prompt_scene();
    set_ray_target(&mut app, None, Some(COLA));
    visual(&mut app, MUG, [32.0, 0.0, 100.0]);
    hud_snapshot(&mut app, false, Some(("1", "1", true)));
    app.update();
    assert_eq!(target(&app), Some((MUG, Source::Bounds)));
    assert_eq!(query(&mut app, "SetFunctionValue (GetCrosshairRef == 0x901)"), XVal::Num(1.0));
    assert_eq!(query(&mut app, r#"SetFunctionValue (GetModLocalData "r5901.ref")"#), XVal::Ref(COLA));
    assert_callback_figures(&mut app, "20", "1");
    assert!(crate::tiles::settle_hud_for_test(app.world_mut(), false));
    assert_hud_figures(&mut app, "1", "1");
}
