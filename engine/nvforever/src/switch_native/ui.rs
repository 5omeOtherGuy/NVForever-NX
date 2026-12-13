//! Native deko3d 2D UI & Text extractor reading Bevy's Main-World `UiStack`, `ComputedNode`,
//! `UiGlobalTransform`, `CalculatedClip`, `BackgroundColor`, `BorderColor`, `ImageNode`, and
//! `TextLayoutInfo` / `FontAtlas`. Supports both the primary swapchain (HUD, Main Menu, Loading
//! Screen, Pause, Dialogue, Inventory) and offscreen `RenderTarget::Image` cameras (Pip-Boy,
//! Terminal, Projected UI).

use std::collections::HashMap;

use bevy::camera::RenderTarget;
use bevy::math::Affine2;
use bevy::prelude::*;
use bevy::text::{ComputedTextBlock, TextColor, TextLayoutInfo};
use bevy::ui::{
    BackgroundColor, BorderColor, CalculatedClip, ComputedNode, ComputedUiTargetCamera,
    UiGlobalTransform, UiStack,
};

use nvf_switch_render::types::{
    UiBatch, UiVertex, MAX_RTTS, SAMP_UI_LINEAR, SAMP_UI_NEAREST, TEX_WHITE,
};
use nvf_switch_render::{FramePacket, RttPassOwned};

use super::assets::GpuAssets;

struct TargetBuffer {
    rtt_slot: Option<u32>,
    width: u32,
    height: u32,
    clear_color: [f32; 4],
    vertices: Vec<UiVertex>,
    batches: Vec<UiBatch>,
}

impl TargetBuffer {
    fn push_quad(
        &mut self,
        affine: Affine2,
        min: Vec2,
        max: Vec2,
        uv_min: Vec2,
        uv_max: Vec2,
        color: [u8; 4],
        mode: f32,
        tex_id: u32,
        sampler_id: u32,
        scissor: [i32; 4],
    ) {
        if color[3] == 0 || (max.x - min.x).abs() < 0.01 || (max.y - min.y).abs() < 0.01 {
            return;
        }
        let p0 = affine.transform_point2(Vec2::new(min.x, min.y));
        let p1 = affine.transform_point2(Vec2::new(max.x, min.y));
        let p2 = affine.transform_point2(Vec2::new(max.x, max.y));
        let p3 = affine.transform_point2(Vec2::new(min.x, max.y));

        let first = self.vertices.len() as u32;
        let extra = [mode, 0.0, 0.0, 0.0];
        let v0 = UiVertex { pos: [p0.x, p0.y], uv: [uv_min.x, uv_min.y], col: color, extra };
        let v1 = UiVertex { pos: [p1.x, p1.y], uv: [uv_max.x, uv_min.y], col: color, extra };
        let v2 = UiVertex { pos: [p2.x, p2.y], uv: [uv_max.x, uv_max.y], col: color, extra };
        let v3 = UiVertex { pos: [p3.x, p3.y], uv: [uv_min.x, uv_max.y], col: color, extra };
        self.vertices.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);

        if let Some(last) = self.batches.last_mut() {
            if last.tex_id == tex_id
                && last.sampler_id == sampler_id
                && last.scissor_x == scissor[0]
                && last.scissor_y == scissor[1]
                && last.scissor_w == scissor[2] as u32
                && last.scissor_h == scissor[3] as u32
                && last.first_vertex + last.vertex_count == first
            {
                last.vertex_count += 6;
                return;
            }
        }
        self.batches.push(UiBatch {
            tex_id,
            sampler_id,
            first_vertex: first,
            vertex_count: 6,
            scissor_x: scissor[0],
            scissor_y: scissor[1],
            scissor_w: scissor[2].max(0) as u32,
            scissor_h: scissor[3].max(0) as u32,
        });
    }
}

#[inline]
fn color_to_srgb_u8(c: Color) -> [u8; 4] {
    let s = c.to_srgba();
    [
        (s.red.clamp(0.0, 1.0) * 255.0).round() as u8,
        (s.green.clamp(0.0, 1.0) * 255.0).round() as u8,
        (s.blue.clamp(0.0, 1.0) * 255.0).round() as u8,
        (s.alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn compute_scissor(clip: Option<&CalculatedClip>, target_w: u32, target_h: u32) -> Option<[i32; 4]> {
    let mut x0 = 0.0f32;
    let mut y0 = 0.0f32;
    let mut x1 = target_w as f32;
    let mut y1 = target_h as f32;

    if let Some(c) = clip {
        let rects = c.rects()?;
        for cr in rects {
            let det = cr.world_to_clip_local.matrix2.determinant();
            if det.abs() > 1e-8 {
                let inv = cr.world_to_clip_local.inverse();
                let r = cr.rect;
                let pts = [
                    inv.transform_point2(Vec2::new(r.min.x, r.min.y)),
                    inv.transform_point2(Vec2::new(r.max.x, r.min.y)),
                    inv.transform_point2(Vec2::new(r.max.x, r.max.y)),
                    inv.transform_point2(Vec2::new(r.min.x, r.max.y)),
                ];
                let rx0 = pts.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
                let ry0 = pts.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
                let rx1 = pts.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
                let ry1 = pts.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
                x0 = x0.max(rx0);
                y0 = y0.max(ry0);
                x1 = x1.min(rx1);
                y1 = y1.min(ry1);
            }
        }
    }

    let ix0 = x0.floor().clamp(0.0, target_w as f32) as i32;
    let iy0 = y0.floor().clamp(0.0, target_h as f32) as i32;
    let ix1 = x1.ceil().clamp(0.0, target_w as f32) as i32;
    let iy1 = y1.ceil().clamp(0.0, target_h as f32) as i32;
    if ix1 <= ix0 || iy1 <= iy0 {
        return None;
    }
    Some([ix0, iy0, ix1 - ix0, iy1 - iy0])
}

#[allow(clippy::too_many_arguments)]
pub fn extract_ui(
    swap_w: u32,
    swap_h: u32,
    ui_stack: Option<&UiStack>,
    cameras: &Query<(Entity, &Camera, Option<&RenderTarget>)>,
    ui_nodes: &Query<(
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
        Option<&ComputedUiTargetCamera>,
        Option<&CalculatedClip>,
        Option<&BackgroundColor>,
        Option<&BorderColor>,
        Option<&ImageNode>,
        Option<&TextLayoutInfo>,
        Option<&ComputedTextBlock>,
        Option<&TextShadow>,
    )>,
    text_colors: &Query<&TextColor>,
    atlas_layouts: &Assets<TextureAtlasLayout>,
    images: &mut Assets<Image>,
    gpu_assets: &mut GpuAssets,
    pkt: &mut FramePacket,
    upload_budget: &mut usize,
) {
    let Some(stack) = ui_stack else { return };
    if stack.uinodes.is_empty() {
        return;
    }

    // Map camera entities -> target buffer (primary swapchain vs offscreen UI RTTs).
    let mut cam_targets: HashMap<Entity, usize> = HashMap::new();
    let mut buffers: Vec<TargetBuffer> = Vec::new();
    buffers.push(TargetBuffer {
        rtt_slot: None,
        width: swap_w,
        height: swap_h,
        clear_color: [0.0, 0.0, 0.0, 1.0],
        vertices: Vec::with_capacity(1024),
        batches: Vec::with_capacity(64),
    });

    let mut next_rtt: u32 = 0;
    for (cam_ent, cam, target) in cameras.iter() {
        if !cam.is_active {
            continue;
        }
        match target {
            Some(RenderTarget::Image(img_tgt)) => {
                let img_id = img_tgt.handle.id();
                let slot = if let Some(&existing) = gpu_assets.rtt_images.get(&img_id) {
                    existing - nvf_switch_render::types::TEX_RTT_BASE
                } else if next_rtt < MAX_RTTS {
                    let s = next_rtt;
                    next_rtt += 1;
                    gpu_assets.register_rtt_image(img_id, s);
                    s
                } else {
                    continue;
                };
                let (w, h) = gpu_assets.texture_size(img_id, images).unwrap_or((1024, 768));
                let cc = match cam.clear_color {
                    ClearColorConfig::Custom(c) => {
                        let s = c.to_srgba();
                        [s.red, s.green, s.blue, s.alpha]
                    }
                    _ => [0.0, 0.0, 0.0, 1.0],
                };
                let buf_idx = buffers.len();
                buffers.push(TargetBuffer {
                    rtt_slot: Some(slot),
                    width: w.max(1),
                    height: h.max(1),
                    clear_color: cc,
                    vertices: Vec::with_capacity(512),
                    batches: Vec::with_capacity(32),
                });
                cam_targets.insert(cam_ent, buf_idx);
            }
            _ => {
                cam_targets.insert(cam_ent, 0);
            }
        }
    }

    for &ent in &stack.uinodes {
        let Ok((
            computed,
            gt,
            vis,
            target_cam,
            clip,
            bg,
            border_col,
            img_node,
            text_info,
            text_block,
            text_shadow,
        )) = ui_nodes.get(ent)
        else {
            continue;
        };
        if !vis.get() || computed.is_empty() {
            continue;
        }
        let buf_idx = match target_cam.and_then(|tc| tc.get()) {
            Some(cam_ent) => match cam_targets.get(&cam_ent) {
                Some(&idx) => idx,
                None => continue,
            },
            None => 0,
        };

        let (tw, th) = (buffers[buf_idx].width, buffers[buf_idx].height);
        let Some(scissor) = compute_scissor(clip, tw, th) else {
            continue;
        };

        let affine: Affine2 = (*gt).into();
        let half = computed.size * 0.5;

        // 1. BackgroundColor
        if let Some(bg) = bg {
            let col = color_to_srgb_u8(bg.0);
            if col[3] > 0 {
                buffers[buf_idx].push_quad(
                    affine,
                    -half,
                    half,
                    Vec2::ZERO,
                    Vec2::ONE,
                    col,
                    0.0,
                    TEX_WHITE,
                    SAMP_UI_LINEAR,
                    scissor,
                );
            }
        }

        // 2. BorderColor
        if let Some(bc) = border_col {
            let b = computed.border;
            let b_left = b.min_inset.x;
            let b_top = b.min_inset.y;
            let b_right = b.max_inset.x;
            let b_bottom = b.max_inset.y;
            if b_top > 0.0 {
                buffers[buf_idx].push_quad(
                    affine,
                    Vec2::new(-half.x, -half.y),
                    Vec2::new(half.x, -half.y + b_top),
                    Vec2::ZERO,
                    Vec2::ONE,
                    color_to_srgb_u8(bc.top),
                    0.0,
                    TEX_WHITE,
                    SAMP_UI_LINEAR,
                    scissor,
                );
            }
            if b_bottom > 0.0 {
                buffers[buf_idx].push_quad(
                    affine,
                    Vec2::new(-half.x, half.y - b_bottom),
                    Vec2::new(half.x, half.y),
                    Vec2::ZERO,
                    Vec2::ONE,
                    color_to_srgb_u8(bc.bottom),
                    0.0,
                    TEX_WHITE,
                    SAMP_UI_LINEAR,
                    scissor,
                );
            }
            if b_left > 0.0 {
                buffers[buf_idx].push_quad(
                    affine,
                    Vec2::new(-half.x, -half.y + b_top),
                    Vec2::new(-half.x + b_left, half.y - b_bottom),
                    Vec2::ZERO,
                    Vec2::ONE,
                    color_to_srgb_u8(bc.left),
                    0.0,
                    TEX_WHITE,
                    SAMP_UI_LINEAR,
                    scissor,
                );
            }
            if b_right > 0.0 {
                buffers[buf_idx].push_quad(
                    affine,
                    Vec2::new(half.x - b_right, -half.y + b_top),
                    Vec2::new(half.x, half.y - b_bottom),
                    Vec2::ZERO,
                    Vec2::ONE,
                    color_to_srgb_u8(bc.right),
                    0.0,
                    TEX_WHITE,
                    SAMP_UI_LINEAR,
                    scissor,
                );
            }
        }

        // 3. ImageNode (HUD icons, bitmap .fnt glyphs, loading screens, Bink video frames)
        if let Some(img) = img_node {
            let col = color_to_srgb_u8(img.color);
            if col[3] > 0 {
                let img_id = img.image.id();
                let (tex_id, samp) =
                    gpu_assets.ensure_texture(img_id, TEX_WHITE, images, pkt, upload_budget);
                let (iw, ih) = gpu_assets.texture_size(img_id, images).unwrap_or((1, 1));
                let inv_w = 1.0 / (iw.max(1) as f32);
                let inv_h = 1.0 / (ih.max(1) as f32);

                let mut rect = Rect::new(0.0, 0.0, iw as f32, ih as f32);
                if let Some(atlas) = &img.texture_atlas {
                    if let Some(layout) = atlas_layouts.get(&atlas.layout) {
                        if let Some(ar) = layout.textures.get(atlas.index) {
                            rect = ar.as_rect();
                        }
                    }
                }
                if let Some(sub) = img.rect {
                    let origin = rect.min;
                    rect = Rect::from_corners(origin + sub.min, origin + sub.max);
                }

                let mut u0 = rect.min.x * inv_w;
                let mut v0 = rect.min.y * inv_h;
                let mut u1 = rect.max.x * inv_w;
                let mut v1 = rect.max.y * inv_h;
                if img.flip_x { core::mem::swap(&mut u0, &mut u1); }
                if img.flip_y { core::mem::swap(&mut v0, &mut v1); }

                let mode = if tex_id == TEX_WHITE { 0.0 } else { 1.0 };
                let ui_samp = if samp == SAMP_UI_NEAREST { SAMP_UI_NEAREST } else { SAMP_UI_LINEAR };
                buffers[buf_idx].push_quad(
                    affine,
                    -half,
                    half,
                    Vec2::new(u0, v0),
                    Vec2::new(u1, v1),
                    col,
                    mode,
                    tex_id,
                    ui_samp,
                    scissor,
                );
            }
        }

        // 4. TextLayoutInfo (Bevy vector / FontAtlas glyphs)
        if let (Some(info), Some(block)) = (text_info, text_block) {
            if !info.glyphs.is_empty() {
                let content_origin = computed.content_box().min;
                let text_affine = affine * Affine2::from_translation(content_origin);
                let entities = block.entities();

                // Optional shadow pass first
                if let Some(shadow) = text_shadow {
                    let scol = color_to_srgb_u8(shadow.color);
                    if scol[3] > 0 {
                        let sh_affine = text_affine * Affine2::from_translation(shadow.offset);
                        for g in &info.glyphs {
                            let (tex_id, _) = gpu_assets.ensure_texture(
                                g.atlas_info.texture,
                                TEX_WHITE,
                                images,
                                pkt,
                                upload_budget,
                            );
                            let (aw, ah) = gpu_assets
                                .texture_size(g.atlas_info.texture, images)
                                .unwrap_or((1, 1));
                            let r = g.atlas_info.rect;
                            let size = r.size();
                            let min = g.position - size * 0.5;
                            let max = g.position + size * 0.5;
                            let uv_min = Vec2::new(r.min.x / aw.max(1) as f32, r.min.y / ah.max(1) as f32);
                            let uv_max = Vec2::new(r.max.x / aw.max(1) as f32, r.max.y / ah.max(1) as f32);
                            let mode = if g.atlas_info.is_alpha_mask { 2.0 } else { 1.0 };
                            buffers[buf_idx].push_quad(
                                sh_affine,
                                min,
                                max,
                                uv_min,
                                uv_max,
                                scol,
                                mode,
                                tex_id,
                                SAMP_UI_LINEAR,
                                scissor,
                            );
                        }
                    }
                }

                for g in &info.glyphs {
                    let color = entities
                        .get(g.section_index as usize)
                        .and_then(|e| text_colors.get(e.entity).ok())
                        .map(|tc| color_to_srgb_u8(tc.0))
                        .unwrap_or([255, 255, 255, 255]);
                    if color[3] == 0 {
                        continue;
                    }
                    let (tex_id, _) = gpu_assets.ensure_texture(
                        g.atlas_info.texture,
                        TEX_WHITE,
                        images,
                        pkt,
                        upload_budget,
                    );
                    let (aw, ah) = gpu_assets
                        .texture_size(g.atlas_info.texture, images)
                        .unwrap_or((1, 1));
                    let r = g.atlas_info.rect;
                    let size = r.size();
                    let min = g.position - size * 0.5;
                    let max = g.position + size * 0.5;
                    let uv_min = Vec2::new(r.min.x / aw.max(1) as f32, r.min.y / ah.max(1) as f32);
                    let uv_max = Vec2::new(r.max.x / aw.max(1) as f32, r.max.y / ah.max(1) as f32);
                    let mode = if g.atlas_info.is_alpha_mask { 2.0 } else { 1.0 };
                    buffers[buf_idx].push_quad(
                        text_affine,
                        min,
                        max,
                        uv_min,
                        uv_max,
                        color,
                        mode,
                        tex_id,
                        SAMP_UI_LINEAR,
                        scissor,
                    );
                }
            }
        }
    }

    // Move primary buffer into pkt.ui_* and offscreen buffers into pkt.rtt_passes.
    let mut iter = buffers.into_iter();
    if let Some(primary) = iter.next() {
        pkt.ui_vertices = primary.vertices;
        pkt.ui_batches = primary.batches;
    }
    for rtt in iter {
        if let Some(slot) = rtt.rtt_slot {
            pkt.rtt_passes.push(RttPassOwned {
                rtt_slot: slot,
                width: rtt.width,
                height: rtt.height,
                clear_color: rtt.clear_color,
                vertices: rtt.vertices,
                batches: rtt.batches,
            });
        }
    }
}
