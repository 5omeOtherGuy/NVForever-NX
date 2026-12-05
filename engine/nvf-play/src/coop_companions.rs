//! Co-op companions, the wire and the two sides of it (`fnv_game::coop_companions` has the
//! rules). Every player may lead companions in the host's world:
//!
//! - **A guest asks, the host decides.** The guest picks a companion's own hire or fire line
//!   in its conversation menu, or gives a command on the companion wheel of a companion it
//!   leads; its game sends that to the host as [`Msg::Line`] or [`Msg::Wheel`]
//!   ([`game::COMPANION`], table 0). The host runs the line or command in its world with
//!   that guest's own party limits (`Game::coop_companion_line`,
//!   `Game::coop_wheel_command`) and answers with [`Msg::Answer`] (what the guest reads in
//!   its corner messages). A guest's request names a placed actor and a line; the host's
//!   guard checks that before the game sees it (nvforever `coop::social`).
//! - **The host tells.** The party ([`Msg::Party`], for every player, on a change and every
//!   [`PARTY_EVERY`] seconds): which companion has which leader, the wheel switches of the
//!   guests' companions, and the follow perks the party's companions give, which every
//!   guest holds then (`fnv_game::coop_perks::sync_party_perks`: given with the companion
//!   joining, taken back as it goes). The offers ([`Msg::Offers`], each guest its own, every
//!   [`OFFERS_EVERY`] seconds when they change): the companion lines this guest may pick,
//!   those the host's world has available where the guest stands.
//! - **The host's tick.** Each frame the host gives its game who leads in the session now
//!   (the roster's grace, a companion following its leader's stand-in, the dismissal after
//!   the grace: all `fnv_game::coop_companions`). When the session ends the roster is
//!   told so (the companions stay tied to their leaders).
//!
//! Outside a session nothing is sent or changed.
//!
//! Log: `co-op companions: …` (requests, answers, the party's changes).

use crate::coop_progress::CoopProgress;
use crate::coop_tables::{game, Tables, R, W};
use crate::script::{with_world, ScriptState};
use crate::sim::SimState;
use crate::PlaySet;
use bevy::prelude::*;
use fnv_game::coop_companions::{CharacterId, Refusal, Request};
use fnv_sim::FormId;
use fnv_util::words::{tr, trf};
use std::collections::{BTreeMap, BTreeSet};

/// Seconds between two tellings of an unchanged party [design: a joining guest has the
/// whole party within a few seconds].
pub const PARTY_EVERY: f32 = 3.0;
/// Seconds between the host's looks at what each guest may be offered [design].
pub const OFFERS_EVERY: f32 = 1.0;
/// The most led companions and perks one message carries, and the most lines one offer
/// [design: a party of four players with two companions each is 8; the perks are the
/// followers' (11 on the masters)].
pub const MAX_LED: usize = 24;
pub const MAX_PERKS: usize = 24;
pub const MAX_OFFERS: usize = 16;
/// The most values one [`Msg::Stats`] carries (S.P.E.C.I.A.L., karma and the skills: 23).
pub const MAX_STATS: usize = 40;

/// What the host answers a request with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The companion joined the guest's party.
    Joined,
    /// The companion left it.
    Left,
    /// A command was given.
    Done,
    /// Refused ([`Refusal`]'s code).
    Refused(Why),
}

/// A [`Refusal`] without its words, for the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    LedByAnother,
    HostsCompanion,
    NotYours,
    NotACompanionLine,
    OutOfReach,
    Conditions,
    NotHired,
    NoSuchCommand,
    UnknownLeader,
}

impl Why {
    pub const ALL: [Why; 9] = [
        Why::LedByAnother,
        Why::HostsCompanion,
        Why::NotYours,
        Why::NotACompanionLine,
        Why::OutOfReach,
        Why::Conditions,
        Why::NotHired,
        Why::NoSuchCommand,
        Why::UnknownLeader,
    ];

    pub fn of(r: &Refusal) -> Why {
        match r {
            Refusal::LedByAnother => Why::LedByAnother,
            Refusal::HostsCompanion => Why::HostsCompanion,
            Refusal::NotYours => Why::NotYours,
            Refusal::NotACompanionLine => Why::NotACompanionLine,
            Refusal::OutOfReach => Why::OutOfReach,
            Refusal::Conditions(_) => Why::Conditions,
            Refusal::NotHired => Why::NotHired,
            Refusal::NoSuchCommand => Why::NoSuchCommand,
            Refusal::UnknownLeader => Why::UnknownLeader,
        }
    }
}

impl Answer {
    fn code(self) -> u8 {
        match self {
            Answer::Joined => 0,
            Answer::Left => 1,
            Answer::Done => 2,
            Answer::Refused(w) => 10 + Why::ALL.iter().position(|x| *x == w).unwrap_or(0) as u8,
        }
    }

    fn from_code(c: u8) -> Option<Answer> {
        Some(match c {
            0 => Answer::Joined,
            1 => Answer::Left,
            2 => Answer::Done,
            c => Answer::Refused(*Why::ALL.get(usize::from(c.checked_sub(10)?))?),
        })
    }
}

/// The messages of [`game::COMPANION`].
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// Guest to host: the guest picked this line of this companion.
    Line { actor: u32, info: u32 },
    /// Guest to host: the guest gave this companion a wheel command (`Command::id`).
    Wheel { actor: u32, command: u8 },
    /// Guest to host: what the guest is, for the conditions of its companions' lines and
    /// scripts: values (actor value, number) and perks (form, rank), sent before a request.
    Stats {
        stats: Vec<(u16, f32)>,
        perks: Vec<(u32, u8)>,
    },
    /// Guest to host: the guest used this item (a stimpak it carried) on its companion.
    Stimpak { actor: u32, item: u32 },
    /// Host to everyone: each companion a guest leads with its leader's player id and its
    /// wheel switches (`fnv_game::coop_companions::flags`), and the party's follow perks.
    Party {
        led: Vec<(u32, u8, u8)>,
        perks: Vec<u32>,
    },
    /// Host to one guest: the lines of this companion it may pick now (none: no more).
    Offers { actor: u32, infos: Vec<u32> },
    /// Host to the guest: what became of its request.
    Answer {
        actor: u32,
        info: u32,
        answer: Answer,
    },
}

impl Msg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match self {
            Msg::Line { actor, info } => {
                w.u8(1).u32(*actor).u32(*info);
            }
            Msg::Wheel { actor, command } => {
                w.u8(2).u32(*actor).u8(*command);
            }
            Msg::Stats { stats, perks } => {
                w.u8(6).u8(stats.len().min(MAX_STATS) as u8);
                for (code, v) in stats.iter().take(MAX_STATS) {
                    w.u16(*code).f32(*v);
                }
                let n = perks.len().min(fnv_game::coop_companions::PERKS_MAX);
                w.u8(n as u8);
                for (p, rank) in perks.iter().take(n) {
                    w.u32(*p).u8(*rank);
                }
            }
            Msg::Stimpak { actor, item } => {
                w.u8(7).u32(*actor).u32(*item);
            }
            Msg::Party { led, perks } => {
                w.u8(3).u8(led.len().min(MAX_LED) as u8);
                for (a, p, f) in led.iter().take(MAX_LED) {
                    w.u32(*a).u8(*p).u8(*f);
                }
                w.u8(perks.len().min(MAX_PERKS) as u8);
                for p in perks.iter().take(MAX_PERKS) {
                    w.u32(*p);
                }
            }
            Msg::Offers { actor, infos } => {
                w.u8(4).u32(*actor).u8(infos.len().min(MAX_OFFERS) as u8);
                for i in infos.iter().take(MAX_OFFERS) {
                    w.u32(*i);
                }
            }
            Msg::Answer {
                actor,
                info,
                answer,
            } => {
                w.u8(5).u32(*actor).u32(*info).u8(answer.code());
            }
        }
        w.0
    }

    /// A message that parses whole, within its bounds.
    pub fn decode(blob: &[u8]) -> Option<Msg> {
        let mut r = R(blob);
        let m = match r.u8()? {
            1 => Msg::Line {
                actor: r.u32()?,
                info: r.u32()?,
            },
            2 => Msg::Wheel {
                actor: r.u32()?,
                command: r.u8()?,
            },
            6 => {
                let n = usize::from(r.u8()?);
                if n > MAX_STATS {
                    return None;
                }
                let stats = (0..n)
                    .map(|_| Some((r.u16()?, r.f32()?)))
                    .collect::<Option<Vec<_>>>()?;
                let n = usize::from(r.u8()?);
                if n > fnv_game::coop_companions::PERKS_MAX {
                    return None;
                }
                let perks = (0..n)
                    .map(|_| Some((r.u32()?, r.u8()?)))
                    .collect::<Option<Vec<_>>>()?;
                Msg::Stats { stats, perks }
            }
            7 => Msg::Stimpak {
                actor: r.u32()?,
                item: r.u32()?,
            },
            3 => {
                let n = usize::from(r.u8()?);
                if n > MAX_LED {
                    return None;
                }
                let led = (0..n)
                    .map(|_| Some((r.u32()?, r.u8()?, r.u8()?)))
                    .collect::<Option<Vec<_>>>()?;
                let n = usize::from(r.u8()?);
                if n > MAX_PERKS {
                    return None;
                }
                let perks = (0..n).map(|_| r.u32()).collect::<Option<Vec<_>>>()?;
                Msg::Party { led, perks }
            }
            4 => {
                let actor = r.u32()?;
                let n = usize::from(r.u8()?);
                if n > MAX_OFFERS {
                    return None;
                }
                Msg::Offers {
                    actor,
                    infos: (0..n).map(|_| r.u32()).collect::<Option<Vec<_>>>()?,
                }
            }
            5 => Msg::Answer {
                actor: r.u32()?,
                info: r.u32()?,
                answer: Answer::from_code(r.u8()?)?,
            },
            _ => return None,
        };
        r.done().then_some(m)
    }

    /// A message only a guest sends the host.
    pub fn from_guest(&self) -> bool {
        matches!(
            self,
            Msg::Line { .. } | Msg::Wheel { .. } | Msg::Stats { .. } | Msg::Stimpak { .. }
        )
    }
}

/// What the host keeps between frames.
#[derive(Resource, Default)]
struct HostSide {
    on: bool,
    party: Option<Vec<u8>>,
    party_at: f32,
    offers_at: f32,
    /// What each (guest, companion) was last offered.
    offered: BTreeMap<(u8, u32), Vec<u32>>,
}

/// What a guest keeps between frames: the perks it holds from the party.
#[derive(Resource, Default)]
struct GuestSide {
    on: bool,
    mirrored: Vec<FormId>,
}

pub struct CoopCompanionsPlugin;

impl Plugin for CoopCompanionsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HostSide>()
            .init_resource::<GuestSide>()
            .add_systems(Update, (host, guest).in_set(PlaySet::Ui));
    }
}

fn say(corner: &mut Option<ResMut<crate::corner_messages::CornerMessages>>, n: String) {
    info!("co-op companions: {n}");
    if let Some(c) = corner.as_mut() {
        c.push(n.into());
    }
}

/// The words a guest reads for what became of its request about `name`.
pub fn answer_words(answer: Answer, name: &str) -> String {
    match answer {
        Answer::Joined => trf("{name} joined your party", &[("name", &name)]),
        Answer::Left => trf("{name} left your party", &[("name", &name)]),
        Answer::Done => String::new(),
        Answer::Refused(Why::LedByAnother) => trf(
            "{name} is already another player's companion",
            &[("name", &name)],
        ),
        Answer::Refused(Why::HostsCompanion) => {
            trf("{name} is the host's companion", &[("name", &name)])
        }
        Answer::Refused(Why::NotYours) => trf("{name} is not in your party", &[("name", &name)]),
        Answer::Refused(Why::OutOfReach) => trf("{name} is too far away", &[("name", &name)]),
        Answer::Refused(Why::Conditions) => trf(
            "{name} is not offering to join right now",
            &[("name", &name)],
        ),
        Answer::Refused(Why::NotHired) => trf(
            "{name} did not join: your party is full",
            &[("name", &name)],
        ),
        Answer::Refused(Why::UnknownLeader) => {
            tr("The host does not know your character yet. Try again in a moment.").to_string()
        }
        Answer::Refused(Why::NotACompanionLine | Why::NoSuchCommand) => {
            tr("The host did not accept that command").to_string()
        }
    }
}

/// The host's side (module notes).
#[allow(clippy::too_many_arguments)]
fn host(
    time: Res<Time<Real>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<SimState>>,
    mut tables: Option<ResMut<Tables>>,
    progress: Option<Res<CoopProgress>>,
    mut st: ResMut<HostSide>,
) {
    let (Some(script), Some(sim), Some(tables), Some(progress)) = (
        script.as_deref_mut(),
        sim.as_deref_mut(),
        tables.as_deref_mut(),
        progress.as_deref(),
    ) else {
        return;
    };
    let Some(rt) = script.rt.as_mut() else { return };
    if !(tables.on && tables.host) {
        if st.on {
            *st = HostSide::default();
            rt.game.coop_party.session_ended();
            info!("co-op companions: the session ended: the guests' companions stay tied to them");
        }
        return;
    }
    st.on = true;
    let now = time.elapsed_secs();
    let connected: Vec<(u8, CharacterId)> = progress
        .joint_peers
        .iter()
        .filter(|(id, _)| progress.connected.contains(id))
        .map(|(id, (c, _))| (*id, *c))
        .collect();
    let present: BTreeMap<CharacterId, FormId> = connected
        .iter()
        .filter_map(|(id, c)| progress.peer_actors.get(id).map(|a| (*c, *a)))
        .collect();
    for n in with_world(rt, sim, |rt| {
        rt.game.coop_companions_tick(true, present.clone())
    }) {
        info!("co-op companions: {n}");
    }
    // What the guests asked.
    for (from, table, blob) in tables.take_actions(game::COMPANION) {
        let Some(msg) = Msg::decode(&blob).filter(|m| m.from_guest()) else {
            continue;
        };
        if from == 0 || table != 0 {
            continue;
        }
        let leader = progress.joint_peers.get(&from).map(|(c, _)| *c);
        // What the guest is, for the requests that follow.
        if let (Msg::Stats { stats, perks }, Some(ch)) = (&msg, leader) {
            let perks: Vec<(FormId, u8)> = perks.iter().map(|(p, r)| (FormId(*p), *r)).collect();
            rt.game.coop_set_traits(ch, stats, &perks);
            continue;
        }
        let (actor, info, result) = match (msg, leader) {
            (Msg::Stimpak { actor, item }, Some(ch)) => (
                actor,
                item,
                with_world(rt, sim, |rt| {
                    rt.game.coop_stimpak(ch, FormId(actor), FormId(item))
                })
                .map(|()| Answer::Done),
            ),
            (Msg::Stimpak { actor, item }, None) => (actor, item, Err(Refusal::UnknownLeader)),
            (Msg::Line { actor, info }, Some(ch)) => (
                actor,
                info,
                with_world(rt, sim, |rt| {
                    rt.game.coop_companion_line(ch, FormId(actor), FormId(info))
                })
                .map(|joined| if joined { Answer::Joined } else { Answer::Left }),
            ),
            (Msg::Wheel { actor, command }, Some(ch)) => (
                actor,
                0,
                with_world(rt, sim, |rt| {
                    rt.game.coop_wheel_command(ch, FormId(actor), command)
                })
                .map(|()| Answer::Done),
            ),
            (Msg::Line { actor, info }, None) => (actor, info, Err(Refusal::UnknownLeader)),
            (Msg::Wheel { actor, .. }, None) => (actor, 0, Err(Refusal::UnknownLeader)),
            _ => continue,
        };
        let answer = match &result {
            Ok(a) => *a,
            Err(r) => {
                info!(
                    "co-op companions: player {}'s request for {} ({info:#X}) refused: {r}{}",
                    from + 1,
                    rt.game.data.name(FormId(actor)),
                    if let Refusal::Conditions(why) = r {
                        format!(" ({why})")
                    } else {
                        String::new()
                    }
                );
                Answer::Refused(Why::of(r))
            }
        };
        if let Ok(a) = &result {
            info!(
                "co-op companions: player {}'s request for {}: {a:?}",
                from + 1,
                rt.game.data.name(FormId(actor))
            );
        }
        tables.send(
            u32::from(from),
            game::COMPANION,
            Msg::Answer {
                actor,
                info,
                answer,
            }
            .encode(),
        );
    }
    // The party, for everyone.
    let by_character: BTreeMap<CharacterId, u8> =
        connected.iter().map(|(id, c)| (*c, *id)).collect();
    let led: Vec<(u32, u8, u8)> = rt
        .game
        .coop_party
        .links()
        .filter_map(|(a, l)| {
            Some((
                a.0,
                *by_character.get(&l.leader)?,
                rt.game.coop_led_flags(a),
            ))
        })
        .collect();
    let perks: Vec<u32> = rt
        .game
        .coop_party_perk_list()
        .into_iter()
        .map(|p| p.0)
        .collect();
    let party = Msg::Party { led, perks }.encode();
    if st.party.as_ref() != Some(&party) || now - st.party_at >= PARTY_EVERY {
        if st.party.as_ref() != Some(&party) {
            info!("co-op companions: the party: {} led companion(s)", party[1]);
        }
        tables.send(game::EVERYONE, game::COMPANION, party.clone());
        st.party = Some(party);
        st.party_at = now;
    }
    // What each guest may be offered.
    if now - st.offers_at >= OFFERS_EVERY {
        st.offers_at = now;
        let actors: Vec<FormId> = rt
            .game
            .coop_companion_lines()
            .actors
            .keys()
            .copied()
            .collect();
        let mut sends: Vec<(u8, u32, Vec<u32>)> = Vec::new();
        with_world(rt, sim, |rt| {
            for &(id, ch) in &connected {
                for &a in &actors {
                    let infos: Vec<u32> = if rt.game.coop_in_reach(ch, a) {
                        rt.game
                            .coop_offers_for(ch, a)
                            .into_iter()
                            .map(|i| i.0)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    if infos != st.offered.get(&(id, a.0)).cloned().unwrap_or_default() {
                        sends.push((id, a.0, infos));
                    }
                }
            }
        });
        for (id, a, infos) in sends {
            if infos.is_empty() {
                st.offered.remove(&(id, a));
            } else {
                st.offered.insert((id, a), infos.clone());
            }
            tables.send(
                u32::from(id),
                game::COMPANION,
                Msg::Offers { actor: a, infos }.encode(),
            );
        }
        let here: BTreeSet<u8> = connected.iter().map(|(id, _)| *id).collect();
        st.offered.retain(|(id, _), _| here.contains(id));
    }
}

/// A guest's side (module notes).
fn guest(
    mut script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<SimState>>,
    mut tables: Option<ResMut<Tables>>,
    mut st: ResMut<GuestSide>,
    mut corner: Option<ResMut<crate::corner_messages::CornerMessages>>,
) {
    let (Some(script), Some(sim), Some(tables)) = (
        script.as_deref_mut(),
        sim.as_deref_mut(),
        tables.as_deref_mut(),
    ) else {
        return;
    };
    let Some(rt) = script.rt.as_mut() else { return };
    if !(tables.on && !tables.host) {
        if st.on
            || !st.mirrored.is_empty()
            || !rt.game.coop_view.led.is_empty()
            || !rt.game.coop_view.offers.is_empty()
        {
            st.on = false;
            let mut mirrored = std::mem::take(&mut st.mirrored);
            with_world(rt, sim, |rt| {
                fnv_game::coop_perks::sync_party_perks(&mut rt.game, &mut mirrored, &[])
            });
            rt.game.coop_view = Default::default();
        }
        return;
    }
    st.on = true;
    let me = tables.me;
    for (from, _, blob) in tables.take_actions(game::COMPANION) {
        // Only the host speaks to a guest here.
        let Some(msg) = Msg::decode(&blob)
            .filter(|m| !m.from_guest())
            .filter(|_| from == 0)
        else {
            continue;
        };
        match msg {
            Msg::Party { led, perks } => {
                let mine: BTreeMap<FormId, u8> = led
                    .iter()
                    .filter(|(_, p, _)| Some(*p) == me)
                    .map(|(a, _, f)| (FormId(*a), *f))
                    .collect();
                if mine != rt.game.coop_view.led {
                    info!(
                        "co-op companions: this player leads {} companion(s)",
                        mine.len()
                    );
                }
                rt.game.coop_view_set_led(mine);
                let want: Vec<FormId> = perks.into_iter().map(FormId).collect();
                let mut mirrored = std::mem::take(&mut st.mirrored);
                let (given, taken) = with_world(rt, sim, |rt| {
                    fnv_game::coop_perks::sync_party_perks(&mut rt.game, &mut mirrored, &want)
                });
                st.mirrored = mirrored;
                if !given.is_empty() || !taken.is_empty() {
                    info!(
                        "co-op companions: the party's perks: {} given, {} taken back",
                        given.len(),
                        taken.len()
                    );
                }
            }
            Msg::Offers { actor, infos } => {
                let infos: Vec<FormId> = infos.into_iter().map(FormId).collect();
                if infos.is_empty() {
                    rt.game.coop_view.offers.remove(&FormId(actor));
                } else {
                    rt.game.coop_view.offers.insert(FormId(actor), infos);
                }
            }
            Msg::Answer { actor, answer, .. } => {
                let words = answer_words(answer, &rt.game.data.name(FormId(actor)));
                if !words.is_empty() {
                    say(&mut corner, words);
                }
            }
            Msg::Line { .. } | Msg::Wheel { .. } | Msg::Stats { .. } | Msg::Stimpak { .. } => {}
        }
    }
    // What this guest asks, after what it is (the conditions of the host's run read it).
    let asks = std::mem::take(&mut rt.game.coop_view.out);
    if !asks.is_empty() {
        let (stats, perks) = with_world(rt, sim, |rt| rt.game.coop_my_traits());
        let perks = perks.into_iter().map(|(p, r)| (p.0, r)).collect();
        tables.send(0, game::COMPANION, Msg::Stats { stats, perks }.encode());
    }
    for r in asks {
        let msg = match r {
            Request::Stimpak { actor, item } => Msg::Stimpak {
                actor: actor.0,
                item: item.0,
            },
            Request::Line { actor, info } => Msg::Line {
                actor: actor.0,
                info: info.0,
            },
            Request::Wheel { actor, command } => Msg::Wheel {
                actor: actor.0,
                command,
            },
        };
        tables.send(0, game::COMPANION, msg.encode());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_comes_back_whole() {
        let all = [
            Msg::Line {
                actor: 0x0010_4E85,
                info: 0x0015_F30D,
            },
            Msg::Wheel {
                actor: 0x0010_4E85,
                command: 2,
            },
            Msg::Stats {
                stats: vec![(5, 7.0), (23, -250.0), (40, 85.0)],
                perks: vec![(0x0015_C60B, 1)],
            },
            Msg::Stats {
                stats: vec![],
                perks: vec![],
            },
            Msg::Stimpak {
                actor: 0x0010_4E85,
                item: 0x0015_0000,
            },
            Msg::Party {
                led: vec![(0x0010_4E85, 1, 5), (0x0010_4C79, 2, 0)],
                perks: vec![0x0015_C60B, 0x0010_0000],
            },
            Msg::Party {
                led: vec![],
                perks: vec![],
            },
            Msg::Offers {
                actor: 7,
                infos: vec![1, 2, 3],
            },
            Msg::Offers {
                actor: 7,
                infos: vec![],
            },
            Msg::Answer {
                actor: 9,
                info: 10,
                answer: Answer::Joined,
            },
            Msg::Answer {
                actor: 9,
                info: 0,
                answer: Answer::Done,
            },
        ];
        for m in all {
            assert_eq!(Msg::decode(&m.encode()), Some(m.clone()), "{m:?}");
        }
        for w in Why::ALL {
            let m = Msg::Answer {
                actor: 1,
                info: 2,
                answer: Answer::Refused(w),
            };
            assert_eq!(Msg::decode(&m.encode()), Some(m));
        }
    }

    #[test]
    fn what_is_cut_short_too_long_or_unknown_is_not_a_message() {
        let line = Msg::Line { actor: 1, info: 2 }.encode();
        assert_eq!(Msg::decode(&line[..line.len() - 1]), None, "cut short");
        assert_eq!(
            Msg::decode(&[line.clone(), vec![0]].concat()),
            None,
            "trailing bytes"
        );
        assert_eq!(Msg::decode(&[]), None);
        assert_eq!(Msg::decode(&[99]), None, "no such message");
        assert_eq!(
            Msg::decode(&[5, 0, 0, 0, 0, 0, 0, 0, 0, 200]),
            None,
            "no such answer"
        );
        // A party with more companions than a message carries.
        let mut big = vec![3, (MAX_LED + 1) as u8];
        big.extend(vec![0u8; (MAX_LED + 1) * 6]);
        big.push(0);
        assert_eq!(Msg::decode(&big), None);
        // An encode over the bound keeps to it.
        let m = Msg::Offers {
            actor: 1,
            infos: (0..40).collect(),
        };
        assert!(
            matches!(Msg::decode(&m.encode()), Some(Msg::Offers { infos, .. }) if infos.len() == MAX_OFFERS)
        );
    }

    #[test]
    fn only_a_guest_sends_requests() {
        assert!(
            Msg::Line { actor: 1, info: 2 }.from_guest()
                && Msg::Wheel {
                    actor: 1,
                    command: 0
                }
                .from_guest()
        );
        assert!(!Msg::Party {
            led: vec![],
            perks: vec![]
        }
        .from_guest());
        assert!(!Msg::Offers {
            actor: 1,
            infos: vec![]
        }
        .from_guest());
        assert!(!Msg::Answer {
            actor: 1,
            info: 0,
            answer: Answer::Done
        }
        .from_guest());
    }

    #[test]
    fn a_refusal_has_words_for_the_guest() {
        for w in Why::ALL {
            assert!(
                !answer_words(Answer::Refused(w), "Boone").is_empty(),
                "{w:?}"
            );
        }
        assert!(answer_words(Answer::Joined, "Boone").contains("Boone"));
        assert!(answer_words(Answer::Done, "Boone").is_empty());
    }
}
