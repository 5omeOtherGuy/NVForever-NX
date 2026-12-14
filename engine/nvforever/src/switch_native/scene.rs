//! 3D Scene Extraction, Spatial Per-Cell Static Batching, Lighting, Shadows & Materials.
//!
//! Reads directly from Bevy's Main World ECS (`Camera3d`, `Mesh3d`, `GlobalTransform`,
//! `NifMaterial`, `TerrainMaterial`, `BarkMaterial`, `LeafMaterial`, `BillboardMaterial`,
//! `GrassMaterial`, `WaterMaterial`, `SkyMaterial`, `GlowMaterial`, `StandardMaterial`,
//! `SkinnedMesh`, `DirectionalLight`, `PointLight`, `SpotLight`, `DistanceFog`, `ImageSpaceGrade`)
//! and emits a compact, sorted `FramePacket` for direct native deko3d submission.

use std::collections::{HashMap, HashSet};

use bevy::camera::RenderTarget;
use bevy::camera::visibility::RenderLayers;
use bevy::light::{DirectionalLight, GlobalAmbientLight, PointLight, SpotLight};
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::pbr::{DistanceFog, FogFalloff, StandardMaterial};
use bevy::prelude::*;
use bevy::render::render_resource::Face;

use nvf_assets::nif_material::NifMaterial;
use nvf_assets::nif_surface_blend::NifBlendMaterial;
use nvf_switch_render::batch::{build_static_batches, BatchKey, StaticBatchInput};
use nvf_switch_render::pack::{as_bytes, shadow_ortho_matrix, Frustum};
use nvf_switch_render::types::{
    BoneMat, DrawCmd, DrawGpu, FrameUniforms, LightGpu, PassKind, PostGrade, VertexKind,
    CULL_BACK, CULL_FRONT, CULL_NONE, DRAW_FLAG_ADDITIVE, DRAW_FLAG_BARK_WIND,
    DRAW_FLAG_FIRST_PERSON, DRAW_FLAG_FOLIAGE_BILLBOARD, DRAW_FLAG_FOLIAGE_GRASS,
    DRAW_FLAG_FOLIAGE_LEAF, DRAW_FLAG_HAS_EMISSIVE_MAP, DRAW_FLAG_HAS_NORMAL_MAP,
    DRAW_FLAG_NO_FOG, DRAW_FLAG_PIPBOY_SCREEN, DRAW_FLAG_UNLIT, IDENTITY_MAT4, SAMP_WORLD_CLAMP,
    SAMP_WORLD_REPEAT, TEX_BLACK, TEX_FLAT_NORMAL, TEX_WHITE,
};
use nvf_switch_render::{FramePacket, MeshUploadOwned};

use crate::distant_lights::GlowMaterial;
use crate::grass::GrassMaterial;
use crate::imagespace::ImageSpaceGrade;
use crate::sky::{SkyMaterial, SkyState};
use crate::terrain::TerrainMaterial;
use crate::tree::{BarkMaterial, BillboardMaterial, LeafMaterial};
use crate::water::WaterMaterial;

use super::assets::GpuAssets;

const MAX_ACTIVE_LIGHTS: usize = 64;
const MAX_STATIC_BATCH_BUCKETS: usize = 384;
const STATIC_MIN_MERGE: usize = 2;
const MAX_BATCH_UPLOAD_BYTES_PER_FRAME: usize = 12 * 1024 * 1024;
const SHADOW_OFFCAM_RADIUS: f32 = 3200.0;

pub struct MergedBatchGpu {
    pub mesh_id: u32,
    pub index_count: u32,
    pub key: BatchKey,
    pub center: [f32; 3],
    pub radius: f32,
    pub base_color: [f32; 4],
    pub emissive: [f32; 4],
    pub params0: [f32; 4],
}

#[derive(Default)]
pub struct StaticBatchCache {
    pub batches: Vec<MergedBatchGpu>,
    pub batched_entities: HashSet<Entity>,
    pub dynamic_excluded: HashSet<Entity>,
    pub signature: u64,
    pub frames_since_rebuild: u32,
    pub last_nif_count: usize,
    pub last_rebuild_cam: Vec3,
}

#[derive(Default)]
pub struct SceneScratch {
    pub cmds: Vec<DrawCmd>,
    pub gpus: Vec<DrawGpu>,
    pub sort_keys: Vec<(u64, u32)>,
    pub cand_lights: Vec<(f32, LightGpu)>,
}

impl SceneScratch {
    #[inline]
    fn clear(&mut self) {
        self.cmds.clear();
        self.gpus.clear();
        self.sort_keys.clear();
        self.cand_lights.clear();
    }

    #[inline]
    fn push_draw(&mut self, dist: f32, cmd: DrawCmd, gpu: DrawGpu) {
        let idx = self.cmds.len() as u32;
        let pk = cmd.pass_kind as u64;
        let key = if cmd.pass_kind >= PassKind::Blend as u32 {
            // Non-negative f32 bits inverted sort strictly back-to-front (largest dist first).
            let inv_d = (!dist.max(0.0).to_bits()) as u64;
            (pk << 56) | (inv_d << 24)
        } else {
            (pk << 56) | ((cmd.tex_ids[0] as u64 & 0xFFFF) << 40) | ((cmd.mesh_id as u64 & 0xFFFF) << 24)
        };
        self.cmds.push(cmd);
        self.gpus.push(gpu);
        self.sort_keys.push((key, idx));
    }
}

impl StaticBatchCache {
    pub fn clear(&mut self, gpu: &mut GpuAssets, pkt: &mut FramePacket) {
        for b in self.batches.drain(..) {
            gpu.release_mesh_id(b.mesh_id, pkt);
        }
        self.batched_entities.clear();
        self.signature = 0;
    }
}

fn mat4_to_array(m: Mat4) -> [f32; 16] {
    m.to_cols_array()
}

fn cull_from_option(c: Option<Face>) -> u32 {
    match c {
        None => CULL_NONE,
        Some(Face::Front) => CULL_FRONT,
        Some(Face::Back) => CULL_BACK,
    }
}

#[inline]
fn linear_rgb(c: Color) -> [f32; 4] {
    match c {
        Color::LinearRgba(l) => [l.red, l.green, l.blue, l.alpha],
        Color::Srgba(s) if s.red == 1.0 && s.green == 1.0 && s.blue == 1.0 => {
            [1.0, 1.0, 1.0, s.alpha]
        }
        Color::Srgba(s) if s.red == 0.0 && s.green == 0.0 && s.blue == 0.0 => {
            [0.0, 0.0, 0.0, s.alpha]
        }
        other => {
            let l = other.to_linear();
            [l.red, l.green, l.blue, l.alpha]
        }
    }
}

#[inline]
fn transform_sphere(gt: &GlobalTransform, center: [f32; 3], radius: f32) -> ([f32; 3], f32) {
    let aff = gt.affine();
    let wc = aff.transform_point3(Vec3::from_array(center));
    let sx = aff.matrix3.x_axis.length_squared();
    let sy = aff.matrix3.y_axis.length_squared();
    let sz = aff.matrix3.z_axis.length_squared();
    let scale = sx.max(sy).max(sz).sqrt();
    (wc.to_array(), radius * scale)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn extract_scene_3d(
    swap_w: u32,
    swap_h: u32,
    elapsed_sec: f32,
    clear_color: Option<&ClearColor>,
    ambient: Option<&GlobalAmbientLight>,
    sky_state: Option<&SkyState>,
    cameras_3d: &Query<(
        &Camera,
        &GlobalTransform,
        Option<&RenderTarget>,
        Option<&RenderLayers>,
        Option<&DistanceFog>,
        Option<&ImageSpaceGrade>,
    ), With<Camera3d>>,
    sun_q: &Query<(&DirectionalLight, &GlobalTransform)>,
    point_lights: &Query<(&PointLight, &GlobalTransform, &InheritedVisibility)>,
    spot_lights: &Query<(&SpotLight, &GlobalTransform, &InheritedVisibility)>,
    nif_q: &Query<(
        Entity,
        &Mesh3d,
        &MeshMaterial3d<NifMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
        Option<&SkinnedMesh>,
    )>,
    changed_nifs: &Query<
        Entity,
        (
            With<MeshMaterial3d<NifMaterial>>,
            Or<(
                Changed<GlobalTransform>,
                Changed<Mesh3d>,
                Changed<MeshMaterial3d<NifMaterial>>,
                Changed<InheritedVisibility>,
            )>,
        ),
    >,
    nif_blend_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<NifBlendMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    std_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
        Option<&SkinnedMesh>,
    )>,
    terrain_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<TerrainMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    bark_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<BarkMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    leaf_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<LeafMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    billboard_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<BillboardMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    grass_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<GrassMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    water_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<WaterMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    sky_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<SkyMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    glow_q: &Query<(
        &Mesh3d,
        &MeshMaterial3d<GlowMaterial>,
        &GlobalTransform,
        &InheritedVisibility,
        Option<&RenderLayers>,
    )>,
    all_gt: &Query<&GlobalTransform>,
    inv_binds: &Assets<SkinnedMeshInverseBindposes>,
    nif_mats: &Assets<NifMaterial>,
    nif_blend_mats: &Assets<NifBlendMaterial>,
    std_mats: &Assets<StandardMaterial>,
    terrain_mats: &Assets<TerrainMaterial>,
    bark_mats: &Assets<BarkMaterial>,
    leaf_mats: &Assets<LeafMaterial>,
    billboard_mats: &Assets<BillboardMaterial>,
    grass_mats: &Assets<GrassMaterial>,
    water_mats: &Assets<WaterMaterial>,
    sky_mats: &Assets<SkyMaterial>,
    glow_mats: &Assets<GlowMaterial>,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
    gpu_assets: &mut GpuAssets,
    batch_cache: &mut StaticBatchCache,
    scratch: &mut SceneScratch,
    pkt: &mut FramePacket,
    upload_budget: &mut usize,
) -> (usize, usize) {
    scratch.clear();
    // 1. Find the active primary-window 3D camera.
    let active_cam = cameras_3d.iter().find(|(cam, _, target, _, _, _)| {
        cam.is_active && !matches!(target, Some(RenderTarget::Image(_)))
    });
    let Some((cam, cam_gt, _, cam_layers, cam_fog, cam_grade)) = active_cam else {
        pkt.draw_3d = false;
        pkt.clear_color = [0.0, 0.0, 0.0, 1.0];
        return (0, 0);
    };

    let cam_layers = cam_layers.cloned().unwrap_or_default();
    let clip_from_view = cam.clip_from_view();
    let world_from_view = cam_gt.to_matrix();
    let view_from_world = world_from_view.inverse();
    let view_proj = clip_from_view * view_from_world;
    let inv_view_proj = view_proj.inverse();
    let vp_arr = mat4_to_array(view_proj);
    let frustum = Frustum::from_reverse_z_view_proj(&vp_arr);

    let cam_pos = cam_gt.translation();
    let cam_right = cam_gt.right().as_vec3();
    let cam_up = cam_gt.up().as_vec3();
    let cam_fwd = cam_gt.forward().as_vec3();

    pkt.draw_3d = true;
    pkt.clear_color = clear_color
        .map(|c| linear_rgb(c.0))
        .unwrap_or([0.62, 0.72, 0.85, 1.0]);

    // 2. Lighting (exact NVForever display-space lighting contract: light_unit = ~998.6,
    // GlobalAmbientLight.color.alpha < 0 marks display-space lighting where ambient, sun,
    // and point/spot colors are already display-space sRGB values and summed in display space).
    let light_unit = 1.0 / bevy::camera::Exposure::default().exposure();
    let (amb_col, display_lighting) = if let Some(amb) = ambient {
        let l = amb.color.to_linear();
        let is_disp = l.alpha < 0.0;
        let b = (amb.brightness / light_unit).clamp(0.0, 4.0);
        ([l.red * b, l.green * b, l.blue * b, if is_disp { 1.0 } else { 0.0 }], is_disp)
    } else {
        ([0.22, 0.24, 0.28, 1.0], true)
    };

    let mut sun_dir = [0.3f32, 0.85, 0.4, 0.0];
    let mut sun_col = [1.0f32, 0.96, 0.88, 0.0];
    let mut cast_sun_shadows = false;
    if let Some((dl, dgt)) = sun_q.iter().next() {
        let dir_to_sun = (-dgt.forward().as_vec3()).normalize_or_zero();
        let l = dl.color.to_linear();
        let inten = (dl.illuminance / (core::f32::consts::PI * light_unit)).clamp(0.0, 8.0);
        sun_dir = [dir_to_sun.x, dir_to_sun.y, dir_to_sun.z, inten];
        let sky_shadows = sky_state
            .map_or(dl.shadow_maps_enabled, |s| s.shadows && s.interior.is_none() && s.shadow_distance > 0.0);
        cast_sun_shadows = sky_shadows && inten > 0.02 && dir_to_sun.y > 0.05;
        sun_col = [l.red, l.green, l.blue, if cast_sun_shadows { 1.0 } else { 0.0 }];
    }

    // 2-cascade texel-snapped sun shadows (cascade 0: 1600u radius, cascade 1: 6400u radius).
    let shadow_vp0 = shadow_ortho_matrix(
        cam_pos.to_array(),
        cam_fwd.to_array(),
        [sun_dir[0], sun_dir[1], sun_dir[2]],
        1600.0,
        900.0,
        1024.0,
    );
    let shadow_vp1 = shadow_ortho_matrix(
        cam_pos.to_array(),
        cam_fwd.to_array(),
        [sun_dir[0], sun_dir[1], sun_dir[2]],
        6400.0,
        3600.0,
        1024.0,
    );
    pkt.draw_shadows = cast_sun_shadows;

    // 3. DistanceFog (decoding NVForever's FogFalloff::Atmospheric encoding in fog.rs).
    let mut fog_color = [0.62, 0.72, 0.85, 0.0];
    let mut fog_params = [500.0, 40_000.0, 1.0, 1.0];
    let mut emissive_scale = 1.0f32;
    if let Some(fog) = cam_fog {
        let fl = fog.color.to_linear();
        fog_color = [fl.red, fl.green, fl.blue, fl.alpha];
        match fog.falloff {
            FogFalloff::Atmospheric { extinction, inscattering } => {
                fog_params = [extinction.x, extinction.y, extinction.z, inscattering.x];
                if inscattering.y > 0.0 {
                    emissive_scale = inscattering.y;
                }
            }
            FogFalloff::Linear { start, end } => {
                fog_params = [start, end, 1.0, 1.0];
            }
            _ => {}
        }
    }

    // 4. Collect up to 64 nearest visible PointLights & SpotLights.
    // Exact inverse of NVForever's lights::lumens(brightness, unit) = 4 * PI^2 * brightness * unit.
    let lumen_div = 4.0 * core::f32::consts::PI * core::f32::consts::PI * light_unit;
    for (pl, lgt, vis) in point_lights.iter() {
        if !vis.get() || pl.intensity <= 0.0 || pl.range <= 1.0 {
            continue;
        }
        let lp = lgt.translation();
        let dist = lp.distance(cam_pos);
        if dist > pl.range + 9000.0 {
            continue;
        }
        let l = pl.color.to_linear();
        let inten = (pl.intensity / lumen_div).clamp(0.0, 8.0);
        scratch.cand_lights.push((
            dist,
            LightGpu {
                pos_range: [lp.x, lp.y, lp.z, pl.range],
                color_int: [l.red, l.green, l.blue, inten],
                dir_cone: [0.0, -1.0, 0.0, 0.0],
            },
        ));
    }
    for (sl, lgt, vis) in spot_lights.iter() {
        if !vis.get() || sl.intensity <= 0.0 || sl.range <= 1.0 {
            continue;
        }
        let lp = lgt.translation();
        let dist = lp.distance(cam_pos);
        if dist > sl.range + 9000.0 {
            continue;
        }
        let l = sl.color.to_linear();
        let inten = (sl.intensity / lumen_div).clamp(0.0, 8.0);
        let dir = lgt.forward().as_vec3().normalize_or_zero();
        scratch.cand_lights.push((
            dist,
            LightGpu {
                pos_range: [lp.x, lp.y, lp.z, sl.range],
                color_int: [l.red, l.green, l.blue, -inten],
                dir_cone: [dir.x, dir.y, dir.z, sl.outer_angle.cos()],
            },
        ));
    }
    if scratch.cand_lights.len() > MAX_ACTIVE_LIGHTS {
        scratch.cand_lights.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        scratch.cand_lights.truncate(MAX_ACTIVE_LIGHTS);
    }
    for (_, lg) in scratch.cand_lights.drain(..) {
        pkt.lights.push(lg);
    }

    pkt.uniforms = FrameUniforms {
        view_proj: vp_arr,
        inv_view_proj: mat4_to_array(inv_view_proj),
        shadow_vp: [shadow_vp0, shadow_vp1],
        cam_pos: [cam_pos.x, cam_pos.y, cam_pos.z, elapsed_sec],
        cam_right: [cam_right.x, cam_right.y, cam_right.z, 5.0],
        cam_up: [cam_up.x, cam_up.y, cam_up.z, 400_000.0],
        sun_dir,
        sun_color: sun_col,
        ambient_color: amb_col,
        fog_color,
        fog_params,
        shadow_splits: [1600.0, 6400.0, 2.5, emissive_scale],
        viewport: [swap_w as f32, swap_h as f32, 1.0 / swap_w.max(1) as f32, 1.0 / swap_h.max(1) as f32],
        counts: [pkt.lights.len() as u32, 0, 0, 0],
    };

    // 5. ImageSpaceGrade post-process parameters.
    let mut grade = PostGrade::default();
    grade.cinematic = [
        if display_lighting { 0.0 } else { 1.0 },
        1.0, // FXAA on by default
        1.0 / swap_w.max(1) as f32,
        1.0 / swap_h.max(1) as f32,
    ];
    if let Some(ig) = cam_grade {
        grade.bcs = [
            if ig.brightness > 0.0 { ig.brightness } else { 1.0 },
            if ig.contrast > 0.0 { ig.contrast } else { 1.0 },
            ig.saturation,
            1.0,
        ];
        grade.tint = ig.tint.to_array();
        grade.fade = ig.fade.to_array();
        grade.blur = [
            ig.blur,
            ig.radial2.w,
            ig.radial.x,
            if ig.contrast_avg_lum > 0.001 { ig.contrast_avg_lum } else { 0.5 },
        ];
    }
    pkt.post_grade = grade;

    // 6. Gather NifMaterial entities & maintain Spatial Per-Cell Static Batches.
    // Detect any already-batched entity whose transform/mesh/material/visibility changed (e.g., doors,
    // animated props, activators) in O(changed) time; exclude it permanently from static batching and
    // rebuild immediately so dynamic objects never freeze inside a stale static batch.
    let mut batched_mutated = false;
    if !batch_cache.batched_entities.is_empty() {
        for ent in changed_nifs.iter() {
            if batch_cache.batched_entities.contains(&ent) {
                batch_cache.dynamic_excluded.insert(ent);
                batched_mutated = true;
            }
        }
    }

    batch_cache.frames_since_rebuild = batch_cache.frames_since_rebuild.saturating_add(1);
    let total_nif_entities = nif_q.iter().len();
    let count_delta = total_nif_entities.abs_diff(batch_cache.last_nif_count);
    let cam_moved_far = batch_cache.last_rebuild_cam.distance_squared(cam_pos) > (768.0 * 768.0);
    let cell_shifted = (total_nif_entities == 0 && !batch_cache.batches.is_empty())
        || (batch_cache.last_nif_count > 32 && count_delta * 4 >= batch_cache.last_nif_count);
    if cell_shifted {
        batch_cache.dynamic_excluded.clear();
    }
    let check_static_rebuild = batch_cache.batches.is_empty()
        || batched_mutated
        || cell_shifted
        || (batch_cache.frames_since_rebuild >= 45 && (count_delta >= 32 || cam_moved_far))
        || batch_cache.frames_since_rebuild >= 180;
    if check_static_rebuild {
        batch_cache.last_nif_count = total_nif_entities;
        batch_cache.last_rebuild_cam = cam_pos;
    }

    let mut sig: u64 = 0xcbf2_9ce4_8422_2325;
    let mut static_candidates: Vec<(Entity, BatchKey, AssetId<Mesh>, [f32; 16], [f32; 4], [f32; 4], [f32; 4])> =
        if check_static_rebuild { Vec::with_capacity(1024) } else { Vec::new() };

    for (ent, mesh3d, mat_h, gt, vis, layers, skinned) in nif_q.iter() {
        if !vis.get() {
            continue;
        }
        if !check_static_rebuild && batch_cache.batched_entities.contains(&ent) {
            continue;
        }
        if let Some(ent_layers) = layers {
            if !cam_layers.intersects(ent_layers) {
                continue;
            }
        } else if !cam_layers.intersects(&RenderLayers::layer(0)) {
            continue;
        }
        let Some(mat) = nif_mats.get(&mat_h.0) else { continue };
        let base = &mat.base;
        let ext = &mat.extension;

        let is_skinned = skinned.is_some();

        // Early frustum cull BEFORE mesh/texture/powf lookups on steady-state frames!
        // Keep off-camera opaque/cutout shadow casters within SHADOW_OFFCAM_RADIUS as shadow-only (cast_shadow=2).
        let mut precomputed_dist: Option<f32> = None;
        let mut shadow_only = false;
        if !check_static_rebuild && !ext.first_person {
            if is_skinned {
                let sk_center = skinned
                    .and_then(|sk| sk.joints.first().and_then(|&j| all_gt.get(j).ok()))
                    .map(|g| g.translation())
                    .unwrap_or_else(|| gt.translation());
                if !frustum.intersects_sphere(sk_center.to_array(), 320.0) {
                    continue;
                }
                precomputed_dist = Some(sk_center.distance(cam_pos));
            } else if let Some(rec) = gpu_assets.meshes.get(&mesh3d.0.id()) {
                let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
                let d = Vec3::from_array(wc).distance(cam_pos);
                if !frustum.intersects_sphere(wc, wr) {
                    let can_cast = cast_sun_shadows
                        && matches!(base.alpha_mode, AlphaMode::Opaque | AlphaMode::Mask(_))
                        && d < SHADOW_OFFCAM_RADIUS + wr;
                    if !can_cast {
                        continue;
                    }
                    shadow_only = true;
                }
                precomputed_dist = Some(d);
            }
        }

        let desired_vkind = if is_skinned { VertexKind::Skinned } else { VertexKind::World };
        let is_static_eligible = !is_skinned
            && !ext.first_person
            && !ext.pipboy_screen
            && !ext.decal
            && !batch_cache.dynamic_excluded.contains(&ent)
            && matches!(base.alpha_mode, AlphaMode::Opaque | AlphaMode::Mask(_));

        let Some(mesh_id) = gpu_assets.ensure_mesh(
            mesh3d.0.id(),
            desired_vkind,
            false,
            is_static_eligible,
            meshes,
            pkt,
            upload_budget,
        ) else {
            continue;
        };

        // If mesh was just uploaded on a non-rebuild frame, frustum cull before fetching textures.
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let dist = if let Some(d) = precomputed_dist {
            d
        } else if !check_static_rebuild && !ext.first_person && !is_skinned {
            let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
            let d = Vec3::from_array(wc).distance(cam_pos);
            if !frustum.intersects_sphere(wc, wr) {
                let can_cast = cast_sun_shadows
                    && matches!(base.alpha_mode, AlphaMode::Opaque | AlphaMode::Mask(_))
                    && d < SHADOW_OFFCAM_RADIUS + wr;
                if !can_cast {
                    continue;
                }
                shadow_only = true;
            }
            d
        } else {
            let (wc, _) = transform_sphere(gt, rec.center, rec.radius);
            Vec3::from_array(wc).distance(cam_pos)
        };

        let (tex0, samp0) = gpu_assets.ensure_opt_texture(
            base.base_color_texture.as_ref(),
            TEX_WHITE,
            images,
            pkt,
            upload_budget,
        );
        let (tex1, _) = gpu_assets.ensure_opt_texture(
            base.normal_map_texture.as_ref(),
            TEX_FLAT_NORMAL,
            images,
            pkt,
            upload_budget,
        );
        let (tex2, _) = gpu_assets.ensure_opt_texture(
            base.emissive_texture.as_ref(),
            TEX_BLACK,
            images,
            pkt,
            upload_budget,
        );

        let mut flags = 0u32;
        if base.unlit { flags |= DRAW_FLAG_UNLIT; }
        if ext.first_person { flags |= DRAW_FLAG_FIRST_PERSON; }
        if tex1 != TEX_FLAT_NORMAL { flags |= DRAW_FLAG_HAS_NORMAL_MAP; }
        if tex2 != TEX_BLACK { flags |= DRAW_FLAG_HAS_EMISSIVE_MAP; }
        if ext.pipboy_screen { flags |= DRAW_FLAG_PIPBOY_SCREEN | DRAW_FLAG_UNLIT | DRAW_FLAG_NO_FOG; }
        if !base.fog_enabled { flags |= DRAW_FLAG_NO_FOG; }

        let (pass_kind, alpha_cut) = match base.alpha_mode {
            AlphaMode::Opaque => (
                if is_skinned { PassKind::SkinnedOpaque } else { PassKind::Opaque },
                0.0f32,
            ),
            AlphaMode::Mask(cut) => (
                if is_skinned { PassKind::SkinnedCutout } else { PassKind::Cutout },
                cut.max(ext.alpha_cut),
            ),
            AlphaMode::Add => {
                flags |= DRAW_FLAG_ADDITIVE;
                (PassKind::Additive, ext.alpha_cut)
            }
            _ => (
                if is_skinned { PassKind::SkinnedBlend } else { PassKind::Blend },
                ext.alpha_cut,
            ),
        };

        let bc = linear_rgb(base.base_color);
        let em = [base.emissive.red, base.emissive.green, base.emissive.blue, alpha_cut];
        let params0 = [base.perceptual_roughness, 0.35, base.metallic, 0.0];
        let cull = cull_from_option(base.cull_mode);

        // Eligible static opaque/cutout NIFs with CPU vertices cached enter spatial cell batching!
        if check_static_rebuild
            && is_static_eligible
            && gpu_assets.meshes.get(&mesh3d.0.id()).is_some_and(|r| r.cpu_world.is_some())
        {
            let pos = gt.translation();
            let (cx, cz) = BatchKey::chunk_of(pos.to_array());
            let key = BatchKey {
                chunk_x: cx,
                chunk_z: cz,
                pass_kind,
                tex0,
                tex1,
                tex2,
                cull_mode: cull,
                sampler_id: samp0,
                flags,
                alpha_cut_q: (alpha_cut * 1000.0) as u16,
                roughness_q: (base.perceptual_roughness.clamp(0.0, 1.0) * 255.0) as u8,
                spec_q: 90,
            };
            let m = mat4_to_array(gt.to_matrix());
            let mut h = ent.to_bits()
                ^ ((mesh_id as u64) << 32)
                ^ ((tex0 as u64) << 16)
                ^ (tex1 as u64)
                ^ ((flags as u64) << 48);
            h = h.wrapping_mul(0x100_0000_01b3) ^ (pos.x.to_bits() as u64);
            h = h.wrapping_mul(0x100_0000_01b3) ^ (pos.y.to_bits() as u64);
            h = h.wrapping_mul(0x100_0000_01b3) ^ (pos.z.to_bits() as u64);
            sig = sig.wrapping_mul(0x100_0000_01b3) ^ h;
            static_candidates.push((ent, key, mesh3d.0.id(), m, bc, em, params0));
            continue;
        }

        // On rebuild frames, dynamic/unbatched draws still need frustum culling!
        if check_static_rebuild && !ext.first_person {
            if is_skinned {
                let sk_center = skinned
                    .and_then(|sk| sk.joints.first().and_then(|&j| all_gt.get(j).ok()))
                    .map(|g| g.translation())
                    .unwrap_or_else(|| gt.translation());
                if !frustum.intersects_sphere(sk_center.to_array(), 320.0) {
                    continue;
                }
            } else {
                let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
                if !frustum.intersects_sphere(wc, wr) {
                    let can_cast = cast_sun_shadows
                        && matches!(pass_kind, PassKind::Opaque | PassKind::Cutout)
                        && dist < SHADOW_OFFCAM_RADIUS + wr;
                    if !can_cast {
                        continue;
                    }
                    shadow_only = true;
                }
            }
        }

        let mut bone_base = 0u32;
        if let Some(sk) = skinned {
            if let Some(ibps) = inv_binds.get(&sk.inverse_bindposes) {
                bone_base = pkt.bones.len() as u32;
                let count = sk.joints.len().min(ibps.len()).min(256);
                for j in 0..count {
                    let j_gt = all_gt
                        .get(sk.joints[j])
                        .map(|g| g.to_matrix())
                        .unwrap_or(Mat4::IDENTITY);
                    let m = j_gt * ibps[j];
                    pkt.bones.push(BoneMat::from_col_major_mat4(&m.to_cols_array()));
                }
            }
        }

        let draw_gpu = DrawGpu {
            model: if is_skinned { IDENTITY_MAT4 } else { mat4_to_array(gt.to_matrix()) },
            base_color: bc,
            emissive_color: em,
            params0,
            params1: [flags, bone_base, 0, 0],
        };
        let mut tex_ids = [0u32; 14];
        tex_ids[0] = tex0;
        tex_ids[1] = tex1;
        tex_ids[2] = tex2;

        let cast_shadow_mode = if shadow_only {
            2u32
        } else if matches!(
            pass_kind,
            PassKind::Opaque | PassKind::Cutout | PassKind::SkinnedOpaque | PassKind::SkinnedCutout
        ) && !ext.first_person
            && dist < 6800.0
        {
            1u32
        } else {
            0u32
        };

        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id,
                draw_idx: 0,
                pass_kind: pass_kind as u32,
                cull_mode: cull,
                sampler_id: samp0,
                tex_count: 3,
                tex_ids,
                first_index: 0,
                index_count: rec.index_count,
                vertex_offset: 0,
                instance_count: 1,
                cast_shadow: cast_shadow_mode,
                depth_write: (pass_kind < PassKind::Blend || ext.depth_write) as u32,
            },
            draw_gpu,
        );
    }

    // Rebuild spatial static batches when the static entity set changes (debounced while streaming).
    // Strictly draws from the shared `upload_budget` so total frame uploads never exceed the 24 MiB ring!
    let batch_budget_cap = (*upload_budget).min(MAX_BATCH_UPLOAD_BYTES_PER_FRAME);
    let need_rebuild = check_static_rebuild
        && batch_budget_cap >= 256 * 1024
        && (batched_mutated
            || (sig != batch_cache.signature && (batch_cache.frames_since_rebuild >= 15 || cell_shifted))
            || (batch_cache.batches.is_empty() && !static_candidates.is_empty()));
    if need_rebuild && !static_candidates.is_empty() {
        batch_cache.clear(gpu_assets, pkt);
        batch_cache.signature = sig;
        batch_cache.frames_since_rebuild = 0;

        let mut grouped: HashMap<BatchKey, Vec<usize>> = HashMap::new();
        for (i, c) in static_candidates.iter().enumerate() {
            grouped.entry(c.1).or_default().push(i);
        }

        // Prioritize largest draw-count buckets first so the VRAM budget eliminates the most draws.
        let mut buckets: Vec<(BatchKey, Vec<usize>)> = grouped
            .into_iter()
            .filter(|(_, idxs)| idxs.len() >= STATIC_MIN_MERGE)
            .collect();
        buckets.sort_unstable_by(|a, b| b.1.len().cmp(&a.1.len()));

        let mut bucket_count = 0usize;
        let mut batch_upload_bytes = 0usize;
        for (key, idxs) in buckets {
            if bucket_count >= MAX_STATIC_BATCH_BUCKETS {
                break;
            }
            let mut inputs = Vec::with_capacity(idxs.len());
            for &i in &idxs {
                let (_, _, mesh_asset, model, bc, _, _) = &static_candidates[i];
                if let Some(rec) = gpu_assets.meshes.get(mesh_asset) {
                    if let Some((ref verts, ref ind)) = rec.cpu_world {
                        inputs.push(StaticBatchInput {
                            vertices: verts,
                            indices: ind,
                            model: *model,
                            base_color: *bc,
                        });
                    }
                }
            }
            let built = build_static_batches(key, &inputs);
            let mut total_b_bytes = 0usize;
            for b in &built {
                total_b_bytes += b.vertices.len() * 40 + b.indices.len() * 4 + 512;
            }
            if total_b_bytes == 0
                || batch_upload_bytes + total_b_bytes > batch_budget_cap
                || total_b_bytes > *upload_budget
            {
                continue;
            }
            let mut uploaded_any = false;
            for b in built {
                let Some(mid) = gpu_assets.alloc_mesh_id() else { break };
                let ic = b.indices.len() as u32;
                let vbytes = as_bytes(&b.vertices).to_vec();
                let ibytes = as_bytes(&b.indices).to_vec();
                let cost = vbytes.len() + ibytes.len() + 512;
                batch_upload_bytes += cost;
                *upload_budget = upload_budget.saturating_sub(cost);
                pkt.mesh_uploads.push(MeshUploadOwned {
                    mesh_id: mid,
                    vertex_kind: VertexKind::World,
                    index_count: ic,
                    index_is_u16: false,
                    vertices: vbytes,
                    indices: ibytes,
                });
                let first_c = &static_candidates[idxs[0]];
                batch_cache.batches.push(MergedBatchGpu {
                    mesh_id: mid,
                    index_count: ic,
                    key,
                    center: b.center,
                    radius: b.radius,
                    base_color: [1.0, 1.0, 1.0, 1.0],
                    emissive: first_c.5,
                    params0: first_c.6,
                });
                uploaded_any = true;
                bucket_count += 1;
            }
            if uploaded_any {
                for &i in &idxs {
                    batch_cache.batched_entities.insert(static_candidates[i].0);
                }
            }
        }
    } else if check_static_rebuild && static_candidates.is_empty() && !batch_cache.batches.is_empty() {
        // Cell unloaded / switched to empty scene: release stale static batches immediately.
        batch_cache.clear(gpu_assets, pkt);
        batch_cache.frames_since_rebuild = 0;
    } else if check_static_rebuild && sig == batch_cache.signature && !batched_mutated {
        batch_cache.frames_since_rebuild = 0;
    }

    // Emit merged static batches (frustum-culled per batch; off-camera batches near camera cast shadows via cast_shadow=2).
    let mut batched_draws_emitted = 0usize;
    for b in &batch_cache.batches {
        let dist = Vec3::from_array(b.center).distance(cam_pos);
        let in_view = frustum.intersects_sphere(b.center, b.radius);
        if !in_view && (!cast_sun_shadows || dist >= SHADOW_OFFCAM_RADIUS + b.radius) {
            continue;
        }
        let mut tex_ids = [0u32; 14];
        tex_ids[0] = b.key.tex0;
        tex_ids[1] = b.key.tex1;
        tex_ids[2] = b.key.tex2;
        let cast_shadow_mode = if !in_view {
            2u32
        } else if dist < 6800.0 + b.radius {
            1u32
        } else {
            0u32
        };
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id: b.mesh_id,
                draw_idx: 0,
                pass_kind: b.key.pass_kind as u32,
                cull_mode: b.key.cull_mode,
                sampler_id: b.key.sampler_id,
                tex_count: 3,
                tex_ids,
                first_index: 0,
                index_count: b.index_count,
                vertex_offset: 0,
                instance_count: 1,
                cast_shadow: cast_shadow_mode,
                depth_write: 1,
            },
            DrawGpu {
                model: IDENTITY_MAT4,
                base_color: b.base_color,
                emissive_color: b.emissive,
                params0: b.params0,
                params1: [b.key.flags, 0, 0, 0],
            },
        );
        if in_view {
            batched_draws_emitted += 1;
        }
    }

    // Emit any unbatched static candidates (buckets with < STATIC_MIN_MERGE or newly streamed).
    for (ent, key, mesh_asset, model, bc, em, params0) in static_candidates {
        if batch_cache.batched_entities.contains(&ent) {
            continue;
        }
        let Some(rec) = gpu_assets.meshes.get(&mesh_asset) else { continue };
        let m = Mat4::from_cols_array(&model);
        let wc = m.transform_point3(Vec3::from_array(rec.center)).to_array();
        let scale = m.x_axis.truncate().length_squared().max(m.y_axis.truncate().length_squared()).max(m.z_axis.truncate().length_squared()).sqrt();
        let wr = rec.radius * scale;
        if !frustum.intersects_sphere(wc, wr) {
            continue;
        }
        let dist = Vec3::from_array(wc).distance(cam_pos);
        let mut tex_ids = [0u32; 14];
        tex_ids[0] = key.tex0;
        tex_ids[1] = key.tex1;
        tex_ids[2] = key.tex2;
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id: rec.mesh_id,
                draw_idx: 0,
                pass_kind: key.pass_kind as u32,
                cull_mode: key.cull_mode,
                sampler_id: key.sampler_id,
                tex_count: 3,
                tex_ids,
                first_index: 0,
                index_count: rec.index_count,
                vertex_offset: 0,
                instance_count: 1,
                cast_shadow: (dist < 6800.0) as u32,
                depth_write: 1,
            },
            DrawGpu {
                model,
                base_color: bc,
                emissive_color: em,
                params0,
                params1: [key.flags, 0, 0, 0],
            },
        );
    }

    // 6b. Terrain-blended NIF meshes (NifBlendMaterial).
    for (mesh3d, mat_h, gt, vis, layers) in nif_blend_q.iter() {
        if !vis.get() { continue; }
        if let Some(el) = layers {
            if !cam_layers.intersects(el) { continue; }
        } else if !cam_layers.intersects(&RenderLayers::layer(0)) {
            continue;
        }
        if let Some(rec) = gpu_assets.meshes.get(&mesh3d.0.id()) {
            let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
            if !frustum.intersects_sphere(wc, wr) { continue; }
        }
        let Some(mat) = nif_blend_mats.get(&mat_h.0) else { continue };
        let base = &mat.base;
        let ext = &mat.extension;
        let Some(mesh_id) = gpu_assets.ensure_mesh(mesh3d.0.id(), VertexKind::World, false, false, meshes, pkt, upload_budget) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
        if !frustum.intersects_sphere(wc, wr) { continue; }
        let dist = Vec3::from_array(wc).distance(cam_pos);
        let (tex0, samp0) = gpu_assets.ensure_opt_texture(base.base_color_texture.as_ref(), TEX_WHITE, images, pkt, upload_budget);
        let (tex1, _) = gpu_assets.ensure_opt_texture(base.normal_map_texture.as_ref(), TEX_FLAT_NORMAL, images, pkt, upload_budget);
        let (tex2, _) = gpu_assets.ensure_opt_texture(base.emissive_texture.as_ref(), TEX_BLACK, images, pkt, upload_budget);
        let mut flags = 0u32;
        if base.unlit { flags |= DRAW_FLAG_UNLIT; }
        if tex1 != TEX_FLAT_NORMAL { flags |= DRAW_FLAG_HAS_NORMAL_MAP; }
        if tex2 != TEX_BLACK { flags |= DRAW_FLAG_HAS_EMISSIVE_MAP; }
        if !base.fog_enabled { flags |= DRAW_FLAG_NO_FOG; }
        let (pass_kind, alpha_cut) = match base.alpha_mode {
            AlphaMode::Opaque => (PassKind::Opaque, 0.0),
            AlphaMode::Mask(cut) => (PassKind::Cutout, cut.max(ext.alpha_cut)),
            AlphaMode::Add => { flags |= DRAW_FLAG_ADDITIVE; (PassKind::Additive, ext.alpha_cut) }
            _ => (PassKind::Blend, ext.alpha_cut),
        };
        let mut tex_ids = [0u32; 14];
        tex_ids[0] = tex0;
        tex_ids[1] = tex1;
        tex_ids[2] = tex2;
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id,
                draw_idx: 0,
                pass_kind: pass_kind as u32,
                cull_mode: cull_from_option(base.cull_mode),
                sampler_id: samp0,
                tex_count: 3,
                tex_ids,
                first_index: 0,
                index_count: rec.index_count,
                vertex_offset: 0,
                instance_count: 1,
                cast_shadow: (matches!(pass_kind, PassKind::Opaque | PassKind::Cutout) && dist < 6800.0) as u32,
                depth_write: (pass_kind < PassKind::Blend || ext.depth_write) as u32,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: linear_rgb(base.base_color),
                emissive_color: [base.emissive.red, base.emissive.green, base.emissive.blue, alpha_cut],
                params0: [base.perceptual_roughness, 0.35, base.metallic, 0.0],
                params1: [flags, 0, 0, 0],
            },
        );
    }

    // 7. StandardMaterial meshes (studio/helper/decals).
    for (mesh3d, mat_h, gt, vis, layers, skinned) in std_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) {
            continue;
        }
        let Some(base) = std_mats.get(&mat_h.0) else { continue };
        let is_skinned = skinned.is_some();
        let Some(mesh_id) = gpu_assets.ensure_mesh(
            mesh3d.0.id(),
            if is_skinned { VertexKind::Skinned } else { VertexKind::World },
            false,
            false,
            meshes,
            pkt,
            upload_budget,
        ) else { continue };
        let (tex0, samp0) = gpu_assets.ensure_opt_texture(base.base_color_texture.as_ref(), TEX_WHITE, images, pkt, upload_budget);
        let (tex1, _) = gpu_assets.ensure_opt_texture(base.normal_map_texture.as_ref(), TEX_FLAT_NORMAL, images, pkt, upload_budget);
        let mut flags = 0u32;
        if base.unlit { flags |= DRAW_FLAG_UNLIT; }
        if tex1 != TEX_FLAT_NORMAL { flags |= DRAW_FLAG_HAS_NORMAL_MAP; }
        let (pass_kind, alpha_cut) = match base.alpha_mode {
            AlphaMode::Opaque => (if is_skinned { PassKind::SkinnedOpaque } else { PassKind::Opaque }, 0.0),
            AlphaMode::Mask(c) => (if is_skinned { PassKind::SkinnedCutout } else { PassKind::Cutout }, c),
            AlphaMode::Add => { flags |= DRAW_FLAG_ADDITIVE; (PassKind::Additive, 0.0) }
            _ => (if is_skinned { PassKind::SkinnedBlend } else { PassKind::Blend }, 0.0),
        };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let dist = gt.translation().distance(cam_pos);
        let mut tex_ids = [0u32; 14];
        tex_ids[0] = tex0;
        tex_ids[1] = tex1;
        tex_ids[2] = TEX_BLACK;
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id,
                draw_idx: 0,
                pass_kind: pass_kind as u32,
                cull_mode: cull_from_option(base.cull_mode),
                sampler_id: samp0,
                tex_count: 3,
                tex_ids,
                first_index: 0,
                index_count: rec.index_count,
                vertex_offset: 0,
                instance_count: 1,
                cast_shadow: 0,
                depth_write: (pass_kind < PassKind::Blend) as u32,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: linear_rgb(base.base_color),
                emissive_color: [base.emissive.red, base.emissive.green, base.emissive.blue, alpha_cut],
                params0: [base.perceptual_roughness, 0.25, base.metallic, 0.0],
                params1: [flags, 0, 0, 0],
            },
        );
    }

    // 8. Folded 6-layer TerrainMaterial.
    for (mesh3d, mat_h, gt, vis, layers) in terrain_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) {
            continue;
        }
        let Some(tmat) = terrain_mats.get(&mat_h.0) else { continue };
        let tl = &tmat.extension;
        if tl.surface_bake {
            continue;
        }
        let Some(mesh_id) = gpu_assets.ensure_mesh(
            mesh3d.0.id(),
            VertexKind::Terrain,
            tl.tile > 0.0,
            false,
            meshes,
            pkt,
            upload_budget,
        ) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
        if !frustum.intersects_sphere(wc, wr) {
            continue;
        }
        let dist = Vec3::from_array(wc).distance(cam_pos);
        let mut tex_ids = [TEX_WHITE; 14];
        tex_ids[0] = gpu_assets.ensure_opt_texture(tmat.base.base_color_texture.as_ref(), TEX_WHITE, images, pkt, upload_budget).0;
        tex_ids[1] = gpu_assets.ensure_opt_texture(tmat.base.normal_map_texture.as_ref(), TEX_FLAT_NORMAL, images, pkt, upload_budget).0;
        let diffs = [&tl.diffuse0, &tl.diffuse1, &tl.diffuse2, &tl.diffuse3, &tl.diffuse4, &tl.diffuse5];
        let norms = [&tl.normal0, &tl.normal1, &tl.normal2, &tl.normal3, &tl.normal4, &tl.normal5];
        for k in 0..6 {
            tex_ids[2 + k] = gpu_assets.ensure_opt_texture(diffs[k].as_ref(), TEX_WHITE, images, pkt, upload_budget).0;
            tex_ids[8 + k] = gpu_assets.ensure_opt_texture(norms[k].as_ref(), TEX_FLAT_NORMAL, images, pkt, upload_budget).0;
        }
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id,
                draw_idx: 0,
                pass_kind: PassKind::Terrain as u32,
                cull_mode: CULL_BACK,
                sampler_id: SAMP_WORLD_REPEAT,
                tex_count: 14,
                tex_ids,
                first_index: 0,
                index_count: rec.index_count,
                vertex_offset: 0,
                instance_count: 1,
                cast_shadow: 0,
                depth_write: 1,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: linear_rgb(tmat.base.base_color),
                emissive_color: [0.0, 0.0, 0.0, 0.0],
                params0: [tmat.base.perceptual_roughness, 0.25, 0.0, tl.tile],
                params1: [DRAW_FLAG_HAS_NORMAL_MAP, 0, tl.count.min(6), 0],
            },
        );
    }

    // 9. SpeedTree Bark, LeafCards, TreeBillboards, and GrassSway.
    for (mesh3d, mat_h, gt, vis, layers) in bark_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) { continue; }
        if let Some(rec) = gpu_assets.meshes.get(&mesh3d.0.id()) {
            let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
            if !frustum.intersects_sphere(wc, wr) { continue; }
        }
        let Some(m) = bark_mats.get(&mat_h.0) else { continue };
        let Some(mesh_id) = gpu_assets.ensure_mesh(mesh3d.0.id(), VertexKind::World, false, false, meshes, pkt, upload_budget) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
        if !frustum.intersects_sphere(wc, wr) { continue; }
        let (tex0, samp0) = gpu_assets.ensure_opt_texture(m.base.base_color_texture.as_ref(), TEX_WHITE, images, pkt, upload_budget);
        let (tex1, _) = gpu_assets.ensure_opt_texture(m.base.normal_map_texture.as_ref(), TEX_FLAT_NORMAL, images, pkt, upload_budget);
        let mut tex_ids = [0u32; 14]; tex_ids[0] = tex0; tex_ids[1] = tex1; tex_ids[2] = TEX_BLACK;
        let dist = Vec3::from_array(wc).distance(cam_pos);
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id, draw_idx: 0, pass_kind: PassKind::Opaque as u32, cull_mode: CULL_BACK,
                sampler_id: samp0, tex_count: 3, tex_ids, first_index: 0, index_count: rec.index_count,
                vertex_offset: 0, instance_count: 1, cast_shadow: (dist < 6400.0) as u32, depth_write: 1,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: linear_rgb(m.base.base_color),
                emissive_color: [0.0; 4],
                params0: [0.7, 0.15, 0.0, m.extension.wind.wind.w * 12.0],
                params1: [DRAW_FLAG_BARK_WIND | if tex1 != TEX_FLAT_NORMAL { DRAW_FLAG_HAS_NORMAL_MAP } else { 0 }, 0, 0, 0],
            },
        );
    }
    for (mesh3d, mat_h, gt, vis, layers) in leaf_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) { continue; }
        if let Some(rec) = gpu_assets.meshes.get(&mesh3d.0.id()) {
            let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
            if !frustum.intersects_sphere(wc, wr) { continue; }
        }
        let Some(m) = leaf_mats.get(&mat_h.0) else { continue };
        let Some(mesh_id) = gpu_assets.ensure_mesh(mesh3d.0.id(), VertexKind::Foliage, false, false, meshes, pkt, upload_budget) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
        if !frustum.intersects_sphere(wc, wr) { continue; }
        let (tex0, samp0) = gpu_assets.ensure_opt_texture(m.base.base_color_texture.as_ref(), TEX_WHITE, images, pkt, upload_budget);
        let mut tex_ids = [0u32; 14]; tex_ids[0] = tex0; tex_ids[1] = TEX_FLAT_NORMAL; tex_ids[2] = TEX_BLACK;
        let dist = Vec3::from_array(wc).distance(cam_pos);
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id, draw_idx: 0, pass_kind: PassKind::Foliage as u32, cull_mode: CULL_NONE,
                sampler_id: samp0, tex_count: 3, tex_ids, first_index: 0, index_count: rec.index_count,
                vertex_offset: 0, instance_count: 1, cast_shadow: 0, depth_write: 1,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: linear_rgb(m.base.base_color),
                emissive_color: [0.0, 0.0, 0.0, 0.35],
                params0: [0.8, 0.05, 0.0, m.extension.wind.wind.w * 4.0],
                params1: [DRAW_FLAG_FOLIAGE_LEAF, 0, 0, 0],
            },
        );
    }
    for (mesh3d, mat_h, gt, vis, layers) in billboard_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) { continue; }
        if let Some(rec) = gpu_assets.meshes.get(&mesh3d.0.id()) {
            let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
            if !frustum.intersects_sphere(wc, wr) { continue; }
        }
        let Some(m) = billboard_mats.get(&mat_h.0) else { continue };
        let Some(mesh_id) = gpu_assets.ensure_mesh(mesh3d.0.id(), VertexKind::Foliage, false, false, meshes, pkt, upload_budget) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
        if !frustum.intersects_sphere(wc, wr) { continue; }
        let (tex0, samp0) = gpu_assets.ensure_opt_texture(m.base.base_color_texture.as_ref(), TEX_WHITE, images, pkt, upload_budget);
        let mut tex_ids = [0u32; 14]; tex_ids[0] = tex0; tex_ids[1] = TEX_FLAT_NORMAL; tex_ids[2] = TEX_BLACK;
        let dist = Vec3::from_array(wc).distance(cam_pos);
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id, draw_idx: 0, pass_kind: PassKind::Foliage as u32, cull_mode: CULL_NONE,
                sampler_id: samp0, tex_count: 3, tex_ids, first_index: 0, index_count: rec.index_count,
                vertex_offset: 0, instance_count: 1, cast_shadow: 0, depth_write: 1,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: linear_rgb(m.base.base_color),
                emissive_color: [0.0, 0.0, 0.0, 0.35],
                params0: [0.8, 0.0, 0.0, 0.0],
                params1: [DRAW_FLAG_FOLIAGE_BILLBOARD, 0, 0, 0],
            },
        );
    }
    for (mesh3d, mat_h, gt, vis, layers) in grass_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) { continue; }
        if let Some(rec) = gpu_assets.meshes.get(&mesh3d.0.id()) {
            let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
            if !frustum.intersects_sphere(wc, wr) { continue; }
        }
        let Some(m) = grass_mats.get(&mat_h.0) else { continue };
        let Some(mesh_id) = gpu_assets.ensure_mesh(mesh3d.0.id(), VertexKind::Foliage, false, false, meshes, pkt, upload_budget) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
        let dist = Vec3::from_array(wc).distance(cam_pos);
        let fade_end = m.extension.params.motion.y + m.extension.params.motion.z;
        if (fade_end > 0.0 && dist > fade_end + wr) || !frustum.intersects_sphere(wc, wr) {
            continue;
        }
        let (tex0, samp0) = gpu_assets.ensure_opt_texture(m.base.base_color_texture.as_ref(), TEX_WHITE, images, pkt, upload_budget);
        let mut tex_ids = [0u32; 14]; tex_ids[0] = tex0; tex_ids[1] = TEX_FLAT_NORMAL; tex_ids[2] = TEX_BLACK;
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id, draw_idx: 0, pass_kind: PassKind::Foliage as u32, cull_mode: CULL_NONE,
                sampler_id: samp0, tex_count: 3, tex_ids, first_index: 0, index_count: rec.index_count,
                vertex_offset: 0, instance_count: 1, cast_shadow: 0, depth_write: 1,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: linear_rgb(m.base.base_color),
                emissive_color: [0.0, 0.0, 0.0, 0.3],
                params0: [0.8, 0.0, fade_end.max(2500.0), m.extension.params.wind.w.clamp(0.0, 12.0)],
                params1: [DRAW_FLAG_FOLIAGE_GRASS, 0, 0, 0],
            },
        );
    }

    // 10. Sky dome, clouds, stars, moon.
    for (mesh3d, mat_h, gt, vis, layers) in sky_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) { continue; }
        let scale = gt.to_scale_rotation_translation().0;
        if scale.length_squared() < 1e-6 { continue; }
        let Some(m) = sky_mats.get(&mat_h.0) else { continue };
        let Some(mesh_id) = gpu_assets.ensure_mesh(mesh3d.0.id(), VertexKind::World, false, false, meshes, pkt, upload_budget) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let (tex0, _) = gpu_assets.ensure_opt_texture(m.base.base_color_texture.as_ref(), TEX_WHITE, images, pkt, upload_budget);
        let mut tex_ids = [0u32; 14]; tex_ids[0] = tex0;
        scratch.push_draw(
            1e9,
            DrawCmd {
                mesh_id, draw_idx: 0, pass_kind: PassKind::Sky as u32, cull_mode: CULL_NONE,
                sampler_id: SAMP_WORLD_CLAMP, tex_count: 1, tex_ids, first_index: 0, index_count: rec.index_count,
                vertex_offset: 0, instance_count: 1, cast_shadow: 0, depth_write: 0,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: linear_rgb(m.base.base_color),
                emissive_color: [m.base.emissive.red, m.base.emissive.green, m.base.emissive.blue, 0.0],
                params0: [0.0; 4],
                params1: [DRAW_FLAG_UNLIT | DRAW_FLAG_NO_FOG, 0, 0, 0],
            },
        );
    }

    // 11. Water surfaces (depth-aware shore absorption + Fresnel + scrolling ripples).
    for (mesh3d, mat_h, gt, vis, layers) in water_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) { continue; }
        let Some(m) = water_mats.get(&mat_h.0) else { continue };
        let Some(mesh_id) = gpu_assets.ensure_mesh(mesh3d.0.id(), VertexKind::World, false, false, meshes, pkt, upload_budget) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let (wc, wr) = transform_sphere(gt, rec.center, rec.radius);
        if !frustum.intersects_sphere(wc, wr) { continue; }
        let (noise_tex, _) = gpu_assets.ensure_opt_texture(m.noise.as_ref(), TEX_FLAT_NORMAL, images, pkt, upload_budget);
        let mut tex_ids = [0u32; 14]; tex_ids[0] = noise_tex;
        let dist = Vec3::from_array(wc).distance(cam_pos);
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id, draw_idx: 0, pass_kind: PassKind::Water as u32, cull_mode: CULL_NONE,
                sampler_id: SAMP_WORLD_REPEAT, tex_count: 1, tex_ids, first_index: 0, index_count: rec.index_count,
                vertex_offset: 0, instance_count: 1, cast_shadow: 0, depth_write: 0,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: m.params.shallow.to_array(),
                emissive_color: m.params.deep.to_array(),
                params0: m.params.reflection.to_array(),
                params1: [0; 4],
            },
        );
    }

    // 12. Distant night glows.
    for (mesh3d, mat_h, gt, vis, layers) in glow_q.iter() {
        if !vis.get() || !cam_layers.intersects(&layers.cloned().unwrap_or_default()) { continue; }
        if glow_mats.get(&mat_h.0).is_none() { continue; }
        let Some(mesh_id) = gpu_assets.ensure_mesh(mesh3d.0.id(), VertexKind::World, false, false, meshes, pkt, upload_budget) else { continue };
        let rec = gpu_assets.mesh_info(mesh3d.0.id());
        let dist = gt.translation().distance(cam_pos);
        let mut tex_ids = [0u32; 14]; tex_ids[0] = TEX_WHITE;
        scratch.push_draw(
            dist,
            DrawCmd {
                mesh_id, draw_idx: 0, pass_kind: PassKind::Additive as u32, cull_mode: CULL_NONE,
                sampler_id: SAMP_WORLD_CLAMP, tex_count: 1, tex_ids, first_index: 0, index_count: rec.index_count,
                vertex_offset: 0, instance_count: 1, cast_shadow: 0, depth_write: 0,
            },
            DrawGpu {
                model: mat4_to_array(gt.to_matrix()),
                base_color: [1.0, 0.9, 0.7, 0.85],
                emissive_color: [0.0; 4],
                params0: [0.0; 4],
                params1: [DRAW_FLAG_UNLIT | DRAW_FLAG_ADDITIVE | DRAW_FLAG_NO_FOG, 0, 0, 0],
            },
        );
    }

    // 13. Sort 16-byte (key, index) pairs instead of swapping 216-byte draw tuples!
    scratch.sort_keys.sort_unstable_by_key(|k| k.0);

    let n = scratch.sort_keys.len();
    pkt.draws_gpu.reserve(n);
    pkt.cmds.reserve(n);
    for &(_, src_idx) in &scratch.sort_keys {
        let mut cmd = scratch.cmds[src_idx as usize];
        let gpu = scratch.gpus[src_idx as usize];
        let dst_idx = pkt.draws_gpu.len() as u32;
        cmd.draw_idx = dst_idx;
        pkt.draws_gpu.push(gpu);
        pkt.cmds.push(cmd);
    }

    (batched_draws_emitted, batch_cache.batched_entities.len())
}
