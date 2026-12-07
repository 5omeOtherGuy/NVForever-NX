//! Integration tests for SoundExtender dynamic plugin detection
//! (`IsPluginInstalled "SoundExtender"` / `GetPluginVersion "SoundExtender"`).
//! Own process and lock: `mod_files` roots are process-wide.
mod common;
use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::{
    game::{Game, GameConfig, RunCtx},
    mod_files::{self, Roots},
    sound_extender::PLUGIN_VERSION,
    GameData,
};
use fnv_script::{vm::XVal, FunctionTable};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

static LOCK: Mutex<()> = Mutex::new(());

struct TempDataRoot {
    _lock: MutexGuard<'static, ()>,
    root: PathBuf,
    previous: Option<Roots>,
}

impl TempDataRoot {
    fn new(tag: &str) -> Self {
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!(
            "nvf-se-gate-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        let mut out = Self { _lock: lock, root, previous: None };
        mod_files::update_roots(|r| {
            out.previous = Some(std::mem::replace(
                r,
                Roots { read: vec![data], ..Default::default() },
            ));
        });
        out
    }

    fn data_dir(&self) -> PathBuf {
        self.root.join("Data")
    }
}

impl Drop for TempDataRoot {
    fn drop(&mut self) {
        if let Some(old) = self.previous.take() {
            mod_files::set_roots(old);
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

const RECORD_FLAG_DELETED: u32 = 0x0000_0020;

fn build_fixture(base_flags: u32, extra_souns: &[(u32, u32, &str)]) -> Fixture {
    let mut souns = Vec::new();
    souns.extend(record(b"SOUN", base_flags, 0x0000_0801, &[sub(b"EDID", z("SynthBase2D"))]));
    for &(id, flags, edid) in extra_souns {
        souns.extend(record(b"SOUN", flags, id, &[sub(b"EDID", z(edid))]));
    }
    let bytes = [
        tes4(),
        top(b"SOUN", &souns),
        top(b"NPC_", &record(b"NPC_", 0, 7, &[sub(b"EDID", z("Player"))])),
    ]
    .concat();
    let plugins = vec![Plugin::parse(&bytes, "SynthBase.esm".into()).unwrap()];
    let order = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/script/functions.json");
    let catalogue = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let forms = FormStore::build(&order, &schema);
    let refs = RefTable::build(&order, &schema);
    let data = GameData::build(&order, &schema, FunctionTable::load(&path).unwrap(), &catalogue, &refs);
    Fixture { data, forms, refs }
}

fn run_expr(g: &mut Game<'_>, expr: &str) -> XVal {
    g.run_query(
        &format!("begin Function {{}}\nSetFunctionValue ({expr})\nend"),
        RunCtx { self_ref: Some(FormId::PLAYER_REF), ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("{expr}: {e}"))
}

#[test]
fn sound_extender_plugin_version_gates_on_configs_or_interior_pairs_and_leaves_vanilla_absent() {
    let root = TempDataRoot::new("gate");
    let vanilla = build_fixture(0, &[]);
    let mut g_vanilla = Game::new(
        &vanilla.data,
        World::new(&vanilla.forms, &vanilla.refs, SimConfig::default()),
        GameConfig { strict: true, ..Default::default() },
    );

    // 1) Vanilla Data + vanilla SOUNs -> SoundExtender is absent (0 / -1).
    assert!(!g_vanilla.sound_extender_installed());
    assert_eq!(run_expr(&mut g_vanilla, "IsPluginInstalled \"SoundExtender\""), XVal::Num(0.0));
    assert_eq!(run_expr(&mut g_vanilla, "GetPluginVersion \"SoundExtender\""), XVal::Num(-1.0));

    // 2) Only unrelated files / Vortex marker in Data\NVSE\Plugins\SoundExtender\ -> still absent.
    let se_dir = root.data_dir().join("NVSE").join("Plugins").join("SoundExtender");
    std::fs::create_dir_all(&se_dir).unwrap();
    std::fs::write(se_dir.join("__folder_managed_by_vortex"), "").unwrap();
    std::fs::write(se_dir.join("readme.md"), "not a config").unwrap();
    assert!(!g_vanilla.sound_extender_installed());
    assert_eq!(run_expr(&mut g_vanilla, "IsPluginInstalled \"SoundExtender\""), XVal::Num(0.0));
    assert_eq!(run_expr(&mut g_vanilla, "GetPluginVersion \"SoundExtender\""), XVal::Num(-1.0));

    // 3) Deployed SoundExtender *.txt config -> reported installed at PLUGIN_VERSION (100.0), case-insensitive.
    std::fs::write(
        se_dir.join("Custom.txt"),
        r#"[{"mod":"SynthBase.esm","form":"801","sound":"SynthBase2D"}]"#,
    )
    .unwrap();
    assert!(g_vanilla.sound_extender_installed());
    assert_eq!(run_expr(&mut g_vanilla, "IsPluginInstalled \"SoundExtender\""), XVal::Num(1.0));
    assert_eq!(
        run_expr(&mut g_vanilla, "GetPluginVersion \"SoundExtender\""),
        XVal::Num(PLUGIN_VERSION)
    );
    assert_eq!(
        run_expr(&mut g_vanilla, "GetPluginVersion \"soundextender\""),
        XVal::Num(PLUGIN_VERSION)
    );

    // 4) Empty Data folder + active <base>INTERIOR SOUN pair -> reported installed at PLUGIN_VERSION (100.0).
    drop(root);
    let _empty_root = TempDataRoot::new("interior");
    let modded = build_fixture(0, &[(0x0000_0802, 0, "SynthBase2DINTERIOR")]);
    let mut g_interior = Game::new(
        &modded.data,
        World::new(&modded.forms, &modded.refs, SimConfig::default()),
        GameConfig { strict: true, ..Default::default() },
    );
    assert!(g_interior.sound_extender_installed());
    assert_eq!(run_expr(&mut g_interior, "IsPluginInstalled \"SoundExtender\""), XVal::Num(1.0));
    assert_eq!(
        run_expr(&mut g_interior, "GetPluginVersion \"SoundExtender\""),
        XVal::Num(PLUGIN_VERSION)
    );

    // 5) Deleted *INTERIOR SOUN or deleted base SOUN must NOT activate SoundExtender detection.
    let deleted_interior = build_fixture(0, &[(0x0000_0802, RECORD_FLAG_DELETED, "SynthBase2DINTERIOR")]);
    let mut g_del_int = Game::new(
        &deleted_interior.data,
        World::new(&deleted_interior.forms, &deleted_interior.refs, SimConfig::default()),
        GameConfig { strict: true, ..Default::default() },
    );
    assert!(!g_del_int.sound_extender_installed());
    assert_eq!(run_expr(&mut g_del_int, "IsPluginInstalled \"SoundExtender\""), XVal::Num(0.0));
    assert_eq!(run_expr(&mut g_del_int, "GetPluginVersion \"SoundExtender\""), XVal::Num(-1.0));

    let deleted_base = build_fixture(RECORD_FLAG_DELETED, &[(0x0000_0802, 0, "SynthBase2DINTERIOR")]);
    let mut g_del_base = Game::new(
        &deleted_base.data,
        World::new(&deleted_base.forms, &deleted_base.refs, SimConfig::default()),
        GameConfig { strict: true, ..Default::default() },
    );
    assert!(!g_del_base.sound_extender_installed());
    assert_eq!(run_expr(&mut g_del_base, "IsPluginInstalled \"SoundExtender\""), XVal::Num(0.0));
    assert_eq!(run_expr(&mut g_del_base, "GetPluginVersion \"SoundExtender\""), XVal::Num(-1.0));
}
