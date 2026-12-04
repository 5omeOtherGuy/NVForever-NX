//! Phase 4 Drivables horse state for the current game session [design].

use std::collections::BTreeMap;

use fnv_script::vm::Value;
use fnv_sim::FormId;

use crate::functions::{Args, Ctx};
use crate::Game;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum HorseCommand {
    #[default]
    Free = 0,
    Follow = 1,
    Wait = 2,
}

/// A registered horse's state, keyed by its placed actor reference.
#[derive(Debug, Clone)]
pub struct HorseState {
    pub player_owned: bool,
    pub command: HorseCommand,
    pub name: Option<String>,
    pub bond: f64,
    /// Speed, endurance and nerve, in that order.
    pub traits: [u8; 3],
    pub stamina: f64,
    pub stamina_enabled: bool,
    pub panicking: bool,
    pub has_tack: bool,
    pub moving: bool,
    pub manure_queued: bool,
}

impl Default for HorseState {
    fn default() -> Self {
        Self {
            player_owned: false,
            command: HorseCommand::Free,
            name: None,
            bond: 0.0,
            traits: [3; 3],
            stamina: 100.0,
            stamina_enabled: true,
            panicking: false,
            has_tack: true,
            moving: false,
            manure_queued: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct DrivablesHorses {
    pub stable: BTreeMap<FormId, HorseState>,
    pub selected: Option<FormId>,
    pub mounted: Option<FormId>,
}

impl DrivablesHorses {
    /// Keep horse state only for dynamic references in the restored world.
    pub(crate) fn for_world(mut self, world: &fnv_sim::World<'_>) -> Self {
        let exists = |id: FormId| !id.is_dynamic() || world.peek(id).is_some_and(|r| !r.deleted());
        self.stable.retain(|&horse, _| exists(horse));
        self.selected = self.selected.filter(|&horse| exists(horse));
        self.mounted = self.mounted.filter(|&horse| exists(horse));
        self
    }

    fn set_command(&mut self, id: FormId, command: HorseCommand) {
        if command == HorseCommand::Follow {
            for (&other, horse) in &mut self.stable {
                if other != id && horse.command == HorseCommand::Follow {
                    horse.command = HorseCommand::Wait;
                }
            }
        }
        self.stable.get_mut(&id).expect("validated horse").command = command;
    }
}

fn registered(game: &Game, id: FormId) -> bool {
    game.drivables_horses.stable.contains_key(&id) && game.def_following(id, |_| false).is_some()
}

fn available(game: &Game, id: FormId) -> bool {
    registered(game, id) && game.world.is_enabled(id).unwrap_or(false) && !game.is_dead(id)
}

fn integer(args: &Args, index: usize) -> Option<i32> {
    let n = args.num(index).ok()?;
    (n.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&n))
        .then_some(n as i32)
}

pub(crate) fn call(game: &mut Game, ctx: &Ctx, args: &Args) -> Result<Value, String> {
    if ctx.opcode == 0x430D {
        let selected = game
            .drivables_horses
            .selected
            .filter(|&id| registered(game, id));
        return Ok(Value::Ref(selected.map_or(0, |id| id.0)));
    }

    let subject = ctx.on.or(ctx.self_ref);
    let mounted = game.drivables_horses.mounted;
    let id = match ctx.opcode {
        0x42EE if args.len() > 1 => args.opt_form(1),
        0x42F9 if !args.is_empty() => args.opt_form(0),
        0x42F9 => ctx
            .on
            .or_else(|| ctx.self_ref.filter(|&id| registered(game, id)).or(mounted)),
        _ => subject,
    };
    let Some(id) = id.filter(|&id| registered(game, id)) else {
        return Ok(match ctx.opcode {
            0x430F | 0x4311..=0x4313 => Value::Num(-1.0),
            _ => Value::ZERO,
        });
    };

    let living_enabled = available(game, id);
    let horses = &mut game.drivables_horses;
    let horse = horses.stable.get_mut(&id).expect("validated horse");
    let value = match ctx.opcode {
        0x430E => Value::bool(true),
        0x430F => Value::Num(f64::from(horse.command as u8)),
        0x4311 => Value::Num(horse.bond),
        0x4312 => {
            let trait_index = integer(args, 0).and_then(|n| usize::try_from(n).ok());
            Value::Num(
                trait_index
                    .and_then(|i| horse.traits.get(i))
                    .map_or(-1.0, |&n| f64::from(n)),
            )
        }
        0x4313 => Value::Num(if horse.stamina_enabled {
            horse.stamina
        } else {
            100.0
        }),
        0x4314 => Value::bool(mounted == Some(id) && horse.panicking),
        0x4310 if living_enabled => {
            let command = match integer(args, 0) {
                Some(0) => HorseCommand::Free,
                Some(1) => HorseCommand::Follow,
                Some(2) => HorseCommand::Wait,
                _ => return Ok(Value::ZERO),
            };
            horses.set_command(id, command);
            Value::bool(true)
        }
        0x4315 if living_enabled && horse.player_owned => {
            let name: String = args
                .str(0)?
                .trim()
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '\''))
                .take(31)
                .collect();
            horse.name = (!name.is_empty()).then_some(name);
            Value::bool(true)
        }
        0x4317 if living_enabled && (ctx.unit.as_ref() == "console" || ctx.unit.starts_with("console|CONS ")) => {
            let percent = args.num(0)?;
            if !percent.is_finite() {
                return Ok(Value::ZERO);
            }
            horse.bond = percent.clamp(0.0, 100.0);
            Value::bool(true)
        }
        0x42EE if living_enabled => {
            let tack = match integer(args, 0) {
                Some(0) => false,
                Some(1) => true,
                _ => return Ok(Value::ZERO),
            };
            horse.has_tack = tack;
            Value::bool(true)
        }
        0x42F9 if living_enabled && !horse.panicking && !horse.moving && !horse.manure_queued => {
            horse.manure_queued = true;
            Value::bool(true)
        }
        _ => Value::ZERO,
    };
    Ok(value)
}
