use super::*;

fn model(parent_name: &'static str, shape_name: &'static str, animated: bool) -> (Vec<u8>, [u32; 2]) {
    let mut nif = Nif::default();
    let root = nif.add("NiNode", Vec::new());
    let parent = nif.add("NiNode", Vec::new());
    let property = lit(&mut nif, 0);
    let data = corners(&mut nif, 1.0, true, None, LIST);
    let shapes = [
        nif.shape(shape_name, 14, &[property], data, NONE),
        nif.shape("", 14, &[property], data, NONE),
    ];
    let controller = if animated {
        let interpolator = nif.add("NiBoolInterpolator", [vec![1], NONE.to_le_bytes().to_vec()].concat());
        let mut controller = Vec::new();
        words(&mut controller, &[NONE]);
        halves(&mut controller, &[8]);
        floats(&mut controller, &[1.0, 0.0, 0.0, 1.0]);
        words(&mut controller, &[parent, interpolator]);
        nif.add("NiVisController", controller)
    } else {
        NONE
    };
    nif.blocks[root as usize].1 = nif.node("", 14, NONE, &[parent]);
    nif.blocks[parent as usize].1 = nif.node(parent_name, 14, controller, &shapes);
    (made_nif::nif(&nif.blocks, &nif.strings), shapes)
}

fn stat() -> fnv_world::BaseObject {
    fnv_world::BaseObject {
        form_id: 0x200,
        sig: *b"STAT",
        edid: None,
        model: Some(PATH.into()),
        world_model: None,
        world_alt_textures: Vec::new(),
        worn_only: false,
        flags: 0,
        bounds: None,
    }
}

fn assert_separate_shapes(game: &Game, model: &PreparedModel, blocks: [u32; 2], first_name: &str) {
    assert_eq!(model.shapes.iter().map(|s| s.block).collect::<Vec<_>>(), blocks);
    let wanted = model.shapes.iter().map(|s| s.mesh.id()).collect();
    let sources = game.sources(&wanted);
    for (shape, name) in model.shapes.iter().zip([first_name, ""]) {
        assert_eq!(shape.name.as_deref().unwrap_or_default(), name);
        assert_eq!(
            sources[&shape.mesh.id()],
            Some(MeshSource { path: PATH.into(), block: shape.block, name: name.into() }),
        );
    }
}

#[test]
fn animated_stat_keeps_shapes_below_its_visibility_controller() {
    let _turn = turn();
    let (bytes, blocks) = model("AnimatedNode", "", true);
    let mut game = Game::with_meshes("animated-stat", &[("room.nif", bytes)]);
    let base = stat();
    let loaded = game.ctx(|c| c.model(base.model.as_deref().unwrap())).unwrap();
    assert_separate_shapes(&game, &loaded, blocks, "");
    let rig = loaded.rig.as_ref().expect("the STAT's controller builds a rig");
    assert_eq!(rig.shapes.len(), 2);
    let idle = rig.idle.as_ref().expect("the visibility controller runs on its own");
    assert!(idle.free_visibility.iter().any(|(name, ..)| name == "AnimatedNode"));
    assert!(rig.shapes.iter().all(|shape| {
        let parent = rig.nodes[shape.node].parent.unwrap();
        rig.nodes[parent].name.as_deref() == Some("AnimatedNode")
    }));
}

#[test]
fn named_shape_named_ancestor_and_controller_without_track_keep_source_blocks() {
    let _turn = turn();
    for (tag, parent, shape, animated) in [
        ("named-shape", "", "SwapTarget", false),
        ("named-parent", "AttachmentTarget", "", false),
        ("controller-no-track", "", "", true),
    ] {
        let (bytes, blocks) = model(parent, shape, animated);
        let mut game = Game::with_meshes(tag, &[("room.nif", bytes)]);
        let loaded = game.deferred();
        assert!(loaded.rig.is_none());
        assert_separate_shapes(&game, &loaded, blocks, shape);
    }
}

#[test]
fn anonymous_unanimated_shapes_still_merge_on_the_worker() {
    let _turn = turn();
    let (bytes, _) = model("", "", false);
    let mut game = Game::with_meshes("mergeable", &[("room.nif", bytes)]);
    let loaded = game.deferred();
    assert_eq!(loaded.shapes.len(), 1);
    assert_eq!(loaded.triangles, 4);
    let id = loaded.shapes[0].mesh.id();
    assert_eq!(game.sources(&HashSet::from([id]))[&id], None);
}
