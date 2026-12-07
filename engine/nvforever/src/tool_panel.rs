//! The panel toolkit for live in-game tools (#5831): `bevy_egui`, registered only with
//! `--play`. This is the spike: one empty panel, opened by a test aid, to prove the
//! dependency builds against the patched Bevy crates (`engine/vendor`) and costs nothing
//! while closed.
//!
//! - **Closed costs nothing** [design]: no camera carries an egui context until a tool
//!   opens (`auto_create_primary_context` is off), so bevy_egui's systems and its render
//!   pass find no view to work on. Opening puts the context on the player's camera;
//!   closing takes it off again.
//! - **The close is finished in the render world** [observed: this spike's first run]:
//!   bevy_egui 0.43.1 leaves its `EguiCameraView` on the render world's camera when the
//!   context is taken off the main world's, pointing at a view that is gone, and its
//!   `prepare_egui_transforms_system` then fails every frame. `drop_stale_view` removes it.
//! - **No egui font is shipped** [design]: bevy_egui is built without `default_fonts`
//!   (egui's Ubuntu-Light and Hack). The panel uses the font the vector HUD already
//!   bundles (`nvf_play::vector_font::FONT_BYTES`, Roboto Condensed, Apache-2.0).
//! - **Above the interface** [design]: egui draws after Bevy UI on the same camera
//!   (`UiRenderOrder::EguiAboveBevyUi`, bevy_egui's default).
//! - **Tools draw after it** [design]: a tool's own egui pass runs after [`draw`] and
//!   only once [`ToolPanel::ready`] (the visual preset editor, `crate::preset_editor`).
//! - Test aid `NVF_PLAY_TEST_TOOL_PANEL=<open>,<close>`: seconds on the aids' clock at
//!   which the panel opens and closes, with a placeholder window. Logs `tool panel: open`, `tool panel: drawn` (the
//!   first frame egui laid the panel out) and `tool panel: closed`.

use bevy::prelude::*;
use bevy::render::{Extract, ExtractSchedule, RenderApp};
use bevy_egui::render::EguiCameraView;
use bevy_egui::{egui, EguiContexts, EguiGlobalSettings, EguiPlugin, EguiPrimaryContextPass, PrimaryEguiContext};

/// Whether a tool's panel is open. Tools set `open`; the plugin does the rest.
#[derive(Resource, Default)]
pub struct ToolPanel {
    pub open: bool,
    /// The camera carrying the egui context while open.
    on: Option<Entity>,
    /// Passes drawn since it opened (the first only installs the font).
    passes: u32,
}

impl ToolPanel {
    /// The panel is on a camera and its font is in: a tool may lay out text.
    pub fn ready(&self) -> bool {
        self.on.is_some() && self.passes >= 2
    }
}

/// `NVF_PLAY_TEST_TOOL_PANEL`: when to open and close, in seconds.
#[derive(Resource)]
pub(crate) struct PanelAid {
    open: f32,
    close: f32,
}

fn parse_aid(v: &str) -> Result<PanelAid, String> {
    let (open, close) = v.split_once(',').ok_or("want <open>,<close> in seconds")?;
    let num = |s: &str| s.trim().parse::<f32>().map_err(|e| format!("{s:?}: {e}"));
    let (open, close) = (num(open)?, num(close)?);
    if !(open >= 0.0 && close > open) {
        return Err("want 0 <= open < close".into());
    }
    Ok(PanelAid { open, close })
}

pub struct ToolPanelPlugin;

impl Plugin for ToolPanelPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EguiPlugin::default())
            .insert_resource(EguiGlobalSettings { auto_create_primary_context: false, ..default() })
            .init_resource::<ToolPanel>()
            .add_systems(Update, attach)
            .add_systems(EguiPrimaryContextPass, draw);
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.add_systems(ExtractSchedule, drop_stale_view);
        }
        if let Ok(v) = std::env::var("NVF_PLAY_TEST_TOOL_PANEL") {
            match parse_aid(&v) {
                Ok(aid) => {
                    app.insert_resource(aid).add_systems(Update, run_aid.before(attach));
                }
                Err(why) => warn!("NVF_PLAY_TEST_TOOL_PANEL={v:?} ignored: {why}"),
            }
        }
    }
}

fn run_aid(aid: Res<PanelAid>, time: nvf_play::pause::AidTime, mut panel: ResMut<ToolPanel>) {
    let now = time.elapsed_secs();
    let want = now >= aid.open && now < aid.close;
    if panel.open != want {
        panel.open = want;
    }
}

/// Puts the egui context on the player's camera while a panel is open and takes it off
/// when it closes, so a game with no tool open runs no egui at all.
pub(crate) fn attach(mut commands: Commands, mut panel: ResMut<ToolPanel>, cams: Query<Entity, With<nvf_play::PlayerCamera>>) {
    match (panel.open, panel.on) {
        (true, None) => {
            let Ok(cam) = cams.single() else { return };
            commands.entity(cam).insert(PrimaryEguiContext);
            panel.on = Some(cam);
            panel.passes = 0;
            info!("tool panel: open");
        }
        (false, Some(cam)) => {
            if let Ok(mut e) = commands.get_entity(cam) {
                e.remove_with_requires::<PrimaryEguiContext>();
            }
            panel.on = None;
            info!("tool panel: closed");
        }
        _ => {}
    }
}

/// With no panel open, takes bevy_egui's view link off the render world's cameras (it
/// would point at a view that no longer exists; module notes).
fn drop_stale_view(mut commands: Commands, panel: Extract<Res<ToolPanel>>, linked: Query<Entity, With<EguiCameraView>>) {
    if panel.on.is_some() {
        return;
    }
    for cam in &linked {
        commands.entity(cam).remove::<EguiCameraView>();
    }
}

fn fonts() -> egui::FontDefinitions {
    let mut f = egui::FontDefinitions::empty();
    f.font_data.insert("nvf".into(), std::sync::Arc::new(egui::FontData::from_static(nvf_play::vector_font::FONT_BYTES)));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        f.families.insert(family, vec!["nvf".into()]);
    }
    f
}

pub(crate) fn draw(mut contexts: EguiContexts, mut panel: ResMut<ToolPanel>, aid: Option<Res<PanelAid>>) -> Result {
    let ctx = contexts.ctx_mut()?;
    panel.passes += 1;
    if panel.passes == 1 {
        // New fonts take effect at the start of the next pass; nothing with text is laid
        // out before then.
        ctx.set_fonts(fonts());
        return Ok(());
    }
    // The placeholder only for the aid's own opening; a tool draws its own window.
    if aid.is_some() {
        egui::Window::new("NVForever tools").default_pos([40.0, 40.0]).show(ctx, |ui| {
            ui.label("bevy_egui spike (#5831)");
        });
    }
    if panel.passes == 2 {
        info!("tool panel: drawn");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aid_reads_open_and_close() {
        let a = parse_aid("3, 6.5").unwrap();
        assert_eq!((a.open, a.close), (3.0, 6.5));
        assert!(parse_aid("3").is_err());
        assert!(parse_aid("6,3").is_err());
        assert!(parse_aid("-1,3").is_err());
        assert!(parse_aid("a,3").is_err());
    }

    #[test]
    fn the_panel_font_is_the_bundled_one_only() {
        let f = fonts();
        assert_eq!(f.font_data.len(), 1);
        assert_eq!(f.families[&egui::FontFamily::Proportional], vec!["nvf".to_string()]);
        assert_eq!(f.families[&egui::FontFamily::Monospace], vec!["nvf".to_string()]);
    }
}
