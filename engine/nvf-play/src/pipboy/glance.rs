//! The Pip-Boy glance (NVForever's own [design: in place of the
//! Realtime Pip-Boy Map, Real Time Equipment and Holo Panel mods, which need a script
//! extender and fight the Pip-Boy menus]): the Pip-Boy Glance control (unbound until the
//! player binds it on the Controls tab, `crate::bindings`) raises the arm while the player
//! keeps walking and looking around, with no menu and no pause, and puts it down again.
//! The full Pip-Boy (Tab) stays the menus.
//!
//! - **The arm.** The same first-person clip as the full Pip-Boy (`super::RAISE_CLIP`),
//!   held at [`GLANCE_HOLD`] instead of its `Hit` key, so the screen stays lower in the
//!   view and the world is seen over it [design]; going down it plays on from the
//!   matching point after `Hit` (the way down taken as the way up mirrored, as
//!   [`super::PipBoy::raise`] does). The view is first person while it is up and goes
//!   back to what it was. Attacking or aiming puts it down [design].
//! - **When.** Only while playing: no menu open, the game not paused, a Pip-Boy worn
//!   and the Use Pip-Boy setting on (otherwise there is no arm to raise), and the
//!   NVF Features setting Pip-Boy Glance on. Opening the full Pip-Boy takes the arm over.
//! - **The screen** is the full Pip-Boy's own: two of its pages, drawn by the same code and
//!   with the same tab line, hover boxes and rows. **ITEMS** (heading cards, the list with
//!   its scroll bar, the selected item's picture and figures; the tabs WEAPONS, APPAREL,
//!   AID, MISC, AMMO) over a wrist inventory model to browse, equip, use and drop from while
//!   moving (the inventory menu's own rules, `crate::menu::model::MenuModel`); and **DATA**'s
//!   **World Map** and **Local Map** tabs, the page's own maps (the worldspace's picture with
//!   its markers, the player's arrow and the active quest's markers; indoors the outline of the
//!   place with its doors), drawn by `data::draw_map` from `data::glance_map`: centred on the
//!   player, the view following, the page's own pan and zoom left as they were. It opens on
//!   the World Map outdoors and the Local Map indoors. STATS and DATA's other tabs are not
//!   in the glance [design: they need the menus' own drawing, which runs only with the game
//!   paused].
//! - **Input** [design]: the glance is an input mode. While it is up the pointer is free
//!   (the view does not turn with the mouse; walking and the movement keys go on) and it
//!   holds the game's other controls except those that leave the game or save
//!   ([`crate::bindings::ControlHold::glance_keeps`]), so a click is not an attack and E is
//!   not Activate. The pointer hovers a row (selecting it) or a tab; a click on a row acts
//!   on it as on the ITEMS page (a right click drops), a click on a tab name shows it, Enter
//!   acts on the selected row, the wheel scrolls the list (on a map it zooms), Q and E
//!   (Controls: Glance Tab Left and Right, the glance's own controls, free to share a key
//!   with a game control) and Left/Right change the tab, F2 and F3 show ITEMS and DATA, Up/Down
//!   choose a row. On a controller the D-pad does the same, X equips or uses and Y drops;
//!   while the glance is up those buttons are its own (`crate::bindings::ControlHold`).
//!   A key the player bound to a game control (the arrows to movement, say) is left to that
//!   control. The glance key again puts it down.
//! - Logged: `pipboy glance: up`, `pipboy glance: down`, `pipboy glance: <page> <tab>`,
//!   `pipboy glance: <command> <item>: <status>`.

use super::frame::{Align, Ctx, Kit, MAIN};
use super::{Page, Phase, PipBoy, PipBoyInput, PipBoyScreen, UsePipBoy, CANVAS, CLIP_SECONDS, HOLD_SECONDS};
use crate::bindings::{Control, ControlHold, ControlInput};
use crate::control::{ControlLocks, PlayerControl, Pov};
use crate::interface::{at, pipboy_amber as amber};
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use crate::menu::model::{Category, Command, MenuModel, Side};
use crate::menu::{ActiveMenu, MenuInput};
use crate::sim::SimState;
use crate::{ItemUsed, PlayState, RefChanged};
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_assets::GameData;

/// Where the arm is held while the glance is up, seconds into the raise clip: before the
/// clip's `Hit` (0.333 s, the screen straight before the eye) [design: the screen low and
/// left in the view, the world seen over it; tuned against a reference screenshot,
/// together with the arms' wider view while the glance is up (nvforever `player_body.rs`
/// `GLANCE_FOV`)].
pub const GLANCE_HOLD: f32 = 0.22;

/// The setting's key (`crate::settings`).
pub const SETTING_KEY: &str = "PipBoyGlance";

/// The magnification the glance's map is drawn at for each zoom step, the DATA page's own
/// (`super::data::ZOOM`: 1 to 4) [design: the nearest about the page's closest, the
/// farthest its whole picture at the page's default].
pub const MAGS: [f32; 4] = [1.0, 1.6, 2.5, 4.0];

/// How often the map is gathered and drawn again (it follows the player), seconds.
const MAP_EVERY: f32 = 0.2;
/// How often the wrist inventory is read again while shown, seconds.
const ITEMS_EVERY: f32 = 1.0;
/// The glance's state.
#[derive(Resource, Debug)]
pub struct Glance {
    /// The setting (NVF Features: Pip-Boy Glance).
    pub on: bool,
    pub phase: Phase,
    /// Seconds into the raise clip ([`GLANCE_HOLD`] while up).
    pub clip_time: f32,
    /// The page shown: ITEMS or DATA (its Local Map tab).
    pub page: Page,
    /// The ITEMS page's tab ([`super::items::TABS`]).
    pub items_tab: usize,
    /// Counts what the screen shows changing, so it is drawn again.
    pub rev: u64,
    /// The DATA page's tab shown: 0 Local Map, 1 World Map (the only two the glance has).
    pub data_tab: usize,
    /// The zoom step of each ([`MAGS`]).
    pub zoom: [usize; 2],
    /// Just raised: the DATA page opens on the tab for where the player is (the World Map
    /// outdoors, the Local Map indoors).
    pub fresh: bool,
    /// The view before the glance came up.
    saved_pov: Option<Pov>,
    /// The wrist inventory, while up.
    pub model: Option<MenuModel>,
    /// The last command's result.
    pub status: Option<String>,
    /// The DATA page's map as last gathered ([`gather`]).
    pub(crate) map: Option<super::data::MapShown>,
    /// Seconds since the inventory and the map were last read.
    items_age: f32,
    map_age: f32,
}

impl Default for Glance {
    fn default() -> Self {
        Glance { on: false, phase: Phase::Down, clip_time: 0.0, page: Page::Data, items_tab: 0, rev: 0, data_tab: 1, zoom: [2, 1], fresh: false, map: None, saved_pov: None, model: None, status: None, items_age: 0.0, map_age: f32::MAX }
    }
}

impl Glance {
    /// Whether any of the arm shows.
    pub fn shown(&self) -> bool {
        self.phase != Phase::Down
    }

    /// Up or coming up: the screen takes the keys.
    pub fn open(&self) -> bool {
        matches!(self.phase, Phase::Raising | Phase::Up)
    }

    /// Come up (from as far down as it got).
    pub fn raise(&mut self) {
        match self.phase {
            Phase::Down => (self.phase, self.clip_time) = (Phase::Raising, 0.0),
            Phase::Lowering => (self.phase, self.clip_time) = (Phase::Raising, (2.0 * HOLD_SECONDS - self.clip_time).clamp(0.0, GLANCE_HOLD)),
            Phase::Raising | Phase::Up => {}
        }
    }

    /// Go down: on from the point after `Hit` that mirrors where the arm is.
    pub fn lower(&mut self) {
        if self.open() {
            self.phase = Phase::Lowering;
            self.clip_time = (2.0 * HOLD_SECONDS - self.clip_time).max(HOLD_SECONDS);
        }
    }

    /// Down at once (the full Pip-Boy takes the arm).
    pub fn drop_now(&mut self) {
        (self.phase, self.clip_time) = (Phase::Down, 0.0);
    }

    /// Move the clip on; true when it reached the top or the bottom.
    pub fn advance(&mut self, dt: f32) -> bool {
        match self.phase {
            Phase::Raising => {
                self.clip_time = (self.clip_time + dt).min(GLANCE_HOLD);
                if self.clip_time >= GLANCE_HOLD {
                    self.phase = Phase::Up;
                    return true;
                }
            }
            Phase::Lowering => {
                self.clip_time = (self.clip_time + dt).min(CLIP_SECONDS);
                if self.clip_time >= CLIP_SECONDS {
                    (self.phase, self.clip_time) = (Phase::Down, 0.0);
                    return true;
                }
            }
            Phase::Down | Phase::Up => {}
        }
        false
    }

    /// The inventory category of the tab shown, `None` on the map.
    pub fn category(&self) -> Option<Category> {
        (self.page == Page::Items).then(|| super::items::TABS[self.items_tab.min(4)])
    }

    /// The tab of the page shown, as the tab line numbers it.
    pub fn tab(&self) -> usize {
        if self.page == Page::Items {
            self.items_tab.min(4)
        } else {
            self.data_tab.min(1)
        }
    }

    /// Step the tab (round the ends); the DATA page has two here.
    pub fn step_tab(&mut self, by: i32) {
        if self.page == Page::Items {
            self.items_tab = (self.items_tab as i32 + by).rem_euclid(5) as usize;
        } else {
            self.data_tab = (self.data_tab as i32 + by).rem_euclid(2) as usize;
        }
    }

    /// Take a page or tab the screen was asked for (a click on a tab's name, a key); whether
    /// what is shown changed.
    pub fn apply(&mut self, input: PipBoyInput) -> bool {
        let before = (self.page, self.items_tab, self.data_tab);
        match input {
            PipBoyInput::Page(p @ (Page::Items | Page::Data)) => self.page = p,
            PipBoyInput::Page(Page::Stats) => {}
            PipBoyInput::Tab(t) => {
                if self.page == Page::Items {
                    self.items_tab = t.min(4);
                } else if t <= 1 {
                    self.data_tab = t;
                }
            }
            PipBoyInput::StepTab(by) => self.step_tab(by),
        }
        (self.page, self.items_tab, self.data_tab) != before
    }
}

/// Where the first-person arm's Pip-Boy clip is: the full Pip-Boy's on the arm, else the
/// glance's (nvforever `player_body.rs`).
pub fn arm_clip(pip: &PipBoy, glance: &Glance) -> Option<f32> {
    if pip.on_arm() {
        Some(pip.clip_time)
    } else {
        glance.shown().then_some(glance.clip_time)
    }
}

/// What the glance is doing, as the third-person body shows it (nvforever
/// `pipboy_check.rs`). The full Pip-Boy (Tab) has no check: the body does what it does on
/// main.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Check {
    #[default]
    None,
    /// The glance (`Glance`).
    Glance,
}

impl Check {
    /// This game's player's: the glance, only while it is up or coming up (which needs its
    /// settings row on and its key used, `allowed`).
    pub fn of(glance: &Glance) -> Check {
        if glance.open() {
            Check::Glance
        } else {
            Check::None
        }
    }
}

/// The root of the glance's screen, drawn into the Pip-Boy's image.
#[derive(Component)]
pub struct GlanceRoot;

pub(super) fn setup(app: &mut App) {
    app.init_resource::<Glance>().init_resource::<ControlHold>();
    crate::settings::add_setting(
        app,
        crate::settings::Setting {
            key: SETTING_KEY,
            group: crate::pause::GROUP_MENUS,
            label: "Pip-Boy glance",
            note: "On: the Pip-Boy Glance key (bind it on the Controls tab) raises the arm as you keep moving: the Pip-Boy's own ITEMS page and maps, no pause. The pointer picks, a click or Enter uses, the wheel scrolls, Q and E change tab.",
            switches: "",
            get: |w| w.resource::<Glance>().on,
            set: |w, on| w.resource_mut::<Glance>().on = on,
            slider: None,
        },
    );
}

/// Whether the glance may be up now. A script's Pip-Boy lock holds it as it holds the
/// full Pip-Boy [documented: GECK wiki DisablePlayerControls, PipboyFlag]; a knocked down
/// or dead player has every lock on (`crate::script::ScriptState::locks`), and furniture
/// holding the player ([`crate::furniture::PlayerSeat`]) leaves no arm free [design].
#[allow(clippy::too_many_arguments)]
fn allowed(glance: &Glance, state: PlayState, active: &ActiveMenu, paused: bool, pip: &PipBoy, use_pipboy: &UsePipBoy, wears: bool, control: &PlayerControl, locks: ControlLocks, seated: bool) -> bool {
    glance.on
        && state == PlayState::Playing
        && active.0.is_none()
        && !paused
        && !pip.shown()
        && use_pipboy.on
        && wears
        && control.portrait.is_none()
        && !control.cinematic
        && !locks.pipboy
        && !seated
}

/// The Pip-Boy Glance control raises and lowers the glance; anything that leaves no room for it puts it down. Runs
/// before the full Pip-Boy follows the menus, so the view the glance took is given back
/// first and the full Pip-Boy keeps the player's own.
#[allow(clippy::too_many_arguments)]
pub(super) fn update(
    input: ControlInput,
    time: crate::pause::AidTime,
    state: Res<State<PlayState>>,
    active: Res<ActiveMenu>,
    paused: Res<crate::pause::Paused>,
    pip: Res<PipBoy>,
    use_pipboy: Res<UsePipBoy>,
    sim: Option<Res<SimState>>,
    mut control: ResMut<PlayerControl>,
    mut glance: ResMut<Glance>,
    (locks, seat): (Option<Res<ControlLocks>>, Option<Res<crate::furniture::PlayerSeat>>),
) {
    let locks = locks.as_deref().copied().unwrap_or_default();
    let seated = seat.is_some_and(|s| s.hold.is_some());
    let ok = allowed(&glance, *state.get(), &active, paused.0, &pip, &use_pipboy, sim.as_deref().is_some_and(super::wears_pipboy), &control, locks, seated);
    if glance.shown() && (!ok || active.0.is_some()) {
        // The full Pip-Boy (or another menu) takes over: the arm is gone at once.
        glance.drop_now();
        glance.model = None;
        if let Some(p) = glance.saved_pov.take() {
            control.pov = p;
        }
        info!("pipboy glance: down (it gives way)");
        return;
    }
    let pressed = input.just_pressed(Control::PipBoyGlance);
    if pressed && ok && !glance.open() {
        if glance.phase == Phase::Down {
            glance.saved_pov = Some(control.pov);
        }
        glance.raise();
        control.pov = Pov::First;
        control.orbit = default();
        glance.items_age = f32::MAX;
        glance.map_age = f32::MAX;
        glance.fresh = true;
        glance.rev += 1;
        info!("pipboy glance: up, {} {}", glance.page.title(), glance.page.tabs()[glance.tab()]);
    } else if glance.open() && pressed {
        // Attack, aim and the rest are held while it is up (`ControlHold`): the key again.
        glance.lower();
        info!("pipboy glance: down");
    }
    if glance.advance(time.delta_secs_f64() as f32) && glance.phase == Phase::Down {
        glance.model = None;
        if let Some(p) = glance.saved_pov.take() {
            control.pov = p;
        }
    }
    // The view stays first person while the arm shows (a view switch is turned back).
    if glance.shown() {
        control.pov = Pov::First;
    }
}

/// The controls the glance holds back: the game's, but for walking and the few that leave
/// the game, while it is up; and its own buttons on a controller.
pub(super) fn hold_controls(glance: Res<Glance>, bindings: Res<crate::bindings::Bindings>, mut hold: ResMut<ControlHold>) {
    let want = ControlHold { glance_pad: glance.open() && bindings.device == crate::bindings::InputDevice::Controller, glance: glance.open() };
    if *hold != want {
        *hold = want;
    }
}

/// What the player asks of the glance's screen this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Tab(i32),
    Page(Page),
    Row(i32),
    Use,
    Drop,
}

/// The keyboard's, the mouse's and the controller's asks ([`Ask`]): Q and E (the glance's own
/// controls, [`Control::GlanceTabPrev`] and [`Control::GlanceTabNext`]; they may share a key
/// with a game control, which is held while the glance is up) and the arrows for the
/// tabs, F2 and F3 for the pages, Up and Down for the rows, Enter for use, Backspace or
/// Delete for drop. A key the player bound to a game control (the arrows to movement, say)
/// stays that control's: the glance leaves it alone, so the player does not both walk and
/// switch tabs. The walking keys are never the glance's whatever they are bound to
/// [design].
pub fn asks(keys: &ButtonInput<KeyCode>, mouse: &ButtonInput<MouseButton>, pads: &[&Gamepad], controller: bool, bindings: &crate::bindings::Bindings) -> Vec<Ask> {
    use KeyCode::*;
    let bound: Vec<KeyCode> = bindings.all().filter(|(c, _)| *c != Control::PipBoyGlance && !c.in_glance()).filter_map(|(_, b)| b.key).collect();
    let key = |k: KeyCode| !bound.contains(&k) && keys.just_pressed(k);
    let own = |c: Control| {
        let b = bindings.get(c);
        b.key.is_some_and(|k| keys.just_pressed(k)) || b.mouse.is_some_and(|m| mouse.just_pressed(m))
    };
    let mut out = Vec::new();
    let pad = |b: GamepadButton| controller && pads.iter().any(|g| g.just_pressed(b));
    if own(Control::GlanceTabPrev) || key(ArrowLeft) || pad(GamepadButton::DPadLeft) {
        out.push(Ask::Tab(-1));
    }
    if own(Control::GlanceTabNext) || key(ArrowRight) || pad(GamepadButton::DPadRight) {
        out.push(Ask::Tab(1));
    }
    if key(F2) {
        out.push(Ask::Page(Page::Items));
    }
    if key(F3) {
        out.push(Ask::Page(Page::Data));
    }
    if key(ArrowUp) || pad(GamepadButton::DPadUp) {
        out.push(Ask::Row(-1));
    }
    if key(ArrowDown) || pad(GamepadButton::DPadDown) {
        out.push(Ask::Row(1));
    }
    if key(Enter) || key(NumpadEnter) || pad(GamepadButton::West) {
        out.push(Ask::Use);
    }
    if key(Backspace) || key(Delete) || pad(GamepadButton::North) {
        out.push(Ask::Drop);
    }
    out
}

/// What the wheel does: whole lines scrolled so far, kept as a fraction between frames.
pub fn wheel_steps(carry: &mut f32, events: impl IntoIterator<Item = (MouseScrollUnit, f32)>) -> i32 {
    for (unit, y) in events {
        *carry += match unit {
            MouseScrollUnit::Line => y,
            MouseScrollUnit::Pixel => y / 20.0,
        };
    }
    let whole = carry.trunc();
    *carry -= whole;
    whole as i32
}

/// The commands from the pointer's hovers and clicks on the rows that the glance takes
/// (`MenuInput`, written by the rows' own observers, `super::items`).
pub fn pointer_commands(inputs: impl IntoIterator<Item = Command>) -> Vec<Command> {
    inputs.into_iter().filter(|c| matches!(c, Command::Hover(..) | Command::Select(..) | Command::Drop | Command::DropStack | Command::DropSingle)).collect()
}

/// The glance's keys, pointer and wheel: tabs and pages, rows, use and drop on the wrist
/// inventory (the inventory menu's rules), the map's zoom.
#[allow(clippy::too_many_arguments)]
pub(super) fn keys(
    (keys, mouse): (Res<ButtonInput<KeyCode>>, Res<ButtonInput<MouseButton>>),
    pads: Query<&Gamepad>,
    bindings: Res<crate::bindings::Bindings>,
    time: Res<Time<Real>>,
    (mut wheel, mut menu_in, mut pip_in): (MessageReader<MouseWheel>, MessageReader<MenuInput>, MessageReader<PipBoyInput>),
    mut carry: Local<f32>,
    mut glance: ResMut<Glance>,
    sim: Option<ResMut<SimState>>,
    mut used: MessageWriter<ItemUsed>,
    mut changed: MessageWriter<RefChanged>,
    script: Option<ResMut<crate::script::ScriptState>>,
) {
    let from_wheel = wheel_steps(&mut carry, wheel.read().map(|w| (w.unit, w.y)));
    let pointer = pointer_commands(menu_in.read().map(|m| m.0));
    let clicks: Vec<PipBoyInput> = pip_in.read().copied().collect();
    if !glance.open() {
        *carry = 0.0;
        return;
    }
    let Some(mut sim) = sim else { return };
    let g = &mut *glance;
    let pads: Vec<&Gamepad> = pads.iter().collect();
    let asks = asks(&keys, &mouse, &pads, bindings.device == crate::bindings::InputDevice::Controller, &bindings);
    let dt = time.delta_secs();
    g.items_age += dt;
    let before = (g.page, g.items_tab, g.data_tab);
    let mut script = script.map(|s| s.into_inner());
    let mut inputs = clicks;
    for a in &asks {
        match a {
            Ask::Tab(by) => inputs.push(PipBoyInput::StepTab(*by)),
            Ask::Page(p) => inputs.push(PipBoyInput::Page(*p)),
            _ => {}
        }
    }
    for i in inputs {
        g.apply(i);
    }
    let tab_changed = (g.page, g.items_tab, g.data_tab) != before;
    if tab_changed {
        g.status = None;
        g.rev += 1;
        g.map_age = f32::MAX;
        info!("pipboy glance: {} {}", g.page.title(), g.page.tabs()[g.tab()]);
    }
    let Some(cat) = g.category() else {
        // The map: Up and the wheel up zoom in, Down and the wheel down out.
        let by = asks.iter().map(|a| if let Ask::Row(by) = a { *by } else { 0 }).sum::<i32>() - from_wheel;
        if by != 0 {
            let tab = g.data_tab.min(1);
            g.zoom[tab] = (g.zoom[tab] as i32 + by).clamp(0, MAGS.len() as i32 - 1) as usize;
            g.map_age = f32::MAX;
        }
        return;
    };
    // The wrist inventory: opened when first shown, read again now and then.
    if g.model.is_none() {
        match MenuModel::open_inventory(&mut sim.world) {
            Ok(m) => g.model = Some(m),
            Err(e) => {
                warn_once!("pipboy glance: the inventory cannot be read: {e}");
                return;
            }
        }
        g.items_age = 0.0;
        g.rev += 1;
    }
    let refresh = g.items_age >= ITEMS_EVERY;
    let Some(m) = g.model.as_mut() else { return };
    let mut redraw = false;
    if m.category[Side::Player as usize] != cat || tab_changed {
        m.apply(&mut sim.world, Command::SetCategory(Side::Player, cat));
        redraw = true;
    } else if refresh {
        match m.refresh(&mut sim.world) {
            Ok(()) => redraw = true,
            Err(e) => warn_once!("pipboy glance: the inventory cannot be read again: {e}"),
        }
    }
    let mut commands: Vec<Command> = Vec::new();
    for a in &asks {
        match a {
            Ask::Row(-1) => commands.push(Command::Up),
            Ask::Row(_) => commands.push(Command::Down),
            Ask::Use => commands.push(Command::One),
            Ask::Drop => commands.push(Command::Drop),
            Ask::Tab(_) | Ask::Page(_) => {}
        }
    }
    if from_wheel != 0 {
        commands.push(Command::Scroll(-from_wheel));
    }
    commands.extend(pointer);
    if !commands.is_empty() {
        redraw = true;
    }
    let mut statuses = Vec::new();
    for cmd in commands {
        let item = m.selected_row(Side::Player).map(|r| r.name.clone());
        let done = m.apply(&mut sim.world, cmd);
        if matches!(cmd, Command::One | Command::Drop | Command::DropStack | Command::DropSingle | Command::Select(..)) {
            // A drop asks no "How many?" here: one at a time.
            m.quantity = None;
            let status = m.status.clone().filter(|s| !s.is_empty());
            info!("pipboy glance: {cmd:?} {}: {}", item.as_deref().unwrap_or("nothing"), status.as_deref().unwrap_or("done"));
            statuses.push(status);
        }
        if let Some(it) = done.used {
            used.write(ItemUsed { item: it.0, limb: None });
        }
        if done.power_armor_refused {
            if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                let _ = fnv_game::functions::refuse_power_armor(&mut rt.game);
            }
        }
        let heading = sim.world.peek(FormId::PLAYER_REF).map_or(0.0, |p| p.rot[2]);
        for id in &done.created {
            if let Ok(s) = sim.world.get(*id) {
                s.rot = [0.0, 0.0, heading];
            }
            changed.write(RefChanged::new(id.0));
        }
    }
    if let Some(last) = statuses.pop() {
        g.status = last;
    }
    if redraw {
        g.items_age = 0.0;
        g.rev += 1;
    }
}

// ---- the screen -------------------------------------------------------------------------

/// The game the screen reads besides the inventory.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Reads<'w> {
    kit: ResMut<'w, Kit>,
    data: Option<Res<'w, GameData>>,
    formats: Option<Res<'w, CompressedImageFormatSupport>>,
    glyphs: Res<'w, crate::pad::PadGlyphs>,
    combat: Option<Res<'w, crate::combat::Combat>>,
}

/// The DATA page's map for the glance, gathered a few times a second while the DATA page
/// shows (it follows the player): `data::glance_map`, the page's own gathering.
pub(super) fn gather(mut glance: ResMut<Glance>, data_state: Option<ResMut<super::data::DataState>>, mut game: super::data::Game, mut commands: Commands, mut images: ResMut<Assets<Image>>, time: Res<Time<Real>>) {
    if !glance.shown() {
        glance.map = None;
        return;
    }
    let Some(mut st) = data_state else {
        commands.init_resource::<super::data::DataState>();
        return;
    };
    // The DATA page opens on the map for where the player is.
    if glance.fresh {
        if let Some(inside) = super::data::indoors(&game) {
            glance.fresh = false;
            glance.data_tab = usize::from(!inside);
        }
    }
    glance.map_age += time.delta_secs();
    if glance.page == Page::Data && glance.map_age >= MAP_EVERY {
        glance.map_age = 0.0;
        let tab = glance.data_tab.min(1);
        glance.map = Some(super::data::glance_map(&mut st, &mut game, &mut images, tab == 1, MAGS[glance.zoom[tab]]));
        glance.rev += 1;
    }
}

/// Draw the glance's screen into the Pip-Boy's image while the arm shows (the screen's
/// camera is on then, `super::camera_on`), with the Pip-Boy's own pieces: the ITEMS page's
/// heading, list and item card, and the tab line the pages share; the map's picture a few
/// times a second.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    mut commands: Commands,
    mut glance: ResMut<Glance>,
    screen: Option<Res<PipBoyScreen>>,
    roots: Query<Entity, With<GlanceRoot>>,
    mut reads: Reads,
    (sim, script): (Option<ResMut<SimState>>, Option<ResMut<crate::script::ScriptState>>),
    mut images: ResMut<Assets<Image>>,
    mut shown: Local<Option<(Page, usize, u64)>>,
) {
    let Some(screen) = screen else { return };
    if !glance.shown() {
        for e in &roots {
            commands.entity(e).despawn();
        }
        *shown = None;
        return;
    }
    let view = (glance.page, glance.items_tab * 2 + glance.data_tab, glance.rev);
    if *shown == Some(view) && !roots.is_empty() {
        return;
    }
    for e in &roots {
        commands.entity(e).despawn();
    }
    let (page, tab) = (glance.page, glance.tab());
    let status = glance.status.clone();
    let mut sim = sim;
    let mut script = script;
    let mut c = Ctx::new(&mut reads.kit, reads.data.as_deref(), &mut images, reads.formats.as_deref(), &reads.glyphs);
    let rows = glance.model.as_ref().filter(|_| page == Page::Items).map(|m| super::items::glance_rows(&mut c, m));
    let model = glance.model.as_ref();
    let map = glance.map.as_ref();
    let root = Node { overflow: Overflow::clip(), ..at(0.0, 0.0, CANVAS.x, CANVAS.y) };
    commands.spawn((GlanceRoot, root, UiTargetCamera(screen.camera), Name::new("Pip-Boy glance"))).with_children(|r| {
        match page {
            Page::Data => {
                super::frame::heading(r, &mut c, Page::Data.title(), &[]);
                if let Some(m) = map {
                    super::data::draw_map(r, &mut c, m);
                }
            }
            _ => {
                if let (Some(m), Some((first, heights)), Some(sim)) = (model, rows.as_ref(), sim.as_mut()) {
                    super::items::glance_page(r, &mut c, m, sim.bypass_change_detection(), script.as_mut().map(|s| s.bypass_change_detection()), reads.combat.as_deref(), tab, *first, heights);
                } else {
                    super::frame::heading(r, &mut c, Page::Items.title(), &[]);
                }
            }
        }
        if let Some(s) = status.as_deref() {
            c.text(r, 2, s, MAIN.min.x + 20.0, 600.0, Align::Left, amber(super::frame::TEXT));
        }
        super::frame::tab_line(r, &mut c, page, tab);
    });
    // The model keeps the first row drawn as its scroll position, so a row the pointer
    // picks later does not move the list back (as the full page does).
    if let (Some((first, _)), Some(m)) = (rows, glance.bypass_change_detection().model.as_mut()) {
        m.scroll[Side::Player as usize] = first;
    }
    *shown = Some(view);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script's Pip-Boy lock (DisablePlayerControls; every lock while knocked down) and
    /// furniture holding the player keep the glance down, as they keep the full Pip-Boy shut.
    #[test]
    fn the_glance_stays_down_under_the_pipboy_lock_and_in_furniture() {
        let glance = Glance { on: true, ..Glance::default() };
        let (active, pip, use_pipboy, control) = (ActiveMenu::default(), PipBoy::default(), UsePipBoy::default(), PlayerControl::default());
        let ok = |locks: ControlLocks, seated: bool| allowed(&glance, PlayState::Playing, &active, false, &pip, &use_pipboy, true, &control, locks, seated);
        assert!(ok(ControlLocks::default(), false));
        assert!(!ok(ControlLocks { pipboy: true, ..ControlLocks::default() }, false), "the script's Pip-Boy lock");
        assert!(!ok(ControlLocks::ALL, false), "knocked down: every lock");
        assert!(ok(ControlLocks { movement: true, ..ControlLocks::default() }, false), "a movement lock alone leaves the arm");
        assert!(!ok(ControlLocks::default(), true), "seated in furniture");
        assert!(!allowed(&Glance::default(), PlayState::Playing, &active, false, &pip, &use_pipboy, true, &control, ControlLocks::default(), false), "off by default");
    }

    fn pressed(keys: &[KeyCode]) -> ButtonInput<KeyCode> {
        let mut k = ButtonInput::<KeyCode>::default();
        for key in keys {
            k.press(*key);
        }
        k
    }

    /// A key bound to a game control is that control's, not the glance's.
    #[test]
    fn keys_bound_to_controls_are_left_alone() {
        let keys = pressed(&[KeyCode::ArrowLeft, KeyCode::ArrowUp]);
        let mouse = ButtonInput::<MouseButton>::default();
        let mut b = crate::bindings::Bindings::game_defaults();
        assert_eq!(asks(&keys, &mouse, &[], false, &b), [Ask::Tab(-1), Ask::Row(-1)]);
        b.set(Control::Forward, crate::bindings::Binding { key: Some(KeyCode::ArrowUp), mouse: None });
        assert_eq!(asks(&keys, &mouse, &[], false, &b), [Ask::Tab(-1)], "the arrow walks forward instead");
        b.set(Control::PipBoyGlance, crate::bindings::Binding { key: Some(KeyCode::ArrowLeft), mouse: None });
        assert_eq!(asks(&keys, &mouse, &[], false, &b), [Ask::Tab(-1)], "the glance's own key is not a game control's");
    }

    /// The walking keys, whatever they are bound to, never ask anything of the screen: the
    /// player keeps walking while the glance is up.
    #[test]
    fn the_walking_keys_pass_through() {
        let mouse = ButtonInput::<MouseButton>::default();
        let b = crate::bindings::Bindings::game_defaults();
        let keys = pressed(&[KeyCode::KeyW, KeyCode::KeyA, KeyCode::KeyS, KeyCode::KeyD, KeyCode::ShiftLeft, KeyCode::Space, KeyCode::ControlLeft]);
        assert!(asks(&keys, &mouse, &[], false, &b).is_empty());
        // Rebound to the arrows or to letters the glance has no use for: still the walk's.
        let mut b = b;
        for (c, k) in [(Control::Forward, KeyCode::ArrowUp), (Control::Back, KeyCode::ArrowDown), (Control::SlideLeft, KeyCode::ArrowLeft), (Control::SlideRight, KeyCode::ArrowRight)] {
            b.set(c, crate::bindings::Binding { key: Some(k), mouse: None });
        }
        let keys = pressed(&[KeyCode::ArrowUp, KeyCode::ArrowDown, KeyCode::ArrowLeft, KeyCode::ArrowRight]);
        assert!(asks(&keys, &mouse, &[], false, &b).is_empty());
        // And the glance holds none of the walking controls.
        let hold = ControlHold { glance: true, ..default() };
        for c in [Control::Forward, Control::Back, Control::SlideLeft, Control::SlideRight, Control::Run, Control::CrouchSneak, Control::Jump] {
            assert!(!hold.holds(c, false), "{c:?}");
        }
    }

    /// Q and E are the glance's tab keys, whatever game controls share them (Auto Move, Activate).
    #[test]
    fn q_and_e_change_tab_and_enter_uses() {
        let mouse = ButtonInput::<MouseButton>::default();
        let b = crate::bindings::Bindings::game_defaults();
        assert_eq!(b.get(Control::AutoMove).key, Some(KeyCode::KeyQ));
        assert_eq!(asks(&pressed(&[KeyCode::KeyQ]), &mouse, &[], false, &b), [Ask::Tab(-1)]);
        assert_eq!(asks(&pressed(&[KeyCode::KeyE]), &mouse, &[], false, &b), [Ask::Tab(1)]);
        assert_eq!(asks(&pressed(&[KeyCode::Enter]), &mouse, &[], false, &b), [Ask::Use]);
        assert_eq!(asks(&pressed(&[KeyCode::F2, KeyCode::F3]), &mouse, &[], false, &b), [Ask::Page(Page::Items), Ask::Page(Page::Data)]);
        // Rebound: the new key, not Q.
        let mut b = b;
        b.set(Control::GlanceTabNext, crate::bindings::Binding { key: Some(KeyCode::KeyX), mouse: None });
        assert!(asks(&pressed(&[KeyCode::KeyE]), &mouse, &[], false, &b).is_empty());
        assert_eq!(asks(&pressed(&[KeyCode::KeyX]), &mouse, &[], false, &b), [Ask::Tab(1)]);
        // A mouse button works too.
        b.set(Control::GlanceTabPrev, crate::bindings::Binding { key: None, mouse: Some(MouseButton::Other(5)) });
        let mut m = ButtonInput::<MouseButton>::default();
        m.press(MouseButton::Other(5));
        assert_eq!(asks(&ButtonInput::default(), &m, &[], false, &b), [Ask::Tab(-1)]);
    }

    /// While the glance is up the game's controls but the walk and the few that leave the
    /// game are held, so a click is not an attack and Q and E are not Auto Move and Activate.
    #[test]
    fn the_mode_holds_the_games_other_controls() {
        let up = ControlHold { glance: true, ..default() };
        for c in [Control::Use, Control::Activate, Control::Block, Control::ReadyItem, Control::AutoMove, Control::Rest, Control::Vats, Control::Hotkey1, Control::Grab, Control::LowerWeapon, Control::TogglePov] {
            assert!(up.holds(c, false), "{c:?}");
        }
        for c in [Control::PipBoyGlance, Control::MenuMode, Control::Console, Control::GlanceTabPrev, Control::GlanceTabNext] {
            assert!(!up.holds(c, false), "{c:?}");
        }
        let down = ControlHold::default();
        assert!(!down.holds(Control::Use, false) && !down.holds(Control::AutoMove, false));
    }

    /// Hovering, clicking and a right click on a row come as the full page's commands; nothing
    /// else the menus say is the glance's.
    #[test]
    fn the_pointer_commands_are_the_rows_own() {
        let cmds = [Command::Hover(Side::Player, 3), Command::Select(Side::Player, 3), Command::Drop, Command::Up, Command::One, Command::Scroll(2)];
        assert_eq!(pointer_commands(cmds), [Command::Hover(Side::Player, 3), Command::Select(Side::Player, 3), Command::Drop]);
    }

    #[test]
    fn the_wheel_scrolls_whole_lines_and_keeps_the_rest() {
        let mut carry = 0.0;
        assert_eq!(wheel_steps(&mut carry, [(MouseScrollUnit::Line, 1.0), (MouseScrollUnit::Line, 1.0)]), 2);
        assert_eq!(wheel_steps(&mut carry, [(MouseScrollUnit::Pixel, 10.0)]), 0);
        assert_eq!(wheel_steps(&mut carry, [(MouseScrollUnit::Pixel, 10.0)]), 1);
        assert_eq!(wheel_steps(&mut carry, [(MouseScrollUnit::Line, -1.0)]), -1);
    }

    #[test]
    fn the_glance_holds_lower_than_the_full_raise_and_mirrors_going_down() {
        let mut g = Glance::default();
        g.raise();
        assert_eq!((g.phase, g.clip_time), (Phase::Raising, 0.0));
        assert!(!g.advance(0.1));
        assert!(g.advance(1.0));
        assert_eq!((g.phase, g.clip_time), (Phase::Up, GLANCE_HOLD));
        const { assert!(GLANCE_HOLD < HOLD_SECONDS) };
        g.lower();
        assert_eq!(g.phase, Phase::Lowering);
        assert!((g.clip_time - (2.0 * HOLD_SECONDS - GLANCE_HOLD)).abs() < 1e-6);
        // Raised again on the way down: from the mirrored point, at most the hold.
        g.advance(0.05);
        g.raise();
        assert_eq!(g.phase, Phase::Raising);
        assert!(g.clip_time <= GLANCE_HOLD && g.clip_time > 0.0);
        g.lower();
        assert!(g.advance(10.0));
        assert_eq!((g.phase, g.clip_time), (Phase::Down, 0.0));
        assert!(!g.shown());
        g.lower();
        assert_eq!(g.phase, Phase::Down, "lowering a lowered glance does nothing");
    }

    #[test]
    fn the_arm_follows_the_full_pipboy_first() {
        let mut pip = PipBoy::default();
        let mut g = Glance::default();
        assert_eq!(arm_clip(&pip, &g), None);
        g.raise();
        g.advance(0.1);
        assert_eq!(arm_clip(&pip, &g), Some(0.1));
        pip.raise();
        assert_eq!(arm_clip(&pip, &g), Some(0.0));
        assert_eq!(Check::of(&g), Check::Glance);
    }

    /// The normal Tab Pip-Boy has no check clip and hides no weapon, whatever the glance
    /// setting: only an open glance has one.
    #[test]
    fn the_normal_pipboy_has_no_check() {
        for on in [true, false] {
            let mut pip = PipBoy::default();
            let mut g = Glance { on, ..Glance::default() };
            assert_eq!(Check::of(&g), Check::None, "nothing up");
            pip.raise();
            for _ in 0..3 {
                assert_eq!(Check::of(&g), Check::None, "the full Pip-Boy {:?}, glance row {on}", pip.phase);
                pip.advance(10.0);
            }
            assert!(pip.open());
            pip.lower();
            pip.advance(10.0);
            g.raise();
            assert_eq!(Check::of(&g), Check::Glance, "the glance itself");
        }
    }

    #[test]
    fn the_pages_are_the_full_pipboys_and_their_tabs_step_round() {
        let mut g = Glance::default();
        assert_eq!((g.page, g.category(), g.tab()), (Page::Data, None, 1), "the World Map");
        g.step_tab(1);
        assert_eq!(g.tab(), 0, "the Local Map: the DATA page has two tabs here");
        g.step_tab(1);
        assert_eq!(g.tab(), 1);
        assert!(g.apply(PipBoyInput::Page(Page::Items)));
        assert_eq!(g.category(), Some(Category::Weapons));
        g.step_tab(-1);
        assert_eq!((g.tab(), g.category()), (4, Some(Category::Ammo)));
        g.step_tab(1);
        assert_eq!(g.tab(), 0);
        // A click on a tab's name; the pages the glance has not: STATS, and the DATA tabs but the map.
        assert!(g.apply(PipBoyInput::Tab(3)));
        assert_eq!(g.category(), Some(Category::Misc));
        assert!(!g.apply(PipBoyInput::Page(Page::Stats)));
        assert!(g.apply(PipBoyInput::Page(Page::Data)));
        assert!(!g.apply(PipBoyInput::Tab(2)), "Quests is not in the glance");
        assert!(g.apply(PipBoyInput::Tab(0)));
        assert_eq!(g.tab(), 0);
        assert!(g.apply(PipBoyInput::Page(Page::Items)));
        assert_eq!(g.category(), Some(Category::Misc), "the page remembers its tab");
    }
}
