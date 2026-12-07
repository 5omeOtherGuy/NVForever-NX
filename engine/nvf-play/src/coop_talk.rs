//! Co-op: who is in a conversation with a player, and what may hurt them meanwhile
//! [design: players only, and a setting].
//!
//! - Each game tells the others the actor its player is talking to (a table action,
//!   [`game::TALK`], table 0: the actor's reference, 0 when the talk is over), again
//!   every [`AGAIN`] seconds while it lasts; what is not heard for [`STALE`] seconds is
//!   forgotten (a player that left).
//! - Every game gives its scripts' game the whole set each frame
//!   (`fnv_game::Game::coop_talking`): its own player's and the others'. The actors in it
//!   hold their place (nvforever `residents`), and only the players' hits hurt them
//!   (`fnv_game::combat::talk_guard`): not another NPC's, a creature's, a trap's or an
//!   explosion nobody owns. Hostiles still pick them as targets; the damage is what is
//!   ignored [design: the simplest rule].
//! - **The setting** `kill-in-conversation` (the pause menu's Lobby page, "Players can kill NPCs in
//!   conversation", on by default, kept in NVForever.ini): off, nobody's hit hurts an
//!   actor in a conversation. The host's game decides every hit on the world's actors
//!   (a guest's hits go to it), so the host's value is the session's.
//!
//! - **One conversation per NPC** [design: if a player is talking to
//!   an NPC, someone else has to wait to talk to them too]. An actor another player
//!   talks to offers no conversation here: E shows "Wait for <that player>" and does
//!   nothing else, nothing is kept for later (`crate::activate`,
//!   `fnv_game::Game::in_another_players_talk`). Every pair: the host relays each
//!   guest's telling to the other guests (`nvf_coop::action`), so a guest waits for a guest
//!   as for the host, and the host for a guest.
//! - **The wait ends with the talk.** Another player waits for it, so a talk this game
//!   has ends here when its player is down, a loading screen comes, a fight finds its player or its actor, or the
//!   two are [`WALKED_AWAY`] farther apart than when the talk began ([`talk_ends`]); its
//!   end is told at once (0), as a goodbye's is. The start counts because a script's
//!   actor may open a talk from afar: the Strip's Securitron messenger starts Victor's
//!   welcome about 1200 units from the player [observed: buckallobill, in game, NVForever
//!   co-op], and its Goodbye lines put its own face back, so ending the talk at once left
//!   Victor's face on the robot [observed: buckallobill, in game, NVForever co-op]. A player
//!   that left the session is forgotten at once, not after [`STALE`].
//!
//! Outside a session nothing is sent and the set is empty: solo is unchanged.
//!
//! Log: `co-op talk: in conversation now: [...]` when the set changes, `co-op talk: this
//! player's conversation with <actor> ends: <why>`; the hits turned
//! away are logged by `fnv_game` (`co-op: <actor> is in a conversation with a player:
//! the hit by <who> does no damage (...)`).

use crate::coop_tables::{game, Tables};
use crate::script::ScriptState;
use crate::settings::{add_setting, Setting};
use crate::PlaySet;
use bevy::prelude::*;
use fnv_sim::FormId;
use std::collections::{BTreeSet, HashMap};

/// Seconds between two tellings of a talk that lasts, and after which one not heard
/// again is forgotten.
const AGAIN: f32 = 1.0;
const STALE: f32 = 3.0;
/// A co-op conversation ends when the player and the actor are this far apart, game
/// units [engineering choice: well past any talk's start, under a room's length].
pub const WALKED_AWAY: f32 = 600.0;

#[derive(Resource)]
pub struct TalkGuard {
    /// The setting: players may kill an NPC in a conversation.
    pub players_may_kill: bool,
    /// What each other player talks to, and when it was last heard.
    heard: HashMap<u8, (u32, f32)>,
    /// What this game last told, and when.
    told: (u32, f32),
    /// The actors the other players talk to, with the name of the player talking
    /// (the wait prompt names them, `crate::activate`).
    pub talkers: HashMap<u32, String>,
    /// This player's conversation: its actor and how far apart the two were when it
    /// began (the walked-away measure starts there).
    began: Option<(FormId, f32)>,
}

impl Default for TalkGuard {
    fn default() -> Self {
        // `NVF_COOP_KILL_IN_TALK=0` starts with the setting off (the two-window check).
        TalkGuard { players_may_kill: std::env::var("NVF_COOP_KILL_IN_TALK").map_or(true, |v| v != "0"), heard: HashMap::new(), told: (0, 0.0), talkers: HashMap::new(), began: None }
    }
}

pub struct CoopTalkPlugin;

impl Plugin for CoopTalkPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TalkGuard>().add_systems(Update, share.in_set(PlaySet::Ui));
        add_setting(
            app,
            Setting {
                key: "kill-in-conversation",
                group: crate::pause::GROUP_MENUS,
                label: "Players can kill NPCs in conversation",
                note: "On: only players can hurt and kill an NPC another player is talking to. Off: nobody can until the talk ends. The host's choice counts for all.",
                switches: "",
                get: |w| w.resource::<TalkGuard>().players_may_kill,
                set: |w, on| {
                    info!("co-op talk: players can{} kill NPCs in conversation", if on { "" } else { "not" });
                    w.resource_mut::<TalkGuard>().players_may_kill = on;
                },
                slider: None,
            },
        );
        // Not a row of the Settings page: it is on the pause menu's Lobby page (`crate::lobby`),
        // the host's rule for the session. The INI and the test aids still set it.
        crate::settings::set_shown_when(app, "kill-in-conversation", "coop", |_| false);
    }
}

/// The set a game gives its scripts: its own talk and the others' still fresh.
fn talking(own: u32, heard: &HashMap<u8, (u32, f32)>, now: f32) -> BTreeSet<FormId> {
    heard.values().filter(|(_, at)| now - at < STALE).map(|(a, _)| *a).chain([own]).filter(|a| *a != 0).map(FormId).collect()
}

/// Why this player's co-op conversation ends now, if it does (module notes): its player
/// is down, a loading screen is up, a fight has its player or its actor, or the two are
/// `apart` more than [`WALKED_AWAY`] beyond the distance the talk `began` at.
pub fn talk_ends(down: bool, loading: bool, fought: bool, apart: Option<f32>, began: f32) -> Option<&'static str> {
    if down {
        Some("this player is down")
    } else if loading {
        Some("a loading screen")
    } else if fought {
        Some("a fight")
    } else if apart.is_some_and(|d| d > began + WALKED_AWAY) {
        Some("walked away")
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn share(
    time: Res<Time<Real>>,
    mut script: Option<ResMut<ScriptState>>,
    mut tables: Option<ResMut<Tables>>,
    mut st: ResMut<TalkGuard>,
    player: Option<Res<crate::player::Player>>,
    loading: Option<Res<crate::loading::Loading>>,
    sim: Option<Res<crate::sim::SimState>>,
) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    let g = &mut rt.game;
    g.coop_talk_kill = st.players_may_kill;
    let Some(tables) = tables.as_deref_mut().filter(|t| t.on) else {
        if !g.coop_talking.is_empty() {
            g.coop_talking.clear();
        }
        st.heard.clear();
        st.talkers.clear();
        st.told = (0, 0.0);
        return;
    };
    let now = time.elapsed_secs();
    // This player's talk ends when the world it runs in takes the player away.
    if let Some(actor) = g.dialogue.as_ref().map(|c| c.actor) {
        let me = FormId::PLAYER_REF;
        let fought = g.awareness.state(actor).in_combat()
            || g.awareness.actors.iter().any(|(r, a)| a.state == fnv_game::awareness::State::Combat && g.combat_target_of(*r) == Some(me));
        let apart = player.as_deref().zip(sim.as_deref().and_then(|s| s.world.peek(actor))).map(|(p, a)| (0..3).map(|i| (p.feet[i] - a.pos[i]).powi(2)).sum::<f32>().sqrt());
        if st.began.map(|(a, _)| a) != Some(actor) {
            st.began = Some((actor, apart.unwrap_or(0.0)));
        }
        let began = st.began.map_or(0.0, |(_, d)| d);
        if let Some(why) = talk_ends(g.is_dead(me), loading.as_deref().is_some_and(|l| l.active()), fought, apart, began) {
            if g.end_dialogue() {
                info!("co-op talk: this player's conversation with {actor} ends: {why}");
            }
        }
    }
    let own = g.dialogue.as_ref().map_or(0, |c| c.actor.0);
    if own == 0 {
        st.began = None;
    }
    if own != st.told.0 || (own != 0 && now - st.told.1 >= AGAIN) {
        tables.send(0, game::TALK, own.to_le_bytes().to_vec());
        st.told = (own, now);
    }
    for (from, _, blob) in tables.take_actions(game::TALK) {
        let Some(actor) = blob.get(0..4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else { continue };
        if actor == 0 {
            st.heard.remove(&from);
        } else {
            st.heard.insert(from, (actor, now));
        }
    }
    // A player that left the session is forgotten at once.
    st.heard.retain(|p, (_, at)| now - *at < STALE && tables.names.contains_key(p));
    st.talkers = st.heard.iter().map(|(p, (a, _))| (*a, tables.name(*p))).collect();
    let set = talking(own, &st.heard, now);
    if set != g.coop_talking {
        info!("co-op talk: in conversation now: {:?}", set.iter().map(|r| r.to_string()).collect::<Vec<_>>());
        g.coop_talking = set;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_set_is_this_players_talk_and_the_others_still_fresh() {
        let mut heard = HashMap::new();
        heard.insert(1u8, (0x0010_4E85, 10.0));
        heard.insert(2u8, (0x0010_4C79, 5.0));
        // Player 2's was last heard 5.5 s ago: forgotten.
        assert_eq!(talking(0x0010_4C80, &heard, 10.5), [FormId(0x0010_4C80), FormId(0x0010_4E85)].into_iter().collect());
        assert!(talking(0, &HashMap::new(), 1.0).is_empty());
    }

    #[test]
    fn a_talk_ends_when_its_player_is_taken_from_it() {
        // Talking, near, no fight: it goes on (a goodbye ends it in fnv_game).
        assert_eq!(talk_ends(false, false, false, Some(120.0), 0.0), None);
        assert_eq!(talk_ends(false, false, false, None, 0.0), None);
        // Down, a loading screen, a fight, walked away.
        assert_eq!(talk_ends(true, false, false, Some(120.0), 0.0), Some("this player is down"));
        assert_eq!(talk_ends(false, true, false, Some(120.0), 0.0), Some("a loading screen"));
        assert_eq!(talk_ends(false, false, true, Some(120.0), 0.0), Some("a fight"));
        assert_eq!(talk_ends(false, false, false, Some(WALKED_AWAY + 1.0), 0.0), Some("walked away"));
        // A talk a script's actor opens from afar (the Strip messenger, ~1200 units) goes
        // on at that distance and ends only once the player is WALKED_AWAY farther off.
        assert_eq!(talk_ends(false, false, false, Some(1196.0), 1196.0), None);
        assert_eq!(talk_ends(false, false, false, Some(1196.0 + WALKED_AWAY - 1.0), 1196.0), None);
        assert_eq!(talk_ends(false, false, false, Some(1196.0 + WALKED_AWAY + 1.0), 1196.0), Some("walked away"));
    }
}
