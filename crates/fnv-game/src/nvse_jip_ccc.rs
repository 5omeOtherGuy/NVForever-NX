//! Clean-room implementation of JIP LN's Companions Command & Control (`CCC*`) HUD bridge
//! [hypothesis: trait indices, action codes, distance threshold, INI grammar, and portrait
//! paths inferred from public `JIP Companions Command & Control 2.60` (Nexus mod 50468)
//! archive files (`menus/prefabs/jazzisparis/cccHUD.xml`, `config/ccc_avatars.ini`, and
//! GECK scripts), unprobed in the running original game with the mod loaded; JIP LN and
//! JIP CC&C DLLs and C++ source were not consulted].

use std::collections::HashMap;

use fnv_script::vm::XVal;
use fnv_sim::FormId;

use crate::game::Game;

/// Default avatar texture path when a companion has no entry in `config/ccc_avatars.ini`
/// [hypothesis: `textures\interface\jazzisparis\ccc\avatar_<stem>.dds` and fallback
/// `avatar_male.dds` inferred from `JIP Companions Command & Control 2.60` (Nexus mod
/// 50468) asset archive; unprobed in the running original game; no DLL/source consulted].
const DEFAULT_AVATAR: &str = "jazzisparis\\ccc\\avatar_male.dds";

/// Root tile path and prefab XML path for the JIP CC&C HUD extension
/// [hypothesis: inferred from `JIP Companions Command & Control 2.60` (Nexus mod 50468)
/// `menus\prefabs\jazzisparis\cccHUD.xml`; unprobed in the running original game; no
/// DLL/source consulted].
const CCC_HUD_ROOT: &str = "HUDMainMenu\\JIPCCCHUDDisplay";
const CCC_HUD_XML: &str = "data\\menus\\prefabs\\jazzisparis\\cccHUD.xml";

/// Session state for JIP Companions Command & Control (`CCC*`) functions. Not saved.
#[derive(Debug, Default)]
pub struct CccState {
    /// Lowercase companion display name -> avatar texture stem (loaded from
    /// `config/ccc_avatars.ini` by `CCCOnLoad` or lazily on cold save load).
    pub avatars: HashMap<String, String>,
    /// Whether `config/ccc_avatars.ini` has been loaded in this session.
    pub avatars_loaded: bool,
    /// Per-companion follow state recorded by `CCCSetFollowState` (`1` follow, `0` wait)
    /// [hypothesis].
    pub follow_states: HashMap<FormId, i32>,
}

fn num(args: &[XVal], i: usize) -> Option<f64> {
    match args.get(i)? {
        XVal::Num(x) => Some(*x),
        _ => None,
    }
}

fn text(args: &[XVal], i: usize) -> Option<&str> {
    match args.get(i)? {
        XVal::Str(s) => Some(s.as_str()),
        _ => None,
    }
}

/// Parse `config/ccc_avatars.ini` (`Name=stem` lines, ignoring blank lines, `;` comments,
/// and `[section]` headers) into lowercase-name -> stem pairs [hypothesis: INI grammar
/// inferred from public `config/ccc_avatars.ini` in JIP Companions Command & Control 2.60;
/// unprobed in the running original game; no DLL/source consulted].
pub(crate) fn parse_avatars_ini(contents: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw in contents.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val.to_string());
            }
        }
    }
    map
}

/// Map a `CCCSetFloat` index (`0..=118`) to its `HUDMainMenu` tile trait path
/// [hypothesis: external mod trait index mapping inferred from public
/// `JIP Companions Command & Control 2.60` XML prefabs and GECK scripts; unprobed in
/// the running original game; no DLL/source consulted].
fn float_trait_path(g: &Game<'_>, idx: i64) -> Option<String> {
    const P: &str = "HUDMainMenu\\JIPCCCHUDDisplay\\";
    let s: &str = match idx {
        0 => return Some(format!("{P}_AltStyle")),
        1 => return Some(format!("{P}_SelectMode")),
        2 => return Some(format!("{P}_Adjust")),
        3 => return Some(format!("{P}AvatarsBar\\_TotalAvatars")),
        4 => return Some(format!("{P}AvatarsBar\\_NumHired")),
        5 => return Some(format!("{P}AvatarsBar\\_Layout")),
        6 => return Some(format!("{P}AvatarsBar\\_Size")),
        7 => return Some(format!("{P}AvatarsBar\\_Anchor")),
        8 => return Some(format!("{P}AvatarsBar\\_Selected")),
        9 => return Some(format!("{P}AvatarsBar\\visible")),
        10..=19 => return Some(format!("{P}AvatarsBar\\AvatarBox{}\\_HealthFill", idx - 10)),
        20..=29 => return Some(format!("{P}AvatarsBar\\AvatarBox{}\\_Distance", idx - 20)),
        30..=39 => return Some(format!("{P}AvatarsBar\\AvatarBox{}\\_Action", idx - 30)),
        60 => return Some(format!("{P}CommandsBar\\_Size")),
        61 => return Some(format!("{P}CommandsBar\\_Selected")),
        62 => return Some(format!("{P}CommandsBar\\_Anchor")),
        63 => return Some(format!("{P}CommandsBar\\_IsWaiting")),
        64 => return Some(format!("{P}CommandsBar\\_IsFollowingLong")),
        65 => return Some(format!("{P}CommandsBar\\_IsUsingMelee")),
        66 => return Some(format!("{P}CommandsBar\\_IsAggressive")),
        67 => return Some(format!("{P}CommandsBar\\_LabelsON")),
        68 => return Some(format!("{P}CommandsBar\\x")),
        69..=73 => return Some(format!("{P}CommandsBar\\Command{}\\_CmdType", idx - 69)),
        75 => return Some(format!("{P}SettingsMenu\\_Menu")),
        76 => return Some(format!("{P}SettingsMenu\\_Selected")),
        77 => return Some(format!("{P}SettingsMenu\\_HasHome")),
        78 => return Some(format!("{P}SettingsMenu\\SettingsMain\\Setting0\\_Value")),
        79 => return Some(format!("{P}SettingsMenu\\SettingsMain\\Setting1\\_Value")),
        80 => return Some(format!("{P}SettingsMenu\\SettingsMain\\Setting2\\_Value")),
        84 => "STRBar",
        85 => "PERBar",
        86 => "ENDBar",
        87 => "CHABar",
        88 => "INTBar",
        89 => "AGIBar",
        90 => "LUCBar",
        91 => "BarterBar",
        92 => "EnergyBar",
        93 => "ExplosivesBar",
        94 => "GunsBar",
        95 => "LockpickBar",
        96 => "MedicineBar",
        97 => "MeleeBar",
        98 => "RepairBar",
        99 => "ScienceBar",
        100 => "SneakBar",
        101 => "SpeechBar",
        102 => "SurvivalBar",
        103 => "UnarmedBar",
        104 => "HeadLimb",
        105 => "TorsoLimb",
        106 => "LHandLimb",
        107 => "RHandLimb",
        108 => "LLegLimb",
        109 => "RLegLimb",
        111 => return Some(format!("{P}Crosshair\\_Targeting")),
        114 => return Some("HUDMainMenu\\SneakMeter\\y".into()),
        115 => {
            return Some(
                if g.ui_tree.get_float("HUDMainMenu\\QuestWrap\\QuestReminder\\x").is_some() {
                    "HUDMainMenu\\QuestWrap\\QuestReminder\\x"
                } else {
                    "HUDMainMenu\\QuestReminder\\x"
                }
                .into(),
            );
        }
        116 => {
            return Some(
                if g.ui_tree.get_float("HUDMainMenu\\XPWrap\\x").is_some() {
                    "HUDMainMenu\\XPWrap\\x"
                } else {
                    "HUDMainMenu\\XPMeter\\x"
                }
                .into(),
            );
        }
        117 => {
            return Some(
                if g.ui_tree.get_float("HUDMainMenu\\InfoWrap\\Info\\y").is_some() {
                    "HUDMainMenu\\InfoWrap\\Info\\y"
                } else {
                    "HUDMainMenu\\Info\\y"
                }
                .into(),
            );
        }
        118 => {
            return Some(
                if g.ui_tree.get_float("HUDMainMenu\\EH_Wrap\\EnemyHealth\\y").is_some() {
                    "HUDMainMenu\\EH_Wrap\\EnemyHealth\\y"
                } else {
                    "HUDMainMenu\\EnemyHealth\\y"
                }
                .into(),
            );
        }
        _ => return None,
    };
    Some(format!("{P}SettingsMenu\\SettingsStats\\{s}\\_Value"))
}

/// Map a `CCCSetString` index to its `HUDMainMenu\\JIPCCCHUDDisplay` string trait path
/// [hypothesis: inferred from public `JIP Companions Command & Control 2.60` XML prefabs
/// and GECK scripts; unprobed in the running original game; no DLL/source consulted].
fn string_trait_path(idx: i64) -> Option<String> {
    const P: &str = "HUDMainMenu\\JIPCCCHUDDisplay\\";
    match idx {
        40..=49 => Some(format!("{P}AvatarsBar\\AvatarBox{}\\CompAvatar\\filename", idx - 40)),
        50..=59 => Some(format!("{P}AvatarsBar\\AvatarBox{}\\CompName\\string", idx - 50)),
        74 => Some(format!("{P}CommandsBar\\CommandLabel\\string")),
        81 => Some(format!("{P}SettingsMenu\\SettingsMain\\Remove\\string")),
        82 => Some(format!("{P}SettingsMenu\\SettingsStats\\CompLevel\\string")),
        83 => Some(format!("{P}SettingsMenu\\SettingsStats\\CompDTREnc\\string")),
        110 => Some(format!("{P}SettingsMenu\\SettingsStats\\CompLocation\\LocText\\string")),
        112 => Some(format!("{P}Crosshair\\string")),
        113 => Some(format!("{P}Help\\HelpText\\string")),
        _ => None,
    }
}

fn actor_display_name(g: &Game<'_>, actor: FormId) -> String {
    let base = crate::functions::base_of(g, actor).unwrap_or(actor);
    g.data.full_names.get(&base).cloned().or_else(|| g.data.edid_of.get(&base).cloned()).unwrap_or_default()
}

/// Resolve a companion's portrait texture path from `config/ccc_avatars.ini`
/// [hypothesis: `jazzisparis\ccc\avatar_<stem>.dds` prefix inferred from public mod
/// archive layout; unprobed in the running original game].
fn avatar_path_for(g: &Game<'_>, name: &str) -> String {
    let key = name.trim().to_ascii_lowercase();
    if let Some(stem) = g.other.ccc.avatars.get(&key) {
        format!("jazzisparis\\ccc\\avatar_{stem}.dds")
    } else {
        DEFAULT_AVATAR.to_string()
    }
}

/// Update dynamic per-slot companion HUD traits (`_HealthFill`, `_Distance`, `_Action`)
/// [hypothesis: 64-unit health bar scale, 4096-unit far-distance threshold, and action
/// codes inferred from public mod XML/scripts; unprobed in the running original game].
fn update_avatar_dynamic(g: &mut Game<'_>, actor: FormId, slot: i64) {
    if !(0..=9).contains(&slot) {
        return;
    }
    let prefix = format!("HUDMainMenu\\JIPCCCHUDDisplay\\AvatarsBar\\AvatarBox{slot}\\");
    let health_fill = if g.is_dead(actor) || !g.world.is_enabled(actor).unwrap_or(true) {
        -1.0
    } else {
        let cur = crate::functions::actor::actor_value(g, actor, crate::actor_values::HEALTH).unwrap_or(0.0);
        let max = g.base_actor_value(actor, crate::actor_values::HEALTH).unwrap_or(0.0);
        if cur <= 0.0 || max <= 0.0 {
            -1.0
        } else {
            (cur / max).clamp(0.0, 1.0) * 64.0
        }
    };
    let far = match (g.cell_of(FormId::PLAYER_REF), g.cell_of(actor)) {
        (Some(pc_cell), Some(ac_cell)) if pc_cell != ac_cell => {
            match (g.ref_pos_rot(FormId::PLAYER_REF), g.ref_pos_rot(actor)) {
                (Some((a, _)), Some((b, _))) => {
                    let dx = b[0] - a[0];
                    let dy = b[1] - a[1];
                    let dz = b[2] - a[2];
                    if dx * dx + dy * dy + dz * dz > 4096.0 * 4096.0 { 1.0 } else { 0.0 }
                }
                _ => 1.0,
            }
        }
        (Some(_), None) => 1.0,
        _ => 0.0,
    };
    let action = compute_companion_action(g, actor);
    g.ui_tree.set_float(&format!("{prefix}_HealthFill"), health_fill);
    g.ui_tree.set_float(&format!("{prefix}_Distance"), far);
    g.ui_tree.set_float(&format!("{prefix}_Action"), action);
}

/// Compute the companion's HUD action indicator code [hypothesis: faction rank and state
/// precedence (`7..=13` task, `5` combat, `2` waiting, `1` following) inferred from public
/// mod XML/scripts; unprobed in the running original game].
fn compute_companion_action(g: &Game<'_>, actor: FormId) -> f64 {
    if let Some(task_fac) = g.data.edids.get("jipccccurrenttask").copied() {
        let rank = crate::functions::actor::faction_rank(g, actor, task_fac);
        if (7..=13).contains(&rank) {
            return f64::from(rank);
        }
    }
    if g.awareness.state(actor).in_combat() {
        return 5.0;
    }
    if let Some(&state) = g.other.ccc.follow_states.get(&actor) {
        return if state == 0 { 2.0 } else { 1.0 };
    }
    if let Some(follow_fac) = g.data.edids.get("jipcccfollowstate").copied() {
        let rank = crate::functions::actor::faction_rank(g, actor, follow_fac);
        if rank == 0 {
            return 2.0;
        }
    }
    1.0
}

fn update_avatar_identity(g: &mut Game<'_>, subject: Option<FormId>, slot: i64) {
    if !(0..=9).contains(&slot) {
        return;
    }
    let prefix = format!("HUDMainMenu\\JIPCCCHUDDisplay\\AvatarsBar\\AvatarBox{slot}\\");
    match subject {
        Some(actor) => {
            let name = actor_display_name(g, actor);
            let avatar = avatar_path_for(g, &name);
            g.ui_tree.set_string(&format!("{prefix}CompAvatar\\filename"), &avatar);
            g.ui_tree.set_string(&format!("{prefix}CompName\\string"), &name);
        }
        None => {
            g.ui_tree.set_string(&format!("{prefix}CompAvatar\\filename"), DEFAULT_AVATAR);
            g.ui_tree.set_string(&format!("{prefix}CompName\\string"), "");
        }
    }
}

fn load_avatars_ini(g: &mut Game<'_>) {
    g.other.ccc.avatars_loaded = true;
    if let Some(text) = g.mod_files.read_text("config\\ccc_avatars.ini") {
        g.other.ccc.avatars = parse_avatars_ini(&text);
    }
}

/// Ensure `HUDMainMenu\JIPCCCHUDDisplay` is injected when a save is cold-loaded directly
/// into gameplay, bypassing the Main Menu startup stage that injects the prefab [design:
/// NVForever's lazy re-injection guard; runs only when a `CCC*` bridge command is called,
/// leaving unmodded vanilla sessions untouched].
fn ensure_ccc_hud_injected(g: &mut Game<'_>) {
    if !g.ui_tree.is_loaded(CCC_HUD_ROOT) {
        if let Some(src) = g.ui_files.as_deref() {
            g.ui_tree.inject_file(src, "HUDMainMenu", CCC_HUD_XML);
        }
    }
}

/// Ensure the JIP CC&C HUD prefab and avatar INI are loaded once per session [design].
fn ensure_ccc_ready(g: &mut Game<'_>) {
    ensure_ccc_hud_injected(g);
    if !g.other.ccc.avatars_loaded {
        load_avatars_ini(g);
    }
}

/// Dispatch JIP CC&C (`CCC*`) HUD and order bridge commands.
pub(crate) fn call(g: &mut Game<'_>, name: &str, subject: Option<FormId>, args: &[XVal]) -> Option<Result<XVal, String>> {
    let zero = XVal::Num(0.0);
    let v = match name {
        "ccconload" => {
            ensure_ccc_hud_injected(g);
            load_avatars_ini(g);
            zero
        }
        "cccsetfloat" => {
            ensure_ccc_ready(g);
            if let (Some(idx), Some(val)) = (num(args, 0), num(args, 1)) {
                if let Some(path) = float_trait_path(g, idx as i64) {
                    g.ui_tree.set_float(&path, val);
                }
            }
            zero
        }
        "cccsetstring" => {
            ensure_ccc_ready(g);
            if let (Some(idx), Some(s)) = (num(args, 0), text(args, 1)) {
                if let Some(path) = string_trait_path(idx as i64) {
                    g.ui_tree.set_string(&path, s);
                }
            }
            zero
        }
        "cccsettrait" => {
            ensure_ccc_ready(g);
            if let Some(idx) = num(args, 0).map(|x| x as i64) {
                let slot = num(args, 1).unwrap_or(0.0) as i64;
                match idx {
                    0 => {
                        if let Some(actor) = subject {
                            update_avatar_dynamic(g, actor, slot);
                        }
                    }
                    40 => update_avatar_identity(g, subject, slot),
                    69 => {
                        if (0..=4).contains(&slot) {
                            let cmd_type = num(args, 2).unwrap_or(0.0);
                            let path = format!("HUDMainMenu\\JIPCCCHUDDisplay\\CommandsBar\\Command{slot}\\_CmdType");
                            g.ui_tree.set_float(&path, cmd_type);
                        }
                    }
                    _ => {
                        if let Some(val) = num(args, 1) {
                            if let Some(path) = float_trait_path(g, idx) {
                                g.ui_tree.set_float(&path, val);
                            }
                        }
                    }
                }
            }
            zero
        }
        "cccsetfollowstate" => {
            if let Some(actor) = subject {
                match num(args, 0) {
                    Some(state) => {
                        g.other.ccc.follow_states.insert(actor, state as i32);
                    }
                    None => {
                        g.other.ccc.follow_states.remove(&actor);
                    }
                }
            }
            zero
        }
        "cccsavedform" => XVal::Ref(0),
        "cccsetequipped" | "cccsetnccs" | "cccsms" | "cccsayto" | "cccrunresultscripts" | "cccloadnccs" => zero,
        _ => return None,
    };
    Some(Ok(v))
}
