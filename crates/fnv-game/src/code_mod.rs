use crate::game::Game;
use fnv_sim::FormId;
use std::collections::{BTreeMap, VecDeque};

pub const MAX_EVENTS_PER_STAGE: usize = 1024;
// Each lifecycle kind and the frame tick has a dedicated delivery slot.
pub const MAX_LIFECYCLE_EVENTS_PER_STAGE: usize = 3;
pub const MAX_QUEUED_GAMEPLAY_EVENTS: usize =
    MAX_EVENTS_PER_STAGE - MAX_LIFECYCLE_EVENTS_PER_STAGE - 1;
pub const MAX_PENDING_BOXES_PER_MOD: usize = 8;
pub const MAX_UI_TEXT_BYTES: usize = 4096;
pub const MAX_UI_BUTTONS: usize = 8;
pub const MAX_UI_BUTTON_BYTES: usize = 256;

#[derive(Clone, Copy, Debug)]
pub enum Event {
    GameLoaded,
    NewGame,
    BeforeSave,
    Cell {
        cell: FormId,
        attached: bool,
    },
    Ref3d {
        reference: FormId,
        loaded: bool,
    },
    Equip {
        actor: FormId,
        item: FormId,
        equipped: bool,
    },
    Item {
        holder: FormId,
        item: FormId,
        count: i32,
        from: Option<FormId>,
    },
    Hit {
        target: FormId,
        info: Hit,
    },
    Death {
        actor: FormId,
        killer: Option<FormId>,
    },
    Activate {
        target: FormId,
        by: FormId,
    },
    Combat {
        actor: FormId,
        target: Option<FormId>,
        started: bool,
    },
    QuestStage {
        quest: FormId,
        stage: u16,
    },
    Menu {
        code: u16,
        open: bool,
    },
    BoxAnswer {
        instance_id: u64,
        id: u32,
        button: u32,
    },
    Tick(f32),
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub attacker: Option<FormId>,
    pub weapon: Option<FormId>,
    pub projectile: Option<FormId>,
    pub damage: f32,
    pub body_part: Option<&'static str>,
    pub critical: bool,
    pub sneak: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Hook {
    Damage {
        target: FormId,
        attacker: Option<FormId>,
        weapon: Option<FormId>,
    },
    HitChance {
        target: FormId,
        weapon: FormId,
    },
    BarterPrice {
        vendor: FormId,
        item: FormId,
        buying: bool,
    },
    XpReward {
        source: u32,
    },
    LootRoll {
        holder: FormId,
        list: FormId,
    },
    FallDamage {
        actor: FormId,
    },
}

#[derive(Default)]
pub(crate) struct State {
    events: VecDeque<Event>,
    lifecycle: VecDeque<Event>,
    pub(crate) boxes: BTreeMap<u64, PendingBox>,
    unanswered_boxes: usize,
    next_box: u32,
}

pub(crate) struct PendingBox {
    instance_id: u64,
    id: u32,
    answered: bool,
}

impl State {
    fn gameplay_slot_available(&self) -> bool {
        self.events.len() + self.unanswered_boxes < MAX_QUEUED_GAMEPLAY_EVENTS
    }

    pub(crate) fn reserve_box(&mut self, instance_id: u64, serial: u64) -> Option<u32> {
        if !self.gameplay_slot_available() {
            return None;
        }
        let pending = self
            .boxes
            .values()
            .filter(|entry| entry.instance_id == instance_id && !entry.answered)
            .count();
        let answered = self
            .events
            .iter()
            .filter(|event| matches!(event, Event::BoxAnswer { instance_id: id, .. } if *id == instance_id))
            .count();
        if pending + answered >= MAX_PENDING_BOXES_PER_MOD {
            return None;
        }
        self.next_box = self.next_box.checked_add(1)?;
        self.boxes.insert(
            serial,
            PendingBox {
                instance_id,
                id: self.next_box,
                answered: false,
            },
        );
        self.unanswered_boxes += 1;
        Some(self.next_box)
    }

    /// Replaces the box's reserved slot with its reply, including on a full queue.
    pub(crate) fn answer_box(&mut self, serial: u64, button: u32) -> bool {
        let Some(entry) = self.boxes.get_mut(&serial) else {
            return false;
        };
        if !entry.answered {
            entry.answered = true;
            self.unanswered_boxes -= 1;
            self.events.push_back(Event::BoxAnswer {
                instance_id: entry.instance_id,
                id: entry.id,
                button,
            });
        }
        true
    }

    pub(crate) fn remove_box(&mut self, serial: u64) {
        if self
            .boxes
            .remove(&serial)
            .is_some_and(|entry| !entry.answered)
        {
            self.unanswered_boxes -= 1;
        }
    }

    pub(crate) fn purge_instance(&mut self, instance_id: u64) -> Vec<u64> {
        self.events.retain(|event| {
            !matches!(event, Event::BoxAnswer { instance_id: id, .. } if *id == instance_id)
        });
        let mut serials = Vec::new();
        self.boxes.retain(|&serial, entry| {
            if entry.instance_id != instance_id {
                return true;
            }
            self.unanswered_boxes -= usize::from(!entry.answered);
            serials.push(serial);
            false
        });
        serials
    }

    fn queue(&mut self, event: Event) {
        match event {
            Event::GameLoaded | Event::NewGame | Event::BeforeSave => {
                let kind = std::mem::discriminant(&event);
                if !self
                    .lifecycle
                    .iter()
                    .any(|queued| std::mem::discriminant(queued) == kind)
                {
                    self.lifecycle.push_back(event);
                }
            }
            // These have their own producers and capacity reservations.
            Event::Tick(_) | Event::BoxAnswer { .. } => {}
            _ if self.gameplay_slot_available() => self.events.push_back(event),
            _ => {}
        }
    }
}

pub fn menu_name(code: u16) -> String {
    fnv_ui::value::MENU_CLASSES
        .iter()
        .find(|(_, id)| *id == code)
        .map_or_else(|| code.to_string(), |(name, _)| (*name).to_owned())
}

impl Game<'_> {
    pub fn queue_code_mod_event(&mut self, event: Event) {
        if let Some(state) = &mut self.code_mod_events {
            state.queue(event);
        }
    }

    pub fn next_code_mod_lifecycle_event(&mut self) -> Option<Event> {
        self.code_mod_events.as_mut()?.lifecycle.pop_front()
    }

    pub fn next_code_mod_event(&mut self) -> Option<Event> {
        self.code_mod_events.as_mut()?.events.pop_front()
    }

    pub fn finish_code_mod_stage(&mut self) {
        if let Some(state) = &mut self.code_mod_events {
            state
                .events
                .retain(|event| matches!(event, Event::BoxAnswer { .. }));
        }
    }

    pub fn run_code_mod_stage(&mut self, dt: Option<f32>) {
        for (reference, loaded) in self.scene.take_code_mod_transitions() {
            self.code_mod_ref_3d(reference, loaded);
        }
        if let Some(runtime) = self.code_mod_runtime.clone() {
            runtime.gameplay_stage(self, dt);
        }
    }

    pub fn code_mod_hook(&mut self, hook: Hook, value: f64) -> f64 {
        self.code_mod_runtime
            .clone()
            .map_or(value, |runtime| runtime.hook(self, hook, value))
    }

    /// Crate-level barter quote for a computed buy or sell price in caps.
    pub fn barter_quote(&mut self, vendor: FormId, item: FormId, buying: bool, caps: f64) -> f64 {
        self.code_mod_hook(
            Hook::BarterPrice {
                vendor,
                item,
                buying,
            },
            caps,
        )
    }

    /// The crate-level landing calculation uses the actor's existing multiplier.
    pub fn landing_damage(&mut self, actor: FormId, damage: f64) -> f64 {
        let base = damage * self.fall_damage_mult(actor);
        self.code_mod_hook(Hook::FallDamage { actor }, base)
    }

    pub fn vats_hit_chance(
        &mut self,
        shot: crate::vats::VatsShot,
        raw: f32,
        max_chance: f32,
    ) -> f32 {
        let perks = self.vats_hit_perks(shot);
        let chance = (perks.apply(f64::from(raw)) as f32)
            .max(0.0)
            .min(max_chance.max(0.0));
        self.code_mod_hook(
            Hook::HitChance {
                target: shot.target,
                weapon: shot.weapon,
            },
            f64::from(chance),
        ) as f32
    }

    /// Called after save state is restored and the session's code mods are attached.
    pub fn code_mod_game_loaded(&mut self) {
        self.queue_code_mod_event(Event::GameLoaded);
        self.run_code_mod_stage(None);
    }

    /// Called on the main gameplay thread immediately before taking the save snapshot.
    pub fn code_mod_before_save(&mut self) {
        self.queue_code_mod_event(Event::BeforeSave);
        self.run_code_mod_stage(None);
    }

    /// Records actual 3D transitions supplied by the scene owner.
    pub fn code_mod_ref_3d(&mut self, reference: FormId, loaded: bool) {
        self.queue_code_mod_event(Event::Ref3d { reference, loaded });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat_style_session_tests::{fixture, game};
    use crate::game::{menus, GameSnapshot};
    use fnv_sim::World;

    #[test]
    fn message_box_save_restore_keeps_the_pipboy_and_any_vanilla_box() {
        let fixture = fixture();
        for vanilla_box in [None, Some(FormId(0x820))] {
            let mut game = game(&fixture);
            game.code_mod_events = Some(State::default());
            game.open_menu(menus::STATS);
            assert!(game
                .code_mod_show_box(1, "Mod message".into(), vec!["OK".into()])
                .is_some());
            if let Some(message) = vanilla_box {
                game.show_box_buttons(message, 2);
            }
            assert_eq!(game.open_menu_code(), Some(menus::MESSAGE));
            assert_eq!(game.pipboy_under_message(), Some(menus::STATS));

            let bytes = serde_json::to_vec(&game.checked_snapshot().unwrap()).unwrap();
            let snapshot: GameSnapshot = serde_json::from_slice(&bytes).unwrap();
            let expected_menu = Some(vanilla_box.map_or(menus::STATS, |_| menus::MESSAGE));
            let expected_under = vanilla_box.map(|_| menus::STATS);
            assert_eq!(snapshot.menu, expected_menu);
            assert_eq!(snapshot.menu_under, expected_under);
            assert_eq!(snapshot.boxes.as_slice(), vanilla_box.as_slice());
            assert_eq!(snapshot.queued.len(), vanilla_box.as_slice().len());

            let world = World::restore(&fixture.forms, &fixture.refs, &snapshot.sim).unwrap();
            let mut restored = Game::restore(&fixture.data, world, game.cfg, &snapshot).unwrap();
            assert_eq!(restored.open_menu_code(), expected_menu);
            assert_eq!(restored.menu_under, expected_under);
            assert!(restored.menu_open(menus::PIPBOY));
            assert_eq!(restored.boxes.as_slice(), vanilla_box.as_slice());
            if vanilla_box.is_some() {
                assert_eq!(restored.close_menu(), Some(menus::MESSAGE));
                assert_eq!(restored.open_menu_code(), Some(menus::STATS));
                assert_eq!(restored.menu_under, None);
            }
        }
    }

    #[test]
    fn box_slots_bound_gameplay_admission_and_keep_lifecycle_capacity() {
        let mut state = State::default();
        assert_eq!(state.reserve_box(11, 101), Some(1));
        assert_eq!(state.reserve_box(22, 102), Some(2));
        for _ in 0..MAX_EVENTS_PER_STAGE {
            state.queue(Event::Cell {
                cell: FormId(1),
                attached: true,
            });
        }
        assert_eq!(state.events.len(), MAX_QUEUED_GAMEPLAY_EVENTS - 2);
        assert_eq!(state.reserve_box(33, 103), None);
        assert!(state.answer_box(101, 0));
        assert!(state.answer_box(102, 1));
        assert_eq!(state.events.len(), MAX_QUEUED_GAMEPLAY_EVENTS);
        for event in [
            Event::BeforeSave,
            Event::NewGame,
            Event::GameLoaded,
            Event::BeforeSave,
        ] {
            state.queue(event);
        }
        assert_eq!(state.lifecycle.len(), MAX_LIFECYCLE_EVENTS_PER_STAGE);
        assert_eq!(
            state.lifecycle.len() + state.events.len() + 1,
            MAX_EVENTS_PER_STAGE
        );

        assert_eq!(state.purge_instance(11), [101]);
        assert!(matches!(
            state.events.back(),
            Some(Event::BoxAnswer {
                instance_id: 22,
                ..
            })
        ));
        assert_eq!(state.events.len(), MAX_QUEUED_GAMEPLAY_EVENTS - 1);
        assert_eq!(state.reserve_box(33, 103), Some(3));
        assert_eq!(state.purge_instance(33), [103]);
        assert_eq!(state.unanswered_boxes, 0);
    }
}
