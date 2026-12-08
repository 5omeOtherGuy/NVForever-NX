//! The editor's panel, drawn with egui on the tool panel (`crate::tool_panel`): the
//! presets, the tabs' sliders, the buttons and the two dialogs. It changes nothing itself:
//! every press and slider is an [`Intent`] for `apply_intents` [design].
//!
//! egui's default dark look for now; the Photo Mode look comes with #6016's shared base.
//! The window has a fixed id, so its translated title does not move it.

use super::{draft, rows, Intent, Modal, PresetEditor, Tab, TABS};
use crate::tone_presets::{PresetCurve, TonePreset, TonePresets};
use crate::tool_panel::ToolPanel;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts};
use fnv_util::words::tr;

const CURVES: [PresetCurve; 4] = [PresetCurve::Default, PresetCurve::TonyMcMapface, PresetCurve::AgX, PresetCurve::BlenderFilmic];

/// A curve as the list shows it: the mode's own (`Default`) in the player's language, the
/// others by their proper names.
fn curve_name(c: PresetCurve) -> &'static str {
    match c {
        PresetCurve::Default => tr("Default"),
        PresetCurve::TonyMcMapface => "Tony McMapface",
        PresetCurve::AgX => "AgX",
        PresetCurve::BlenderFilmic => "Blender Filmic",
    }
}

pub(super) fn draw(mut contexts: EguiContexts, tool: Res<ToolPanel>, mut editor: ResMut<PresetEditor>, presets: Option<Res<TonePresets>>) -> Result {
    let Some(presets) = presets else { return Ok(()) };
    if !tool.ready() {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let linear = crate::lights::linear_tonemap_active();
    let e = &mut *editor;
    let mut out = Vec::new();
    let dirty = presets.is_dirty();
    let active = presets.active_preset_ref();
    let savable = !TonePreset::is_builtin_name(&presets.active);
    egui::Window::new(tr("Visual Preset Editor"))
        .id(egui::Id::new("nvf-preset-editor"))
        .default_pos([40.0, 40.0])
        .default_width(380.0)
        .resizable(false)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(egui::RichText::new(tr("Presets")).strong());
            ui.add_enabled_ui(!dirty, |ui| {
                egui::ScrollArea::vertical().id_salt("presets").max_height(110.0).show(ui, |ui| {
                    for name in presets.names() {
                        let chosen = name.eq_ignore_ascii_case(&presets.active);
                        if ui.selectable_label(chosen, name.as_str()).clicked() && !chosen {
                            out.push(Intent::Pick(name));
                        }
                    }
                });
            })
            .response
            .on_disabled_hover_text(tr("Save or revert first."));
            ui.separator();
            ui.horizontal(|ui| {
                for t in TABS {
                    if ui.selectable_label(e.tab == t, t.label()).clicked() && e.tab != t {
                        out.push(Intent::Tab(t));
                    }
                }
            });
            ui.separator();
            let mut edit = active.clone();
            if e.tab == Tab::Tone {
                egui::ComboBox::from_label(tr("Curve")).selected_text(curve_name(edit.curve)).show_ui(ui, |ui| {
                    for c in CURVES {
                        ui.selectable_value(&mut edit.curve, c, curve_name(c));
                    }
                });
                if edit.curve.held_by_display_mode(linear) {
                    ui.label(tr("Applies under Physical lighting."));
                }
            }
            for row in rows(e.tab) {
                if let Some(h) = row.heading {
                    ui.label(egui::RichText::new(h).strong());
                }
                if let Some((v, (lo, hi))) = draft::field_mut(&mut edit, row.key) {
                    ui.add(egui::Slider::new(v, lo..=hi).text(row.label).clamping(egui::SliderClamping::Always));
                }
            }
            if edit != *active {
                out.push(Intent::Edit(Box::new(edit)));
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(dirty && savable, egui::Button::new(tr("Save"))).clicked() {
                    out.push(Intent::Save);
                }
                if ui.button(tr("Duplicate")).clicked() {
                    out.push(Intent::AskName);
                }
                if ui.add_enabled(presets.draft.is_some(), egui::Button::new(tr("Revert"))).clicked() {
                    out.push(Intent::Revert);
                }
                if ui.button(tr("Close")).clicked() {
                    out.push(Intent::Close);
                }
            });
            if presets.bypassed {
                ui.label(tr("Showing Default"));
            }
            if dirty {
                ui.label(tr("Unsaved changes"));
            }
            if let Some(line) = &e.status {
                ui.label(line.as_str());
            }
        });
    match e.modal {
        Modal::None => {}
        Modal::Name => {
            egui::Modal::new(egui::Id::new("nvf-preset-editor-name")).show(ctx, |ui| {
                ui.label(tr("Name"));
                ui.text_edit_singleline(&mut e.name);
                if let Some(line) = &e.status {
                    ui.label(line.as_str());
                }
                ui.horizontal(|ui| {
                    if ui.button(tr("Save")).clicked() {
                        out.push(Intent::Duplicate(e.name.clone()));
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        out.push(Intent::Back);
                    }
                });
            });
        }
        Modal::CloseAsk => {
            egui::Modal::new(egui::Id::new("nvf-preset-editor-close")).show(ctx, |ui| {
                ui.label(tr("Unsaved changes"));
                ui.horizontal(|ui| {
                    if ui.add_enabled(savable, egui::Button::new(tr("Save"))).clicked() {
                        out.push(Intent::SaveAndClose);
                    }
                    if ui.button(tr("Discard")).clicked() {
                        out.push(Intent::Discard);
                    }
                    if ui.button(tr("Back")).clicked() {
                        out.push(Intent::Back);
                    }
                });
            });
        }
    }
    e.intents.extend(out);
    Ok(())
}
