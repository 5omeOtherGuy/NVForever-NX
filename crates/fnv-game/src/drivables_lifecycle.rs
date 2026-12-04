//! Phase 3 session-backed lifecycle scaffolding for New Vegas Drivables [design].
//!
//! The Phase 1 (#5738) pack registry supplies registered base identities.
//! Its integration point is `register_base`, which pairs each base with a
//! lifecycle spec. Tests seed specs directly in this standalone draft.

use std::collections::{BTreeMap, BTreeSet};

use fnv_script::vm::{Value, XVal};
use fnv_sim::FormId;

use crate::functions::{Args, Ctx};
use crate::Game;

const PLAYER: FormId = FormId::PLAYER_REF;
const MAX_RESTORE_DISTANCE: f32 = 256.0;

#[derive(Debug, Clone, Copy)]
pub struct VehicleSpec {
    pub max_health: f64,
    pub fuel_capacity: Option<f64>,
    pub tyre_count: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct Restoration {
    pub component: FormId,
    pub repair_skill: u8,
}

#[derive(Debug, Clone)]
pub struct Vehicle {
    spec: VehicleSpec,
    parking_cell: Option<FormId>,
    parking_pos: [f32; 3],
    parking_rot: [f32; 3],
    pub health: f64,
    pub fuel: Option<f64>,
    pub punctured: BTreeSet<u8>,
    pub locked: bool,
    pub fault: String,
    pub restoration: Option<Restoration>,
    pub driver: Option<FormId>,
    pub service_restricted: bool,
    pub recovery_restricted: bool,
}

impl Vehicle {
    fn new(spec: VehicleSpec, cell: Option<FormId>, pos: [f32; 3], rot: [f32; 3]) -> Self {
        Self {
            spec,
            parking_cell: cell,
            parking_pos: pos,
            parking_rot: rot,
            health: spec.max_health,
            fuel: spec.fuel_capacity,
            punctured: BTreeSet::new(),
            locked: false,
            fault: String::new(),
            restoration: None,
            driver: None,
            service_restricted: false,
            recovery_restricted: false,
        }
    }

    pub fn wrecked(&self) -> bool {
        self.health <= 0.0
    }
}

#[derive(Debug, Default)]
pub struct DrivablesLifecycle {
    bases: BTreeMap<FormId, VehicleSpec>,
    vehicles: BTreeMap<FormId, Vehicle>,
}

impl DrivablesLifecycle {
    /// Reconcile the vehicle registry and driver seats with the restored world.
    pub(crate) fn for_world(mut self, world: &fnv_sim::World<'_>) -> Self {
        let exists = |id: FormId| !id.is_dynamic() || world.peek(id).is_some_and(|r| !r.deleted());
        self.vehicles.retain(|&vehicle, state| {
            state.driver = state.driver.filter(|&actor| exists(actor));
            exists(vehicle)
        });
        self
    }

    /// Accept a base from the Phase 1 (#5738) pack registry with its lifecycle
    /// spec. The host connects the registry to this hook during integration.
    pub fn register_base(&mut self, base: FormId, spec: VehicleSpec) -> bool {
        if base.0 == 0 || !spec.max_health.is_finite() || spec.max_health <= 0.0
            || spec.fuel_capacity.is_some_and(|value| !value.is_finite() || value <= 0.0)
            || spec.tyre_count > 6
        {
            return false;
        }
        self.bases.insert(base, spec);
        true
    }

    pub fn vehicle(&self, vehicle: FormId) -> Option<&Vehicle> {
        self.vehicles.get(&vehicle)
    }

    /// Set the session restrictions supplied by the host's race state.
    pub fn set_restrictions(&mut self, vehicle: FormId, service: bool, recovery: bool) -> bool {
        let Some(status) = self.vehicles.get_mut(&vehicle) else { return false };
        status.service_restricted = service;
        status.recovery_restricted = recovery;
        true
    }

    fn driven_by(&self, actor: FormId) -> Option<FormId> {
        self.vehicles.iter().find_map(|(&reference, status)| (status.driver == Some(actor)).then_some(reference))
    }
}

impl Game<'_> {
    fn track_drivable(&mut self, vehicle: FormId) -> bool {
        if !self.present(vehicle) {
            return false;
        }
        if self.drivables_lifecycle.vehicles.contains_key(&vehicle) {
            return true;
        }
        let Ok(reference) = self.world.get(vehicle) else { return false };
        let Some(&spec) = self.drivables_lifecycle.bases.get(&reference.base) else { return false };
        let status = Vehicle::new(spec, reference.cell, reference.pos, reference.rot);
        self.drivables_lifecycle.vehicles.insert(vehicle, status);
        true
    }

    /// Commit a driver's seat for the host or the player-facing mount command.
    pub fn mount_drivable_actor(&mut self, vehicle: FormId, actor: FormId) -> bool {
        if actor == vehicle || !self.present(actor) || self.is_dead(actor)
            || (actor != PLAYER && self.def_following(actor, |_| false).is_none())
            || self.drivables_lifecycle.driven_by(actor).is_some()
            || !self.track_drivable(vehicle)
        {
            return false;
        }
        let status = self.drivables_lifecycle.vehicles.get_mut(&vehicle).unwrap();
        if status.wrecked() || status.locked || !status.fault.is_empty() || status.driver.is_some() {
            return false;
        }
        status.driver = Some(actor);
        self.notify_drivable_seat("Drv:OnMount", "drv:onmount", vehicle, actor);
        true
    }

    /// Release the actor's driver seat and notify after committing the change.
    pub fn dismount_drivable_actor(&mut self, actor: FormId) -> bool {
        let Some(vehicle) = self.drivables_lifecycle.driven_by(actor) else { return false };
        self.drivables_lifecycle.vehicles.get_mut(&vehicle).unwrap().driver = None;
        self.notify_drivable_seat("Drv:OnDismount", "drv:ondismount", vehicle, actor);
        true
    }

    fn notify_drivable_seat(&mut self, name: &str, key: &str, vehicle: FormId, actor: FormId) {
        if self.handled(key) {
            self.dispatch_event(name, vec![XVal::Ref(vehicle.0), XVal::Ref(actor.0)], Some(vehicle));
        }
    }

    fn damage_drivable(&mut self, vehicle: FormId, amount: f64) -> bool {
        let status = self.drivables_lifecycle.vehicles.get_mut(&vehicle).unwrap();
        if amount < 0.0 || status.wrecked() {
            return false;
        }
        status.health = (status.health - amount).clamp(0.0, status.spec.max_health);
        if status.wrecked() {
            let actor = status.driver.take();
            if let Some(actor) = actor {
                self.notify_drivable_seat("Drv:OnDismount", "drv:ondismount", vehicle, actor);
            }
            if self.handled("drv:onvehiclewrecked") {
                self.dispatch_event("Drv:OnVehicleWrecked", vec![XVal::Ref(vehicle.0)], Some(vehicle));
            }
        }
        true
    }

    fn same_drivable_area(&self, a: Option<FormId>, b: Option<FormId>) -> bool {
        let area = |cell: Option<FormId>| cell.map(|c| self.world.placed.world_of(c).unwrap_or(c));
        a.is_some() && area(a) == area(b)
    }

    fn spawn_drivable(&mut self, base: FormId, at: FormId) -> Option<FormId> {
        let spec = *self.drivables_lifecycle.bases.get(&base)?;
        if !self.present(at) || !self.same_drivable_area(self.cell_of(PLAYER), self.cell_of(at)) {
            return None;
        }
        let anchor = self.world.get(at).ok()?;
        let (cell, pos, heading) = (anchor.cell, anchor.pos, anchor.rot[2]);
        let rot = [0.0, 0.0, heading];
        let vehicle = self.create_at(base, cell, pos, rot).ok()?;
        self.drivables_lifecycle.vehicles.insert(vehicle, Vehicle::new(spec, cell, pos, rot));
        Some(vehicle)
    }

    fn recover_drivable(&mut self, vehicle: FormId) -> bool {
        let status = &self.drivables_lifecycle.vehicles[&vehicle];
        if status.recovery_restricted || status.driver.is_some() || status.wrecked() {
            return false;
        }
        let (cell, pos, rot) = (status.parking_cell, status.parking_pos, status.parking_rot);
        let Ok(reference) = self.world.get(vehicle) else { return false };
        (reference.cell, reference.pos, reference.rot) = (cell, pos, rot);
        self.note_relocated(vehicle, cell, pos);
        true
    }

    fn restore_drivable(&mut self, vehicle: FormId) -> bool {
        let status = &self.drivables_lifecycle.vehicles[&vehicle];
        let Some(requirement) = status.restoration else { return false };
        if status.locked || status.driver.is_some() || status.fault.is_empty() {
            return false;
        }
        let Some(reference) = self.world.peek(vehicle) else { return false };
        if !reference.cell.is_some_and(|cell| self.loaded_cells.contains(&cell))
            || !self.same_drivable_area(reference.cell, self.cell_of(PLAYER))
        {
            return false;
        }
        let pos = reference.pos;
        let Ok(player) = self.world.get(PLAYER) else { return false };
        let squared_distance: f32 = player.pos.into_iter().zip(pos).map(|(a, b)| (a - b).powi(2)).sum();
        if !squared_distance.is_finite() || squared_distance > MAX_RESTORE_DISTANCE.powi(2)
            || !crate::functions::actor_value(self, PLAYER, crate::actor_values::REPAIR)
                .is_ok_and(|skill| skill >= f64::from(requirement.repair_skill))
            || self.world.remove_item(PLAYER, requirement.component, 1).ok() != Some(1)
        {
            return false;
        }
        self.drivables_lifecycle.vehicles.get_mut(&vehicle).unwrap().fault.clear();
        true
    }
}

fn target(subject: Option<FormId>, args: &Args, index: usize) -> Option<FormId> {
    if args.len() > index { args.opt_form(index) } else { subject }
}

fn number(args: &Args, index: usize) -> Option<f64> {
    args.num(index).ok().filter(|n| n.is_finite())
}

fn integer(args: &Args, index: usize, min: i32, max: i32) -> Option<i32> {
    number(args, index)
        .filter(|&value| value.fract() == 0.0 && (f64::from(min)..=f64::from(max)).contains(&value))
        .map(|value| value as i32)
}

pub(crate) fn command(game: &mut Game, ctx: &Ctx, args: &Args) -> Result<Value, String> {
    // The author classifies all lifecycle commands as script/console only.
    if ctx.in_condition {
        return Ok(Value::ZERO);
    }
    let subject = ctx.on.or(ctx.self_ref);
    match ctx.opcode {
        0x42E7 => {
            let anchor = target(subject.or(Some(PLAYER)), args, 1);
            let vehicle = args.opt_form(0).zip(anchor).and_then(|(base, at)| game.spawn_drivable(base, at));
            return Ok(Value::Ref(vehicle.map_or(0, |vehicle| vehicle.0)));
        }
        0x42E8 => return Ok(Value::bool(target(subject, args, 0).is_some_and(|vehicle| game.mount_drivable_actor(vehicle, PLAYER)))),
        0x42E9 => return Ok(Value::bool(game.dismount_drivable_actor(PLAYER))),
        _ => {}
    }
    let index = match ctx.opcode {
        0x42E6 | 0x42EB | 0x42EC | 0x42ED | 0x42F2 => 1,
        0x42F4 => 2,
        _ => 0,
    };
    let Some(vehicle) = target(subject, args, index).filter(|&vehicle| game.track_drivable(vehicle)) else {
        return Ok(Value::ZERO);
    };
    let success = match ctx.opcode {
        0x42EA => game.recover_drivable(vehicle),
        0x42EB => number(args, 0).is_some_and(|amount| game.damage_drivable(vehicle, amount)),
        0x42F5 => game.restore_drivable(vehicle),
        _ => mutate_drivable(game, vehicle, ctx.opcode, args),
    };
    Ok(Value::bool(success))
}

fn mutate_drivable(game: &mut Game, vehicle: FormId, opcode: u16, args: &Args) -> bool {
    let restoration = if opcode == 0x42F4 {
        let Some(component) = args.opt_form(0).filter(|&form| game.data.sig(form) == Some(*b"MISC")) else { return false };
        let Some(skill) = integer(args, 1, 0, 100) else { return false };
        Some(Restoration { component, repair_skill: skill as u8 })
    } else {
        None
    };
    let status = game.drivables_lifecycle.vehicles.get_mut(&vehicle).unwrap();
    if matches!(opcode, 0x42E1 | 0x42E2) && status.service_restricted {
        return false;
    }
    match opcode {
        0x42E1 => {
            status.health = status.spec.max_health;
            status.punctured.clear();
        }
        0x42E2 | 0x42E6 => {
            let Some(capacity) = status.spec.fuel_capacity else { return false };
            let amount = if opcode == 0x42E2 { Some(capacity) } else { number(args, 0) };
            let Some(amount) = amount else { return false };
            status.fuel = Some(amount.clamp(0.0, capacity));
        }
        0x42EC => {
            let Some(slot) = integer(args, 0, -1, i32::from(status.spec.tyre_count) - 1) else { return false };
            if status.spec.tyre_count == 0 {
                return false;
            }
            if slot == -1 {
                status.punctured.extend(0..status.spec.tyre_count);
            } else {
                status.punctured.insert(slot as u8);
            }
        }
        0x42ED => {
            let Some(locked) = integer(args, 0, 0, 1) else { return false };
            status.locked = locked == 1;
        }
        0x42F2 => {
            let Some(reason) = args.peek_str(0) else { return false };
            reason.clone_into(&mut status.fault);
        }
        0x42F4 => status.restoration = restoration,
        _ => unreachable!(),
    }
    true
}
