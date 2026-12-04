use super::*;
use crate::PlayerCamera;
use crate::aim_zoom::{AimZoom, Scope, Scope3d, ZOOM_SECONDS, zoom};
use crate::touch_action_presentation::{
    AdaptiveTouchActions, AimPresentation, TouchActionPresentationPlugin,
};
use bevy::ecs::system::RunSystemOnce;
use fnv_esm::raw::{Subrecord, write_subrecords};
use fnv_game::game::RunCtx;
use fnv_script::vm::XVal;
use std::time::Duration;

const UNSCOPED: FormId = FormId(0x800);
const SCOPED: FormId = FormId(0x801);
const NO_MODEL: FormId = FormId(0x802);
const MOD_SCOPE: FormId = FormId(0x803);
const NO_FOV: FormId = FormId(0x804);
const MODEL: &str = "interface/hud/synthetic_scope.nif";

fn sub(sig: [u8; 4], data: Vec<u8>) -> Subrecord {
    Subrecord {
        sig,
        data,
        extended: false,
    }
}

fn record(sig: [u8; 4], id: FormId, subs: &[Subrecord]) -> Vec<u8> {
    let body = write_subrecords(subs);
    [
        &sig[..],
        &(body.len() as u32).to_le_bytes(),
        &[0; 4],
        &id.0.to_le_bytes(),
        &[0; 4],
        &15u16.to_le_bytes(),
        &[0; 2],
        &body,
    ]
    .concat()
}

fn fixture() -> App {
    let header = record(*b"TES4", FormId(0), &[sub(*b"HEDR", vec![0; 12])]);
    let player = record(
        *b"NPC_",
        FormId::PLAYER_BASE,
        &[
            sub(*b"EDID", b"Player\0".to_vec()),
            sub(
                *b"DATA",
                [100i32.to_le_bytes().as_slice(), &[5; 7]].concat(),
            ),
        ],
    );
    let weapons = [
        (UNSCOPED, "UnscopedGun", 2, 40.0f32),
        (SCOPED, "ScopedGun", 4, 25.0),
        (NO_MODEL, "NoModelGun", 0, 30.0),
        (MOD_SCOPE, "ModScopeGun", 0, 45.0),
        (NO_FOV, "NoFovGun", 0, 0.0),
    ]
    .into_iter()
    .flat_map(|(id, name, flags, sight)| {
        // WeaponDNAM schema: rifle type, flags1, Sight FOV, flags2, mod effect and value.
        let mut dnam = vec![0; 204];
        dnam[..4].copy_from_slice(&5u32.to_le_bytes());
        dnam[12] = flags;
        dnam[28..32].copy_from_slice(&sight.to_le_bytes());
        if id == MOD_SCOPE {
            dnam[56..60].copy_from_slice(&(1u32 << 13).to_le_bytes());
            dnam[140..144].copy_from_slice(&14u32.to_le_bytes());
            dnam[152..156].copy_from_slice(&15f32.to_le_bytes());
        }
        let mut subs = vec![
            sub(*b"EDID", [name.as_bytes(), &[0]].concat()),
            sub(
                *b"DATA",
                [&[0; 4], 100i32.to_le_bytes().as_slice(), &[0; 7]].concat(),
            ),
            sub(*b"DNAM", dnam),
        ];
        if id != NO_MODEL {
            subs.push(sub(*b"MOD3", [MODEL.as_bytes(), &[0]].concat()));
        }
        record(*b"WEAP", id, &subs)
    })
    .collect::<Vec<_>>();
    let plugin = fnv_esm::Plugin::parse(
        &[header, player, weapons].concat(),
        "ScopeFixture.esm".into(),
    )
    .unwrap();
    let lo = fnv_esm::LoadOrder::new(std::slice::from_ref(&plugin)).unwrap();
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fnv"),
    )
    .unwrap();
    let combat = Combat::from_forms(CombatForms::build(&lo, &schema));
    let script = ScriptState::over_plugins(&[plugin]);
    let (forms, refs) = {
        let world = &script.rt.as_ref().unwrap().game.world;
        (world.forms, world.placed)
    };

    let mut app = App::new();
    app.insert_resource(combat)
        .insert_resource(script)
        .insert_resource(SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, Default::default()),
        })
        .insert_resource(State::new(PlayState::Playing))
        .insert_resource(PlayerControl {
            aiming: true,
            weapon_out: true,
            ..default()
        })
        .insert_resource(WeaponAnim {
            ready: true,
            ..default()
        })
        .init_resource::<Time<Real>>()
        .init_resource::<AimZoom>()
        .init_resource::<Scope>()
        .init_resource::<Scope3d>();
    app.world_mut()
        .spawn((PlayerCamera, Projection::Perspective(default())));
    app
}

fn equip(app: &mut App, weapon: FormId) {
    let world = &mut app.world_mut().resource_mut::<SimState>().world;
    world.add_item(FormId::PLAYER_REF, weapon, 1).unwrap();
    world.equip(FormId::PLAYER_REF, weapon).unwrap();
    app.world_mut().run_system_once(equip_sync).unwrap();
    assert_eq!(
        app.world().resource::<Combat>().player_weapon(),
        Some(weapon)
    );
}

fn query(app: &mut App, body: &str) -> XVal {
    let script = &mut *app.world_mut().resource_mut::<ScriptState>();
    script
        .rt
        .as_mut()
        .unwrap()
        .game
        .run_query(
            &format!("Begin Function {{}}\n{body}\nEnd"),
            RunCtx::default(),
        )
        .unwrap()
}

fn check(app: &mut App, weapon: FormId, scoped: bool) {
    let world = app.world_mut();
    world
        .resource_mut::<Time<Real>>()
        .advance_by(Duration::from_secs_f32(ZOOM_SECONDS));
    world.run_system_once(zoom).unwrap();
    let game = &world.resource::<ScriptState>().rt.as_ref().unwrap().game;
    let combat = world.resource::<Combat>();
    assert_eq!(combat.player_weapon(), Some(weapon));
    assert_eq!(combat.player_weapon_scoped(Some(game)), scoped);
    let scope = world.resource::<Scope>();
    assert_eq!(scope.on, scoped);
    assert_eq!(scope.model.as_deref(), scoped.then_some(MODEL));
    assert_eq!(scope.weapon, scoped.then_some(weapon));
    assert!(!scope.lens_3d);
}

#[test]
fn flags1_and_showoff_change_both_ads_consumers_without_equipping_again() {
    let mut app = fixture();
    equip(&mut app, UNSCOPED);
    check(&mut app, UNSCOPED, false);
    query(&mut app, "SetWeaponFlags1 4 UnscopedGun");
    check(&mut app, UNSCOPED, true);
    assert!(
        app.world()
            .resource::<Combat>()
            .player_stats(UNSCOPED)
            .unwrap()
            .automatic
    );
    query(&mut app, "SetWeaponFlag 2 0 UnscopedGun");
    check(&mut app, UNSCOPED, false);

    equip(&mut app, SCOPED);
    check(&mut app, SCOPED, true);
    query(&mut app, "SetWeaponFlag 2 0 ScopedGun");
    check(&mut app, SCOPED, false);
    query(&mut app, "SetWeaponFlag 2 1 UnscopedGun");
    check(&mut app, SCOPED, false);
    equip(&mut app, UNSCOPED);
    check(&mut app, UNSCOPED, true);
}

#[test]
fn live_scope_bit_still_requires_mod3_positive_fov_and_the_zoom_mod() {
    let mut app = fixture();
    for (weapon, name) in [
        (NO_MODEL, "NoModelGun"),
        (NO_FOV, "NoFovGun"),
        (MOD_SCOPE, "ModScopeGun"),
    ] {
        equip(&mut app, weapon);
        query(&mut app, &format!("SetWeaponFlag 2 1 {name}"));
        check(&mut app, weapon, false);
    }
    // An equipped non-zoom slot does not satisfy Scope from Mod.
    for (mods, scoped) in [(2, false), (1, true)] {
        let mut sim = app.world_mut().resource_mut::<SimState>();
        sim.world
            .inventory_mut(FormId::PLAYER_REF)
            .unwrap()
            .map_equipped(MOD_SCOPE, |extra| fnv_sim::inventory::Extra {
                mods,
                ..extra
            });
        app.world_mut().run_system_once(equip_sync).unwrap();
        check(&mut app, MOD_SCOPE, scoped);
    }
}

#[test]
fn touch_scope_caption_follows_live_has_scope_edits() {
    let mut app = fixture();
    app.add_plugins(TouchActionPresentationPlugin);
    equip(&mut app, SCOPED);

    for (command, expected) in [
        (None, "Scope"),
        (Some("SetWeaponFlags1 0 ScopedGun"), "Aim"),
        (Some("SetWeaponFlag 2 1 ScopedGun"), "Scope"),
    ] {
        if let Some(command) = command {
            query(&mut app, command);
        }
        app.update();
        let world = app.world();
        let adaptive = world.resource::<AdaptiveTouchActions>().0;
        assert_eq!(
            world.resource::<AimPresentation>().0.label(adaptive),
            expected
        );
        assert_eq!(world.resource::<Combat>().player_weapon(), Some(SCOPED));
    }
}
