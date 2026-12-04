//! Phase 2 read-only Drivables queries and session vehicle snapshots [design].
//!
//! Phase 3 (#5745) wires the live gameplay writers for these snapshots.

use std::collections::BTreeMap;

use fnv_script::vm::Value;
use fnv_sim::FormId;

use crate::functions::{Args, Ctx};
use crate::Game;

/// Vehicle type codes documented in the Drivables author guide.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum VehicleType {
    #[default]
    Unknown = 0,
    Road = 1,
    Motorcycle = 2,
    HumanPowered = 3,
    Hover = 4,
    Aircraft = 5,
    Boat = 6,
    LivingMount = 7,
}

/// Latest status supplied for a vehicle reference. Missing telemetry is unavailable.
#[derive(Debug, Clone, Default)]
pub struct VehicleStatus {
    pub vehicle_type: VehicleType,
    pub driver: Option<FormId>,
    /// Passenger seats are one-based and omit the driver and empty seats.
    pub passengers: BTreeMap<u32, FormId>,
    pub speed_mps: Option<f64>,
    pub health: Option<f64>,
    /// Rounded health percentage reported by the vehicle system.
    pub condition_percent: Option<u8>,
    pub fuel_litres: Option<f64>,
    pub fuel_capacity_litres: Option<f64>,
    pub engine_running: bool,
    pub locked: bool,
    pub wrecked: bool,
    pub has_fault: bool,
}

#[derive(Debug, Clone, Default)]
pub struct DrivablesState {
    /// Snapshots keyed by vehicle reference. The producer keeps each actor in one seat.
    pub vehicles: BTreeMap<FormId, VehicleStatus>,
}

impl DrivablesState {
    fn ride_of(&self, actor: FormId) -> Option<(FormId, &VehicleStatus)> {
        self.vehicles.iter().find_map(|(&vehicle, status)| {
            (status.driver == Some(actor) || status.passengers.values().any(|&passenger| passenger == actor))
                .then_some((vehicle, status))
        })
    }
}

fn form_value(form: Option<FormId>) -> Value {
    Value::Ref(form.map_or(0, |form| form.0))
}

/// Read the session snapshot for a Phase 2 status command.
pub(crate) fn query(game: &mut Game, ctx: &Ctx, args: &Args) -> Result<Value, String> {
    let subject = ctx.on.or(ctx.self_ref);
    let state = &game.drivables_status;
    let value = match ctx.opcode {
        0x42E3 => form_value(state.ride_of(FormId::PLAYER_REF).map(|(vehicle, _)| vehicle)),
        0x42FA..=0x42FC | 0x42FE | 0x42FF => {
            let actor = subject.filter(|&actor| actor.0 != 0 &&
                (actor == FormId::PLAYER_REF || game.def_following(actor, |_| false).is_some()));
            let ride = actor.and_then(|actor| state.ride_of(actor));
            match ctx.opcode {
                0x42FA => Value::bool(ride.is_some_and(|(_, v)| v.driver == actor && v.vehicle_type != VehicleType::LivingMount)),
                0x42FB => Value::bool(ride.is_some_and(|(_, v)| v.driver == actor && v.vehicle_type == VehicleType::LivingMount)),
                0x42FC => form_value(ride.map(|(vehicle, _)| vehicle)),
                0x42FE => Value::bool(ride.is_some_and(|(_, v)| v.driver != actor)),
                0x42FF => Value::bool(ride.is_some_and(|(vehicle, _)| args.opt_form(0) == Some(vehicle))),
                _ => unreachable!(),
            }
        }
        _ => {
            let vehicle = match ctx.opcode {
                0x42E4 | 0x42E5 | 0x42F3 if !args.is_empty() => args.opt_form(0),
                _ => subject,
            };
            let status = vehicle.and_then(|vehicle| state.vehicles.get(&vehicle));
            match ctx.opcode {
                0x42E4 => Value::Num(status.and_then(|v| v.health).unwrap_or(-1.0)),
                0x42E5 => Value::Num(status.and_then(|v| v.fuel_litres).unwrap_or(-1.0)),
                0x42F3 => Value::bool(status.is_some_and(|v| v.has_fault)),
                0x42FD => form_value(status.and_then(|v| v.driver)),
                0x4301 => Value::Num(status.map_or(0.0, |v| f64::from(v.vehicle_type as u8))),
                0x4302 => Value::Num(status.map_or(0.0, |v| v.passengers.len() as f64)),
                0x4303 => {
                    let seat = args.int(0).ok().and_then(|seat| u32::try_from(seat).ok()).filter(|&seat| seat > 0);
                    form_value(status.zip(seat).and_then(|(v, seat)| v.passengers.get(&seat).copied()))
                }
                0x4304 => Value::Num(status.and_then(|v| v.speed_mps).unwrap_or(-1.0)),
                0x4305 => Value::bool(status.is_some_and(|v| {
                    v.engine_running && !matches!(v.vehicle_type, VehicleType::HumanPowered | VehicleType::LivingMount)
                })),
                0x4306 => Value::bool(status.is_some_and(|v| v.locked)),
                0x4307 => Value::bool(status.is_some_and(|v| v.driver.is_some() || !v.passengers.is_empty())),
                0x4308 => Value::bool(status.is_some_and(|v| v.wrecked)),
                0x4309 => Value::Num(status.and_then(|v| v.condition_percent).map_or(-1.0, f64::from)),
                0x430A => Value::Num(status.and_then(|v| v.fuel_capacity_litres).unwrap_or(-1.0)),
                _ => unreachable!(),
            }
        }
    };
    Ok(value)
}
