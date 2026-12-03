use super::*;
use bevy::{
    camera::NormalizedRenderTarget,
    picking::{
        backend::HitData,
        events::Pointer,
        pointer::{Location, PointerButton, PointerId},
    },
};
use fnv_ui::{MemSource, Ui};
use std::time::Duration;

fn bounds(node: &Node) -> Rect {
    let (Val::Vh(left), Val::Vh(top), Val::Vh(width), Val::Vh(height)) =
        (node.left, node.top, node.width, node.height)
    else {
        panic!("screen shell uses canvas-relative units");
    };
    // The shell uses original interface units, 960 per canvas height.
    Rect::new(
        left * 9.6,
        top * 9.6,
        (left + width) * 9.6,
        (top + height) * 9.6,
    )
}

fn check_screen_page(page: Page, tiled: Option<Ui>, header_figures: Option<Rect>) {
    let mut app = App::new();
    let camera = app.world_mut().spawn_empty().id();
    let mut pip = PipBoy {
        frame: super::super::frame_for(true, true),
        page,
        ..default()
    };
    pip.raise();

    if let Some(ui) = tiled {
        let mut stats = crate::tiles::stats_menu::StatsTiles::default();
        if let Some(root) = ui.menu("StatsMenu") {
            stats.ready = Some(root);
        }
        let mut items = crate::tiles::inventory_menu::InventoryTiles::default();
        if let Some(root) = ui.menu("InventoryMenu") {
            items.ready = Some(root);
        }
        assert!(stats.ready.is_some() || items.ready.is_some());
        app.insert_resource(stats).insert_resource(items);
    }
    app.insert_resource(pip)
        .insert_resource(PipBoyScreen {
            image: Handle::default(),
            camera,
            on_model: false,
            pointer: None,
            scale: 1.0,
        })
        .init_resource::<Kit>()
        .init_resource::<Assets<Image>>()
        .init_resource::<crate::pad::PadGlyphs>()
        .add_message::<PipBoyInput>()
        .add_message::<super::super::sounds::TabHovered>()
        .add_systems(Update, draw);
    app.update();

    let world = app.world_mut();
    let mut targets = world
        .query::<(Entity, &Node, &Clickable, &Pickable)>()
        .iter(world)
        .filter_map(|(entity, node, clickable, pickable)| {
            let PipBoyInput::Page(page) = clickable.0 else {
                return None;
            };
            assert!(pickable.is_hoverable && pickable.should_block_lower);
            Some((page, entity, bounds(node)))
        })
        .collect::<Vec<_>>();
    targets.sort_by_key(|(page, _, _)| page.index());
    assert_eq!(
        targets.iter().map(|(page, _, _)| *page).collect::<Vec<_>>(),
        Page::ALL
    );
    assert!((targets[0].2.min.x - (MAIN.min.x + TITLE_X - TAB_HORBUF / 2.0)).abs() < 1e-3);
    assert!(targets[2].2.max.x < MAIN.min.x + MAIN.width() * 0.75);
    for pair in targets.windows(2) {
        assert!(pair[1].2.min.x - pair[0].2.max.x >= HEADER_GAP - 1e-3);
    }

    for (destination, entity, rect) in targets {
        assert!(
            rect.min.y >= 0.0 && rect.max.y <= MAIN.min.y - TAB_VERBUF + 1e-3,
            "{rect:?}"
        );
        assert!(rect.width() > 0.0 && rect.height() > 0.0);
        if let Some(figures) = header_figures {
            let intersection = rect.intersect(figures);
            assert!(
                intersection.width() == 0.0 || intersection.height() == 0.0,
                "{rect:?} overlaps {figures:?}"
            );
        }

        world.trigger(PointerClick {
            entity,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: NormalizedRenderTarget::None {
                        width: CANVAS.x as u32,
                        height: CANVAS.y as u32,
                    },
                    position: rect.center() * (CANVAS.y / 960.0),
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(camera, 0.0, None, None),
            duration: Duration::ZERO,
            count: 1,
        });
        let clicks = world
            .resource_mut::<Messages<PipBoyInput>>()
            .drain()
            .collect::<Vec<_>>();
        assert!(
            matches!(clicks.as_slice(), [PipBoyInput::Page(clicked)] if *clicked == destination)
        );
    }
}

#[test]
fn stock_screen_header_keeps_all_three_page_hitboxes_clear_and_clickable() {
    let heading = Rect::new(MAIN.min.x, MAIN.min.y, MAIN.max.x, MAIN.min.y + 32.0);
    for page in Page::ALL {
        check_screen_page(page, None, Some(heading));
    }
}

#[test]
fn screen_header_clears_vanilla_ui_plus_stats_and_items_figures() {
    // Synthetic bounds approximating the 1280 x 720 NVForever capture in canvas units.
    // Both sets of figures extend just above the heading and across the Items button.
    for (page, name, left) in [
        (Page::Stats, "StatsMenu", 302.0),
        (Page::Items, "InventoryMenu", 315.0),
    ] {
        let xml = format!(
            "<menu name='{name}'><text name='Figures'><x>{left}</x><y>46</y><width>580</width><height>26</height></text></menu>"
        );
        let source = MemSource::default().with("fixture.xml", &xml);
        let mut ui = Ui::new();
        ui.load_menu(&source, "fixture.xml").unwrap();
        ui.update();
        let trait_value = |name_of_trait| {
            ui.get_float(&format!("{name}/Figures/{name_of_trait}"))
                .unwrap() as f32
        };
        let (x, y) = (trait_value("x"), trait_value("y"));
        let figures = Rect::new(x, y, x + trait_value("width"), y + trait_value("height"));
        check_screen_page(page, Some(ui), Some(figures));
    }
}
