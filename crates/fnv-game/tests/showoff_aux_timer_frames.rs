//! ShowOff NVSE `AuxTimer` frame-counting mode (`flags & 4 == 0`) regression tests
//! (`docs/spec-notes/ext-showoff.md` §6, `AuxTimerStart` flag 4).

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::GameData;
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let npcs = record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player"))]);
    let bytes = [tes4(), top(b"NPC_", &npcs)].concat();
    let plugins = vec![Plugin::parse(&bytes, "ShowOffAuxTimerFramesTest.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let table = FunctionTable::load(&p).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let world = World::new(&f.forms, &f.refs, SimConfig::default());
    Game::new(&f.data, world, GameConfig { strict: true, ..GameConfig::default() })
}

fn q(g: &mut Game, body: &str) -> XVal {
    g.run_query(&format!("Begin Function {{ }}\n{body}\nEnd\n"), RunCtx::default())
        .unwrap_or_else(|e| panic!("{body}: {e}"))
}

fn n(g: &mut Game, expr: &str) -> f64 {
    let body = if expr.contains('\n') {
        expr.to_string()
    } else {
        format!("SetFunctionValue ({expr})")
    };
    match q(g, &body) {
        XVal::Num(x) => x,
        XVal::Ref(r) => f64::from(r),
        v => panic!("{expr}: {v:?}"),
    }
}

#[test]
fn frame_timer_counts_frames_independent_of_dt_and_fires_stop() {
    let f = fixture();
    let mut g = game(&f);

    q(
        &mut g,
        r#"ref cbStop
let cbStop := (Begin Function {string_var nm, ref owner}
  player.AuxVarSetFlt "*stop_n" ((player.AuxVarGetFlt "*stop_n") + 1)
End)
player.AuxVarSetRef "*cb_stop" cbStop
SetOnAuxTimerStopHandler 1 cbStop "*f3" player"#,
    );
    // Activate handler on the next frame before starting the 3-frame timer.
    g.tick();

    q(&mut g, r#"AuxTimerStart "*f3" 3 0"#);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*f3""#), 3.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeElapsed "*f3""#), 0.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeToCountdown "*f3""#), 3.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*stop_n""#), 0.0);

    // Tick 1 with tiny dt: still decrements by exactly 1 frame.
    g.cfg.frame_seconds = 0.001;
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*f3""#), 2.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeElapsed "*f3""#), 1.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeToCountdown "*f3""#), 3.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*stop_n""#), 0.0);

    // Tick 2 with huge dt (10s): still decrements by exactly 1 frame.
    g.cfg.frame_seconds = 10.0;
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*f3""#), 1.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeElapsed "*f3""#), 2.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeToCountdown "*f3""#), 3.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*stop_n""#), 0.0);

    // Tick 3: expires cleanly and fires stop handler.
    g.cfg.frame_seconds = 0.001;
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*f3""#), -1.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeToCountdown "*f3""#), -1.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*stop_n""#), 1.0);

    // Zero-frame timer expires on the first tick, matching seconds timers.
    q(&mut g, r#"AuxTimerStart "*f0" 0 0"#);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*f0""#), 0.0);
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*f0""#), -1.0);
}

#[test]
fn frame_timer_update_handler_receives_one_per_frame_until_expiry() {
    let f = fixture();
    let mut g = game(&f);

    q(
        &mut g,
        r#"ref cbUpd
ref cbStop
let cbUpd := (Begin Function {string_var nm, ref owner, float delta}
  player.AuxVarSetFlt "*upd_n" ((player.AuxVarGetFlt "*upd_n") + 1)
  player.AuxVarSetFlt "*upd_sum" ((player.AuxVarGetFlt "*upd_sum") + delta)
End)
let cbStop := (Begin Function {string_var nm, ref owner}
  player.AuxVarSetFlt "*stop_n" ((player.AuxVarGetFlt "*stop_n") + 1)
End)
player.AuxVarSetRef "*cb_upd" cbUpd
player.AuxVarSetRef "*cb_stop" cbStop
SetOnAuxTimerUpdateHandler 1 cbUpd "*fu" player
SetOnAuxTimerStopHandler 1 cbStop "*fu" player"#,
    );
    g.tick();

    // Flag 256 (Run OnTimerUpdate Event), bit 4 unset -> frame-counting + update events.
    g.cfg.frame_seconds = 0.25;
    q(&mut g, r#"AuxTimerStart "*fu" 3 256"#);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fu""#), 3.0);

    g.tick();
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*upd_n""#), 1.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*upd_sum""#), 1.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fu""#), 2.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*stop_n""#), 0.0);

    g.tick();
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*upd_n""#), 2.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*upd_sum""#), 2.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fu""#), 1.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*stop_n""#), 0.0);

    // 3rd tick fires update (delta 1.0) and then expires & fires stop handler.
    g.tick();
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*upd_n""#), 3.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*upd_sum""#), 3.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*stop_n""#), 1.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fu""#), -1.0);

    // Subsequent ticks do not fire update or stop again.
    g.tick();
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*upd_n""#), 3.0);
    assert_eq!(n(&mut g, r#"player.AuxVarGetFlt "*stop_n""#), 1.0);
}

#[test]
fn frame_timer_pause_freezes_frames_and_resumes_cleanly() {
    let f = fixture();
    let mut g = game(&f);

    q(&mut g, r#"AuxTimerStart "*fp" 4 256"#);
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fp""#), 3.0);

    // Pause returns previous paused state (0), then stays at 3.0 frames across arbitrary ticks.
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*fp" 1"#), 0.0);
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*fp""#), 1.0);
    g.cfg.frame_seconds = 5.0;
    for _ in 0..5 {
        g.tick();
    }
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fp""#), 3.0);

    // Resume returns previous paused state (1), then ticks down remaining 3 frames.
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*fp" 0"#), 1.0);
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*fp""#), 0.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fp""#), 3.0);

    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fp""#), 2.0);
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fp""#), 1.0);
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fp""#), -1.0);
}

#[test]
fn seconds_timer_remains_time_based_and_restarting_switches_mode_cleanly() {
    let f = fixture();
    let mut g = game(&f);

    q(
        &mut g,
        r#"ref cbUpd
let cbUpd := (Begin Function {string_var nm, ref owner, float delta}
  player.AuxVarSetFlt "*s_upd" ((player.AuxVarGetFlt "*s_upd") + delta)
End)
player.AuxVarSetRef "*cb_s_upd" cbUpd
SetOnAuxTimerUpdateHandler 1 cbUpd "*mode" player"#,
    );
    g.tick();

    // Default flags (7) and flags = 4 | 256 (260) count game seconds controlled by dt.
    g.cfg.frame_seconds = 0.25;
    q(&mut g, r#"AuxTimerStart "*mode" 0.6 260"#);
    // Updates run before the frame's time advances, so tick 1 reports the previous frame's dt
    // (the default 1/60 s); tick 2 then reports 0.25.
    g.tick();
    assert!((n(&mut g, r#"player.AuxVarGetFlt "*s_upd""#) - 1.0 / 60.0).abs() < 1e-9);
    assert!((n(&mut g, r#"AuxTimerTimeLeft "*mode""#) - 0.35).abs() < 1e-9);
    g.tick(); // time becomes 0.50; update saw dt = 0.25
    assert!((n(&mut g, r#"player.AuxVarGetFlt "*s_upd""#) - (1.0 / 60.0 + 0.25)).abs() < 1e-9);
    assert!((n(&mut g, r#"AuxTimerTimeLeft "*mode""#) - 0.10).abs() < 1e-9);

    // Pause in seconds mode, then restart same key in frames mode (flags = 0): must clear paused & switch to frames.
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*mode" 1"#), 0.0);
    q(&mut g, r#"AuxTimerStart "*mode" 2 0"#);
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*mode""#), 0.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*mode""#), 2.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeToCountdown "*mode""#), 2.0);

    g.cfg.frame_seconds = 10.0;
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*mode""#), 1.0);

    // Restart back from frames mode (flags = 0) to default seconds mode (flags = 7): 0.5s survives 1 tick at dt = 0.1s.
    g.cfg.frame_seconds = 0.1;
    q(&mut g, r#"AuxTimerStart "*mode" 0.5"#);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*mode""#), 0.5);
    g.tick();
    assert!((n(&mut g, r#"AuxTimerTimeLeft "*mode""#) - 0.4).abs() < 1e-9);
}

#[test]
fn frame_timer_elapsed_survives_pause_and_resume_idempotently() {
    let f = fixture();
    let mut g = game(&f);

    q(&mut g, r#"AuxTimerStart "*fe" 4 0"#);
    g.tick();
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fe""#), 3.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeElapsed "*fe""#), 1.0);

    // Repeated pause 1 / 1: the first returns 0, the second 1, and nothing double-freezes.
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*fe" 1"#), 0.0);
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*fe" 1"#), 1.0);
    for _ in 0..3 {
        g.tick();
    }
    // Paused: left and the pre-pause elapsed are both retained.
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fe""#), 3.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeElapsed "*fe""#), 1.0);

    // Repeated resume 0 / 0: no time jump.
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*fe" 0"#), 1.0);
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*fe" 0"#), 0.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeLeft "*fe""#), 3.0);
    assert_eq!(n(&mut g, r#"AuxTimerTimeElapsed "*fe""#), 1.0);

    g.tick();
    let left = n(&mut g, r#"AuxTimerTimeLeft "*fe""#);
    let elapsed = n(&mut g, r#"AuxTimerTimeElapsed "*fe""#);
    assert_eq!((left, elapsed), (2.0, 2.0));
    assert_eq!(left + elapsed, n(&mut g, r#"AuxTimerTimeToCountdown "*fe""#));
    assert_eq!(left + elapsed, 4.0);
}

#[test]
fn seconds_timer_elapsed_survives_pause_and_resume_idempotently() {
    let f = fixture();
    let mut g = game(&f);
    g.cfg.frame_seconds = 0.25;

    q(&mut g, r#"AuxTimerStart "*se" 1 4"#);
    g.tick();
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(close(n(&mut g, r#"AuxTimerTimeLeft "*se""#), 0.75));
    assert!(close(n(&mut g, r#"AuxTimerTimeElapsed "*se""#), 0.25));

    assert_eq!(n(&mut g, r#"AuxTimerPaused "*se" 1"#), 0.0);
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*se" 1"#), 1.0);
    g.tick();
    g.tick();
    assert!(close(n(&mut g, r#"AuxTimerTimeLeft "*se""#), 0.75));
    assert!(close(n(&mut g, r#"AuxTimerTimeElapsed "*se""#), 0.25));

    assert_eq!(n(&mut g, r#"AuxTimerPaused "*se" 0"#), 1.0);
    assert_eq!(n(&mut g, r#"AuxTimerPaused "*se" 0"#), 0.0);
    assert!(close(n(&mut g, r#"AuxTimerTimeLeft "*se""#), 0.75));
    assert!(close(n(&mut g, r#"AuxTimerTimeElapsed "*se""#), 0.25));

    g.tick();
    let left = n(&mut g, r#"AuxTimerTimeLeft "*se""#);
    let elapsed = n(&mut g, r#"AuxTimerTimeElapsed "*se""#);
    assert!(close(left, 0.5) && close(elapsed, 0.5));
    assert!(close(left + elapsed, 1.0));
}

#[test]
fn nan_countdown_expires_and_negative_countdown_never_reports_negative_elapsed() {
    let f = fixture();
    let mut g = game(&f);

    // [design] a NaN countdown is taken as 0, so neither mode makes an immortal timer.
    for (name, flags) in [("*nanf", 0), ("*nans", 4)] {
        q(&mut g, &format!("AuxTimerStart \"{name}\" (sqrt -1) {flags}"));
        assert_eq!(n(&mut g, &format!("AuxTimerTimeLeft \"{name}\"")), 0.0, "{name}");
        assert_eq!(n(&mut g, &format!("AuxTimerTimeElapsed \"{name}\"")), 0.0, "{name}");
        g.tick();
        assert_eq!(n(&mut g, &format!("AuxTimerTimeLeft \"{name}\"")), -1.0, "{name} must expire");
    }

    // A negative countdown reads left 0 and never a negative elapsed time.
    for (name, flags) in [("*negf", 0), ("*negs", 4)] {
        q(&mut g, &format!("AuxTimerStart \"{name}\" -5 {flags}"));
        assert!(n(&mut g, &format!("AuxTimerTimeElapsed \"{name}\"")) >= 0.0, "{name}");
        g.tick();
        assert_eq!(n(&mut g, &format!("AuxTimerTimeLeft \"{name}\"")), -1.0, "{name}");
    }
}