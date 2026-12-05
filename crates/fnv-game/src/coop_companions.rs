//! Companions in co-op [design]: every player may lead companions, in the host's world.
//!
//! - **One world, many leaders.** The host's game runs the world, so every companion's AI
//!   runs there. The companion's own scripts say "the player", and in the host's game that
//!   is the host. A companion a guest leads is therefore recorded in the host's [`Roster`]
//!   (leader by the character's stable ID, [`CharacterId`]); anything that is a teammate and
//!   is not in the roster is the host's, exactly as in a single player game (an empty
//!   roster changes nothing anywhere).
//! - **Recruiting is the game's own dialogue.** A guest picks the companion's own hire
//!   line ([`Game::coop_companion_lines`]: the lines whose result scripts call
//!   `SetPlayerTeammate`); the host runs that line in its world, so the companion must be
//!   one the host's story has made available (its conditions and variables are the host's:
//!   "unlocked" is the host's) ([`Game::coop_companion_line`]). A companion has one leader
//!   at a time; the host's own companions are never taken.
//! - **The limit is the game's own, per player.** The original keeps its party's limit in
//!   the followers quest's variables (`bHumanoidInParty`, `bCritterInParty`: "only one
//!   humanoid companion can be in the party", "only one critter can be in the party";
//!   `nCurrentFollowers`, `bPlayerHasFollower`) [observed: FalloutNV.esm
//!   VNPCFollowersQuestSCRIPT and Boone's hire line, INFO 0x0015F30D, whose script tests
//!   `bHumanoidInParty == 0` before hiring]. The hire, the fire and the wheel's scripts
//!   run with the leader's own copy of those variables ([`LEADER_VARS`],
//!   [`Game::coop_with_leader`]) swapped in for the host's and swapped back after, so each
//!   player has the original's limit by the original's own scripts. The variables saying
//!   which companion is hired (`bBooneHired`...) stay shared: a companion has one leader.
//! - **The leader's stand-in is the follow target.** Package targets that name the player
//!   resolve, for a companion a guest leads, to the guest's stand-in actor
//!   ([`Game::follow_target`]); a companion comes along when its leader's stand-in changes
//!   space ([`Game::coop_companions_tick`]).
//! - **When the leader is gone** the companion waits (its own Wait package, by its `Waiting`
//!   variable, as the wheel's Wait does) for [`LEAVE_GRACE`] seconds of play. If the leader
//!   is back within it, the companion follows it again. If the whole session ends within
//!   it, the companion stays tied to that character (the roster is saved with the host's
//!   game) and follows again the next time that character joins. Past the grace, in a
//!   session, it is dismissed the game's own way ([`Game::dismissal_line`]): the
//!   companion's own fire line that sends it home, run with the leader's variables, which
//!   also gives back the perk and the party slot.
//! - **Perks are the party's.** The hire scripts give the companion's follow perk to
//!   "the player" (the host), and the fire scripts take it back. Every player holds every
//!   follow perk any companion of the party gives ([`party_perks`](crate::coop_perks::party_perks),
//!   [`sync_party_perks`](crate::coop_perks::sync_party_perks)): the host's list is the
//!   party's ([`Game::coop_party_perk_list`]).
//!
//! The wire is `nvf-play`'s `coop_companions`; the host checks every request there too.

use crate::data::UnitId;
use crate::game::{Game, InstKey};
use fnv_script::ir::{Arg, Stmt};
use fnv_script::vm::Value;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub use crate::coop_joint::CharacterId;

/// How long a companion whose leader has gone waits for it, seconds of play, before it is
/// dismissed [design: long enough that a dropped connection, a reload or a quick quit and
/// rejoin finds the companion still there; short enough that nobody finds a companion
/// standing in a cleared room for an hour. Seconds the game runs (`Game::time`), so a
/// paused game does not count].
pub const LEAVE_GRACE: f64 = 180.0;

/// How near a guest's stand-in must be to a companion to pick one of its lines (game
/// units) [design: the reach a conversation may start from and stay within,
/// `nvf-play`'s `coop_talk::WALKED_AWAY` and a little more for a companion running up].
pub const TALK_REACH: f32 = 700.0;

/// The followers quest's variables that make the party's limit, which each leader has a
/// copy of [observed: FalloutNV.esm VNPCFollowersQuestSCRIPT: `bHumanoidInParty`,
/// `bCritterInParty` (the limit), `nCurrentFollowers` and `bPlayerHasFollower` (the count
/// the fire scripts decrement and the quest's own wait-dismissal reads),
/// `fFollowerWaitingLeaveDay` (the day a waiting companion may be let go)]. A name the
/// load order's script does not declare is left alone.
pub const LEADER_VARS: [&str; 5] = [
    "bHumanoidInParty",
    "bCritterInParty",
    "nCurrentFollowers",
    "bPlayerHasFollower",
    "fFollowerWaitingLeaveDay",
];

/// The wheel's commands a guest gives its companion: those whose lines only set the
/// companion's own variables and the back-up step. Healing, trading and talking use the
/// leader's own items and conversation, which are the guest's game's.
pub const GUEST_COMMANDS: [crate::companion_wheel::Command; 5] = [
    crate::companion_wheel::Command::AggressivePassive,
    crate::companion_wheel::Command::StayFollow,
    crate::companion_wheel::Command::NearFar,
    crate::companion_wheel::Command::RangedMelee,
    crate::companion_wheel::Command::BackUp,
];

/// The followers quest's name (the wheel's).
pub const QUEST: &str = crate::companion_wheel::QUEST;

const SET_PLAYER_TEAMMATE: u16 = 0x11C5;
/// MoveTo and MoveToMarkerWithFade: what sends a fired companion home.
const MOVE_TO: [u16; 2] = [0x109E, 0x124F];

// ---- the roster ---------------------------------------------------------------------

/// A companion a guest leads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    /// The leader: the guest's character.
    pub leader: CharacterId,
    /// The companion waits because its leader is gone (this module put it to wait, so it
    /// is let go again when the leader is back; a companion already waiting is not).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// How long the leader has been gone from the session (seconds of play). Not saved:
    /// a game loaded starts the grace afresh.
    #[serde(skip)]
    pub away: Option<f64>,
}

/// What a companion's leader's coming or going asks the game to do ([`Roster::step`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The leader is gone: the companion waits.
    Hold(FormId),
    /// The leader is back: the companion follows again (when it was put to wait).
    Resume(FormId),
    /// The grace is over: dismiss it.
    Dismiss(FormId),
}

/// Why a request is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The companion has another leader.
    LedByAnother,
    /// The companion is the host's.
    HostsCompanion,
    /// The companion is not this player's.
    NotYours,
    /// Not a companion line of that companion.
    NotACompanionLine,
    /// The companion is not here, or too far to talk to.
    OutOfReach,
    /// The line's conditions do not hold in the host's world (the companion is not
    /// available, or is not offering this now).
    Conditions(String),
    /// The line ran and the companion was not hired: the game's own limit (or a refusal in
    /// its script).
    NotHired,
    /// The wheel's command is not one a guest gives.
    NoSuchCommand,
    /// The leader's character is not known to the host yet.
    UnknownLeader,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refusal::LedByAnother => "the companion has another leader",
            Refusal::HostsCompanion => "the companion is the host's",
            Refusal::NotYours => "the companion is not yours",
            Refusal::NotACompanionLine => "not a line of that companion's",
            Refusal::OutOfReach => "the companion is not near enough",
            Refusal::Conditions(_) => "the companion is not offering that now",
            Refusal::NotHired => "the companion did not join (the party is full, or it will not)",
            Refusal::NoSuchCommand => "no such command for a guest",
            Refusal::UnknownLeader => "the leader is not known yet",
        })
    }
}

/// Who leads which companion, on the host. Saved with the host's game: the leader link
/// outlives the session (module notes).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    links: BTreeMap<FormId, Link>,
    /// Each leader's own copy of [`LEADER_VARS`] (by name) while it is not swapped in.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    context: BTreeMap<CharacterId, BTreeMap<String, f64>>,
    /// The leaders in the session now and their stand-ins. Not saved.
    #[serde(skip)]
    pub stand_ins: BTreeMap<CharacterId, FormId>,
    /// The space each leader's stand-in was last seen in (a change brings its companions).
    /// Not saved.
    #[serde(skip)]
    seen_in: BTreeMap<CharacterId, Option<FormId>>,
    /// `Game::time` at the last tick. Not saved.
    #[serde(skip)]
    last_tick: Option<f64>,
    /// A session was on at the last tick. Not saved.
    #[serde(skip)]
    in_session: bool,
}

impl Roster {
    pub fn is_empty(&self) -> bool {
        self.links.is_empty() && self.context.is_empty()
    }

    /// The companions a guest leads and who leads each, sorted by companion.
    pub fn links(&self) -> impl Iterator<Item = (FormId, &Link)> {
        self.links.iter().map(|(a, l)| (*a, l))
    }

    pub fn leader_of(&self, actor: FormId) -> Option<CharacterId> {
        self.links.get(&actor).map(|l| l.leader)
    }

    /// A guest leads `actor`.
    pub fn leads(&self, actor: FormId) -> bool {
        self.links.contains_key(&actor)
    }

    pub fn led_by(&self, leader: CharacterId) -> Vec<FormId> {
        self.links
            .iter()
            .filter(|(_, l)| l.leader == leader)
            .map(|(a, _)| *a)
            .collect()
    }

    /// `leader` takes `actor` into its party. A companion has one leader at a time.
    pub fn claim(&mut self, actor: FormId, leader: CharacterId) -> Result<(), Refusal> {
        match self.links.get(&actor) {
            Some(l) if l.leader != leader => Err(Refusal::LedByAnother),
            Some(_) => Ok(()),
            None => {
                self.links.insert(
                    actor,
                    Link {
                        leader,
                        held: false,
                        away: None,
                    },
                );
                Ok(())
            }
        }
    }

    /// `actor` leaves its leader's party.
    pub fn release(&mut self, actor: FormId) -> Option<Link> {
        let l = self.links.remove(&actor)?;
        if !self.links.values().any(|o| o.leader == l.leader)
            && self
                .context
                .get(&l.leader)
                .is_some_and(|c| c.values().all(|v| *v == 0.0))
        {
            self.context.remove(&l.leader);
        }
        Some(l)
    }

    /// `leader`'s own copy of the limit variables (all zero while it has no party).
    pub fn context_of(&self, leader: CharacterId) -> BTreeMap<String, f64> {
        self.context.get(&leader).cloned().unwrap_or_default()
    }

    pub fn set_context(&mut self, leader: CharacterId, vars: BTreeMap<String, f64>) {
        if vars.values().all(|v| *v == 0.0) && !self.links.values().any(|l| l.leader == leader) {
            self.context.remove(&leader);
        } else {
            self.context.insert(leader, vars);
        }
    }

    /// The companion was put to wait because its leader is gone (`held`), or was waiting
    /// already.
    pub fn set_held(&mut self, actor: FormId, held: bool) {
        if let Some(l) = self.links.get_mut(&actor) {
            l.held = held;
        }
    }

    /// The session ended (the lobby closed, or the game was loaded): every companion stays
    /// tied to its leader and its grace starts afresh when a session is on again [design:
    /// when every player leaves at about the same time, the party is still theirs the next
    /// time they play].
    pub fn session_ended(&mut self) {
        for l in self.links.values_mut() {
            l.away = None;
        }
        self.stand_ins.clear();
        self.seen_in.clear();
        self.last_tick = None;
        self.in_session = false;
    }

    /// Time passes by `dt` seconds of play. `session`: a session is on; `present`: the
    /// leaders in it now. Returns what the game does about the companions whose leaders
    /// went, came back, or stayed away past [`LEAVE_GRACE`]. Out of a session nothing
    /// counts: the companions wait as they were.
    pub fn step(&mut self, dt: f64, session: bool, present: &BTreeSet<CharacterId>) -> Vec<Step> {
        let mut out = Vec::new();
        if !session {
            if self.in_session {
                self.session_ended();
            }
            return out;
        }
        self.in_session = true;
        for (&actor, link) in &mut self.links {
            if present.contains(&link.leader) {
                link.away = None;
                if link.held {
                    link.held = false;
                    out.push(Step::Resume(actor));
                }
                continue;
            }
            match link.away {
                None => {
                    link.away = Some(0.0);
                    link.held = true;
                    out.push(Step::Hold(actor));
                }
                Some(t) => {
                    let t = t + dt.max(0.0);
                    link.away = Some(t);
                    if t >= LEAVE_GRACE {
                        out.push(Step::Dismiss(actor));
                    }
                }
            }
        }
        out
    }
}

// ---- the guest's side ---------------------------------------------------------------

/// What a guest asks the host for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The guest picked this companion's line.
    Line { actor: FormId, info: FormId },
    /// The guest gave this companion a wheel command (`Command::id`).
    Wheel { actor: FormId, command: u8 },
}

/// What the host told a guest, and what the guest asks of it (a guest's game; empty
/// outside co-op).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    /// The companions this guest leads, with their wheel switches ([`flags`]).
    pub led: BTreeMap<FormId, u8>,
    /// The companions' lines this guest may pick now, by companion.
    pub offers: BTreeMap<FormId, Vec<FormId>>,
    /// Requests for the engine to send to the host.
    pub out: Vec<Request>,
}

/// A led companion's wheel switches as one byte, host to guest.
pub mod flags {
    pub const WAITING: u8 = 1;
    pub const AGGRESSIVE: u8 = 2;
    pub const FOLLOWING_LONG: u8 = 4;
    pub const RANGED: u8 = 8;
}

// ---- the game's lines ----------------------------------------------------------------

/// The companion lines of the load order, found once: lines whose result scripts call
/// `SetPlayerTeammate` ([`Game::coop_companion_lines`]).
#[derive(Debug, Default)]
pub struct Lines {
    /// Each line: whether it hires (`SetPlayerTeammate` with anything but a literal 0) and
    /// whether it sends the companion home (also calls MoveTo or MoveToMarkerWithFade),
    /// and the actor (base) it is the line of.
    pub lines: BTreeMap<FormId, Line>,
    /// The placed references of the companions' bases.
    pub actors: BTreeMap<FormId, FormId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub speaker: FormId,
    pub hires: bool,
    pub home: bool,
}

fn teammate_calls(data: &crate::data::GameData, unit: UnitId) -> (bool, bool, bool) {
    let (mut hires, mut fires, mut home) = (false, false, false);
    let c = data.unit(unit);
    c.program.walk(&mut |s| {
        let Stmt::Call { call } = s else { return };
        if call.opcode == SET_PLAYER_TEAMMATE {
            match call.args.first() {
                Some(Arg::Int(0)) => fires = true,
                _ => hires = true,
            }
        } else if MOVE_TO.contains(&call.opcode) {
            home = true;
        }
    });
    (hires, fires, home)
}

fn find_lines(g: &Game) -> Lines {
    let data = g.data;
    let mut out = Lines::default();
    for (&id, d) in &data.infos {
        let Some(speaker) = crate::coverage::line_actor(data, d) else {
            continue;
        };
        let (mut hires, mut fires, mut home) = (false, false, false);
        for u in d.begin.into_iter().chain(d.end) {
            let (h, f, m) = teammate_calls(data, u);
            (hires, fires, home) = (hires || h, fires || f, home || m);
        }
        if hires || fires {
            out.lines.insert(
                id,
                Line {
                    speaker,
                    hires: hires && !fires,
                    home,
                },
            );
        }
    }
    let bases: BTreeSet<FormId> = out.lines.values().map(|l| l.speaker).collect();
    for (r, p) in g.world.placed.refs.iter() {
        if bases.contains(&p.base) {
            out.actors.insert(*r, p.base);
        }
    }
    out
}

/// Whether `d`'s speaker is `actor` (its reference's base).
fn speaks_for(g: &Game, line: &Line, actor: FormId) -> bool {
    crate::functions::base_of(g, actor) == Some(line.speaker)
}

/// The followers quest's instance, its script, and the indices of [`LEADER_VARS`] it declares.
type LeaderSlots = (InstKey, FormId, Vec<(&'static str, u16)>);

impl Game<'_> {
    /// The companions' lines (module notes), found once.
    pub fn coop_companion_lines(&self) -> &Lines {
        self.coop_companion_cache.get_or_init(|| find_lines(self))
    }

    /// The reference a package that follows "the player" follows for `actor`: the stand-in
    /// of the guest that leads it while that guest is in the session, else the player.
    pub fn follow_target(&self, actor: FormId) -> FormId {
        self.coop_party
            .leader_of(actor)
            .and_then(|l| self.coop_party.stand_ins.get(&l).copied())
            .unwrap_or(FormId::PLAYER_REF)
    }

    /// `actor` is a companion some guest leads.
    pub fn coop_led(&self, actor: FormId) -> bool {
        self.coop_party.leads(actor)
    }

    // -- the leaders' variables --

    /// The followers quest's instance and the indices of [`LEADER_VARS`] its script declares.
    fn leader_slots(&self) -> Option<LeaderSlots> {
        let quest = self.data.by_edid(QUEST)?;
        let script = self.data.quests.get(&quest)?.script?;
        let unit = self.data.script(script)?;
        let slots: Vec<(&'static str, u16)> = LEADER_VARS
            .iter()
            .filter_map(|n| unit.var_index(n).map(|i| (*n, i)))
            .collect();
        Some((InstKey::Quest { quest }, script, slots))
    }

    fn read_leader_vars(&self) -> BTreeMap<String, f64> {
        let Some((key, _, slots)) = self.leader_slots() else {
            return BTreeMap::new();
        };
        slots
            .into_iter()
            .map(|(n, i)| (n.to_string(), self.var(key, i).num()))
            .collect()
    }

    fn write_leader_vars(&mut self, vars: &BTreeMap<String, f64>) {
        let Some((key, script, slots)) = self.leader_slots() else {
            return;
        };
        for (n, i) in slots {
            self.store_raw(
                key,
                Some(script),
                i,
                Value::Num(vars.get(n).copied().unwrap_or(0.0)),
            );
        }
    }

    /// Run `f` with `leader`'s own copy of the limit variables in place of the host's
    /// (module notes), and the host's put back after.
    pub fn coop_with_leader<R>(
        &mut self,
        leader: CharacterId,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let host = self.read_leader_vars();
        let mine = self.coop_party.context_of(leader);
        self.write_leader_vars(&mine);
        let r = f(self);
        let after = self.read_leader_vars();
        self.coop_party.set_context(leader, after);
        self.write_leader_vars(&host);
        r
    }

    // -- recruiting and commanding --

    /// The stand-in of `leader` is near enough to `actor` to talk to it.
    pub fn coop_in_reach(&self, leader: CharacterId, actor: FormId) -> bool {
        let Some(&stand) = self.coop_party.stand_ins.get(&leader) else {
            return false;
        };
        let place = |r: FormId| self.space_of(r).zip(self.world.peek(r).map(|s| s.pos));
        let (Some((s1, p1)), Some((s2, p2))) = (place(stand), place(actor)) else {
            return false;
        };
        s1 == s2 && (0..3).map(|i| (p1[i] - p2[i]).powi(2)).sum::<f32>().sqrt() <= TALK_REACH
    }

    /// The lines of `actor` that `leader` may pick now: its hire lines when it is nobody's
    /// and the conditions hold in the host's world with the leader's variables, its fire
    /// lines when the leader leads it. Said by the host's rules for the line: the same
    /// ones the original checks.
    pub fn coop_offers_for(&mut self, leader: CharacterId, actor: FormId) -> Vec<FormId> {
        let led = self.coop_party.leader_of(actor);
        if led.is_some_and(|l| l != leader)
            || (led.is_none() && self.is_teammate(actor))
            || !self.present(actor)
            || self.is_dead(actor)
        {
            return Vec::new();
        }
        let cands: Vec<FormId> = self
            .coop_companion_lines()
            .lines
            .iter()
            .filter(|(_, l)| speaks_for(self, l, actor) && (l.hires == led.is_none()))
            .map(|(i, _)| *i)
            .collect();
        self.coop_with_leader(leader, |g| {
            cands
                .into_iter()
                .filter(|&i| g.can_say(actor, Some(FormId::PLAYER_REF), i))
                .collect()
        })
    }

    /// `leader` picked `info`, a line of the companion `actor` (module notes): the host
    /// checks it and runs the line as the original does. Returns whether the companion
    /// joined (true) or left the party (false).
    pub fn coop_companion_line(
        &mut self,
        leader: CharacterId,
        actor: FormId,
        info: FormId,
    ) -> Result<bool, Refusal> {
        let line = *self
            .coop_companion_lines()
            .lines
            .get(&info)
            .filter(|l| speaks_for(self, l, actor))
            .ok_or(Refusal::NotACompanionLine)?;
        let led = self.coop_party.leader_of(actor);
        match led {
            Some(l) if l != leader => return Err(Refusal::LedByAnother),
            None if self.is_teammate(actor) => return Err(Refusal::HostsCompanion),
            None if !line.hires => return Err(Refusal::NotYours),
            Some(_) if line.hires => return Err(Refusal::NotYours),
            _ => {}
        }
        if !self.present(actor) || !self.coop_in_reach(leader, actor) {
            return Err(Refusal::OutOfReach);
        }
        let ran = self.coop_with_leader(leader, |g| g.run_info(info, Some(actor), false));
        if let Err(why) = ran {
            return Err(Refusal::Conditions(why));
        }
        let joined = self.is_teammate(actor);
        if line.hires {
            if !joined {
                return Err(Refusal::NotHired);
            }
            self.coop_party.claim(actor, leader)?;
            tracing::info!(
                "co-op companions: {} joins character {leader:016x}'s party",
                self.data.name(actor)
            );
            Ok(true)
        } else {
            if !joined {
                self.coop_party.release(actor);
                tracing::info!(
                    "co-op companions: {} leaves character {leader:016x}'s party",
                    self.data.name(actor)
                );
            }
            Ok(joined)
        }
    }

    /// `leader` gave its companion `actor` a wheel command (`Command::id`) that a guest
    /// may give ([`GUEST_COMMANDS`]).
    pub fn coop_wheel_command(
        &mut self,
        leader: CharacterId,
        actor: FormId,
        command: u8,
    ) -> Result<(), Refusal> {
        use crate::companion_wheel::Command;
        let command = Command::from_id(usize::from(command))
            .filter(|c| GUEST_COMMANDS.contains(c))
            .ok_or(Refusal::NoSuchCommand)?;
        if self.coop_party.leader_of(actor) != Some(leader) {
            return Err(Refusal::NotYours);
        }
        if !self.present(actor) {
            return Err(Refusal::OutOfReach);
        }
        // Whoever is asked to wait by its leader is not held by the leader's absence.
        self.coop_with_leader(leader, |g| g.wheel_command_on(actor, command))
            .map_err(Refusal::Conditions)?;
        if command == Command::StayFollow {
            self.coop_party.set_held(actor, false);
        }
        Ok(())
    }

    /// The companion's own fire line that sends it home: the line of `actor` with a
    /// `SetPlayerTeammate 0` and a move to a marker, the first whose conditions hold now,
    /// else the first; failing any, a line that only fires it.
    pub fn dismissal_line(&mut self, actor: FormId, leader: CharacterId) -> Option<FormId> {
        let mut cands: Vec<(FormId, Line)> = self
            .coop_companion_lines()
            .lines
            .iter()
            .filter(|(_, l)| !l.hires && speaks_for(self, l, actor))
            .map(|(i, l)| (*i, *l))
            .collect();
        cands.sort_by_key(|(i, l)| (!l.home, i.0));
        let passing = self.coop_with_leader(leader, |g| {
            cands
                .iter()
                .find(|(i, _)| g.can_say(actor, Some(FormId::PLAYER_REF), *i))
                .map(|(i, _)| *i)
        });
        passing.or_else(|| cands.first().map(|(i, _)| *i))
    }

    /// The party's follow perks: those the host holds from its scripts (the hire scripts
    /// give them to "the player" whoever leads), for the guests to hold too.
    pub fn coop_party_perk_list(&self) -> Vec<FormId> {
        crate::coop_perks::companion_perks(self)
    }

    /// The companions' wheel switches as the host holds them, for a guest's wheel.
    pub fn coop_led_flags(&self, actor: FormId) -> u8 {
        use crate::companion_wheel::var;
        let on = |n: &str| self.ref_var_named(actor, n).is_some_and(|v| v != 0.0);
        [
            (var::WAITING, flags::WAITING),
            (var::AGGRESSIVE, flags::AGGRESSIVE),
            (var::FOLLOWING_LONG, flags::FOLLOWING_LONG),
            (var::RANGED, flags::RANGED),
        ]
        .into_iter()
        .filter(|(n, _)| on(n))
        .fold(0, |m, (_, f)| m | f)
    }

    /// A guest's: the host told it the companions it leads and their switches. The wheel
    /// reads the switches from the companion's own script variables, so they are put there.
    pub fn coop_view_set_led(&mut self, led: BTreeMap<FormId, u8>) {
        use crate::companion_wheel::var;
        for (&actor, &f) in &led {
            for (n, bit) in [
                (var::WAITING, flags::WAITING),
                (var::AGGRESSIVE, flags::AGGRESSIVE),
                (var::FOLLOWING_LONG, flags::FOLLOWING_LONG),
                (var::RANGED, flags::RANGED),
            ] {
                self.set_ref_var_named(actor, n, f64::from(u8::from(f & bit != 0)));
            }
        }
        self.coop_view.led = led;
    }

    /// Set a script variable of a reference by name; false when its script does not
    /// declare it.
    pub fn set_ref_var_named(&mut self, r: FormId, name: &str, value: f64) -> bool {
        let Some((key, script)) = self.instance_of(r) else {
            return false;
        };
        let Some(index) = self.data.script(script).and_then(|c| c.var_index(name)) else {
            return false;
        };
        self.store_raw(key, Some(script), index, Value::Num(value));
        true
    }

    /// The companions' roster moves with time (module notes). `present`: the leaders in the
    /// session now and their stand-ins; `session`: a session is on. Returns the lines for
    /// the log.
    pub fn coop_companions_tick(
        &mut self,
        session: bool,
        present: BTreeMap<CharacterId, FormId>,
    ) -> Vec<String> {
        use crate::companion_wheel::var;
        let now = self.time;
        let dt = self
            .coop_party
            .last_tick
            .map_or(0.0, |t| (now - t).clamp(0.0, 5.0));
        self.coop_party.last_tick = Some(now);
        if self.coop_party.is_empty() && !self.coop_party.in_session && present.is_empty() {
            return Vec::new();
        }
        self.coop_party.stand_ins = present.clone();
        let who: BTreeSet<CharacterId> = present.keys().copied().collect();
        let mut notes = Vec::new();
        for step in self.coop_party.step(dt, session, &who) {
            match step {
                Step::Hold(a) => {
                    let waiting = self
                        .ref_var_named(a, var::WAITING)
                        .is_some_and(|v| v != 0.0);
                    if !waiting {
                        self.set_ref_var_named(a, var::WAITING, 1.0);
                        self.evaluate_package(a);
                    }
                    self.coop_party.set_held(a, !waiting);
                    notes.push(format!(
                        "{} waits: its leader is gone ({LEAVE_GRACE:.0} s)",
                        self.data.name(a)
                    ));
                }
                Step::Resume(a) => {
                    self.set_ref_var_named(a, var::WAITING, 0.0);
                    self.evaluate_package(a);
                    notes.push(format!("{} follows its leader again", self.data.name(a)));
                }
                Step::Dismiss(a) => {
                    let Some(leader) = self.coop_party.leader_of(a) else {
                        continue;
                    };
                    match self.dismissal_line(a, leader) {
                        Some(info) => {
                            let ran =
                                self.coop_with_leader(leader, |g| g.run_info(info, Some(a), true));
                            notes.push(format!(
                                "{} is dismissed: its leader stayed away ({})",
                                self.data.name(a),
                                if ran.is_ok() {
                                    "its own fire line"
                                } else {
                                    "its fire line failed"
                                }
                            ));
                        }
                        None => {
                            self.extra.entry(a).or_default().teammate = false;
                            notes.push(format!("{} is dismissed: its leader stayed away (no fire line: only its teammate state cleared)", self.data.name(a)));
                        }
                    }
                    self.coop_party.release(a);
                }
            }
        }
        // A leader's stand-in that changed space brings the companions that follow it, as
        // the player's door does (`Game::bring_teammates`).
        for (&leader, &stand) in &present {
            let now_in = self.space_of(stand);
            let before = self.coop_party.seen_in.insert(leader, now_in);
            if before.is_some_and(|b| b != now_in) {
                let who: Vec<FormId> = self
                    .coop_party
                    .led_by(leader)
                    .into_iter()
                    .filter(|&a| self.present(a) && !self.told_to_wait(a))
                    .collect();
                for a in self.place_beside(stand, who) {
                    notes.push(format!("{} comes along with its leader", self.data.name(a)));
                }
            }
        }
        notes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOONE: FormId = FormId(0x0010_0001);
    const REX: FormId = FormId(0x0010_0002);
    const A: CharacterId = 0xA;
    const B: CharacterId = 0xB;

    fn here(ids: &[CharacterId]) -> BTreeSet<CharacterId> {
        ids.iter().copied().collect()
    }

    #[test]
    fn a_companion_has_one_leader_and_a_leader_releases_it() {
        let mut r = Roster::default();
        assert_eq!(r.claim(BOONE, A), Ok(()));
        assert_eq!(r.claim(BOONE, A), Ok(()), "again, the same leader");
        assert_eq!(r.claim(BOONE, B), Err(Refusal::LedByAnother));
        assert_eq!(
            (r.leader_of(BOONE), r.led_by(A), r.led_by(B)),
            (Some(A), vec![BOONE], vec![])
        );
        assert!(r.release(BOONE).is_some() && r.release(BOONE).is_none());
        assert_eq!(r.claim(BOONE, B), Ok(()), "free to be led by another");
    }

    #[test]
    fn each_leader_has_its_own_limit_variables() {
        let mut r = Roster::default();
        assert!(r.context_of(A).is_empty(), "nothing hired: all zero");
        r.set_context(A, [("bHumanoidInParty".to_string(), 1.0)].into());
        assert_eq!(r.context_of(A).get("bHumanoidInParty"), Some(&1.0));
        assert!(
            r.context_of(B).is_empty(),
            "another leader's copy is its own"
        );
        // An all-zero copy of a leader with no party is not kept.
        r.set_context(A, [("bHumanoidInParty".to_string(), 0.0)].into());
        assert!(r.is_empty());
    }

    #[test]
    fn a_leader_gone_for_a_moment_comes_back_to_its_companion() {
        let mut r = Roster::default();
        r.claim(BOONE, A).unwrap();
        assert!(
            r.step(1.0, true, &here(&[A])).is_empty(),
            "the leader is there"
        );
        assert_eq!(
            r.step(1.0, true, &here(&[])),
            vec![Step::Hold(BOONE)],
            "gone: it waits"
        );
        assert!(r.step(60.0, true, &here(&[])).is_empty(), "waiting");
        assert!(
            r.step(LEAVE_GRACE - 61.0, true, &here(&[])).is_empty(),
            "just inside the grace"
        );
        assert_eq!(
            r.step(1.0, true, &here(&[A])),
            vec![Step::Resume(BOONE)],
            "back inside the grace: it follows again"
        );
        assert!(r.leads(BOONE));
        assert!(r.step(1.0, true, &here(&[A])).is_empty());
        // Gone again: the grace starts afresh.
        assert_eq!(r.step(1.0, true, &here(&[])), vec![Step::Hold(BOONE)]);
        assert!(r.step(LEAVE_GRACE - 1.0, true, &here(&[])).is_empty());
    }

    #[test]
    fn a_companion_whose_leader_stays_away_is_dismissed_after_the_grace() {
        let mut r = Roster::default();
        r.claim(BOONE, A).unwrap();
        r.claim(REX, B).unwrap();
        assert_eq!(r.step(1.0, true, &here(&[B])), vec![Step::Hold(BOONE)]);
        assert!(r.step(LEAVE_GRACE - 2.0, true, &here(&[B])).is_empty());
        assert_eq!(
            r.step(5.0, true, &here(&[B])),
            vec![Step::Dismiss(BOONE)],
            "past the grace"
        );
        // The host releases it; the other leader's companion is untouched.
        r.release(BOONE);
        assert!(r.step(1.0, true, &here(&[B])).is_empty());
        assert!(r.leads(REX) && !r.leads(BOONE));
    }

    #[test]
    fn every_player_leaving_at_once_keeps_the_companions_tied_for_the_next_session() {
        let mut r = Roster::default();
        r.claim(BOONE, A).unwrap();
        r.step(1.0, true, &here(&[A]));
        // The guest goes, the host closes the lobby soon after.
        assert_eq!(r.step(1.0, true, &here(&[])), vec![Step::Hold(BOONE)]);
        r.step(30.0, true, &here(&[]));
        assert!(
            r.step(1.0, false, &here(&[])).is_empty(),
            "the session is over: nothing counts"
        );
        // Solo play for as long as it takes: still tied, never dismissed.
        for _ in 0..100 {
            assert!(r.step(60.0, false, &here(&[])).is_empty());
        }
        assert!(r.leads(BOONE));
        // The saved roster keeps the link and that it was put to wait, not the timer.
        let saved = serde_json::to_string(&r).unwrap();
        let mut loaded: Roster = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.leader_of(BOONE), Some(A));
        assert!(loaded
            .links()
            .next()
            .is_some_and(|(_, l)| l.held && l.away.is_none()));
        // The next session: the character is back, and the companion follows again.
        assert_eq!(
            loaded.step(1.0, true, &here(&[A])),
            vec![Step::Resume(BOONE)]
        );
        // Had the character not come, the grace would start then, not before.
        let mut other: Roster = serde_json::from_str(&saved).unwrap();
        assert_eq!(other.step(1.0, true, &here(&[B])), vec![Step::Hold(BOONE)]);
        assert!(other.step(LEAVE_GRACE - 2.0, true, &here(&[B])).is_empty());
        assert_eq!(
            other.step(5.0, true, &here(&[B])),
            vec![Step::Dismiss(BOONE)]
        );
    }

    #[test]
    fn an_empty_roster_saves_as_nothing() {
        assert_eq!(serde_json::to_string(&Roster::default()).unwrap(), "{}");
    }
}
