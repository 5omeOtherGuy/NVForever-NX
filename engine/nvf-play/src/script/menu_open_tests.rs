use super::*;
use fnv_game::game::RunCtx;
use fnv_script::vm::XVal;
use fnv_ui::MemSource;

#[test]
fn container_open_callbacks_see_the_loaded_tile_tree_on_every_open() {
    let mut script = ScriptState::over_no_plugins();
    let game = &mut script.rt.as_mut().unwrap().game;
    let path = "menus/container.xml";
    let files = fnv_ui::MemSource::default().with(path, r#"<menu name="ContainerMenu">
        <class>&ContainerMenu;</class><_CallbackValue>0</_CallbackValue>
        <rect name="Title"><user0>17</user0></rect>
    </menu>"#);
    fnv_game::ui_loading::load(game, Box::new(files), [path.to_owned()]);
    game.run_query(r#"
        Begin Function {}
            SetOnMenuOpenEventHandler (Begin Function {int menu}
                if IsComponentLoaded "ContainerMenu/Title"
                    SetUIFloatAlt "ContainerMenu/_CallbackValue" (GetUIFloat "ContainerMenu/Title/user0")
                endif
            End) 1 1008
        End
    "#, RunCtx::default()).unwrap();

    let mode = Mode::Container(FormId(0x100));
    for _ in 0..2 {
        assert!(script.rt.as_ref().unwrap().game.ui_tree.menu("ContainerMenu").is_none());
        engine_menu_opened(Some(&mut script), mode);
        assert_eq!(script.rt.as_ref().unwrap().game.ui_tree.get_float("ContainerMenu/_CallbackValue"), Some(17.0));
        engine_menu_closed(Some(&mut script), mode);
        fnv_game::ui_loading::sync(&mut script.rt.as_mut().unwrap().game, false, false);
    }
}

#[test]
fn container_and_barter_open_callbacks_can_read_their_tiles() {
    for (mode, menu) in [
        (Mode::Container(FormId(42)), "ContainerMenu"),
        (Mode::Barter(FormId(42)), "BarterMenu"),
    ] {
        let mut state = ScriptState::over_no_plugins();
        let game = &mut state.rt.as_mut().unwrap().game;
        let files = MemSource::default()
            .with("menus/hud.xml", r#"<menu name="HUDMainMenu"><class>&HUDMainMenu;</class><_Seen>0</_Seen></menu>"#)
            .with("menus/message.xml", r#"<menu name="MessageMenu"><class>&MessageMenu;</class></menu>"#)
            .with("menus/opening.xml", &format!(
                r#"<menu name="{menu}"><class>&{menu};</class><rect name="Probe"><width><copy>42</copy></width></rect></menu>"#
            ));
        let paths = ["menus/hud.xml", "menus/message.xml", "menus/opening.xml"].map(str::to_owned);
        fnv_game::ui_loading::load(game, Box::new(files), paths);
        game.menu = Some(menus::MESSAGE);
        fnv_game::ui_loading::sync(game, false, false);
        assert!(game.ui_tree.menu(menu).is_none());
        assert!(game.ui_tree.menu("MessageMenu").is_some());

        let code = menu_code(mode);
        let handler = format!(r#"Begin Function {{}}
SetFunctionValue (SetOnMenuOpenEventHandler (Begin Function {{int id}}
SetUIFloat "HUDMainMenu/_Seen" (GetUIFloat "{menu}/Probe/width")
End) 1 {code})
End"#);
        assert_eq!(game.run_query(&handler, Default::default()).unwrap(), XVal::Num(1.0));

        engine_menu_opened(Some(&mut state), mode);

        let game = &mut state.rt.as_mut().unwrap().game;
        assert_eq!(game.ui_tree.get_float("HUDMainMenu/_Seen"), Some(42.0), "{menu}");
        assert!(game.ui_tree.menu("MessageMenu").is_some());
        fnv_game::ui_loading::sync(game, false, false);
        assert!(game.ui_tree.menu("MessageMenu").is_none());
    }
}
