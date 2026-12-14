//! Switch Native Direct deko3d Renderer Plugin.
//!
//! Replaces Bevy's wgpu render world on `NVF_SWITCH_RENDERER=native` (default on `nvforever-switch`).
//! Runs a single `Last` extraction system on Core 0 and hands the compact `FramePacket` to the
//! dedicated Core-2 deko3d render thread (1-frame pipelined, configurable via `NVF_SWITCH_RENDER_THREAD`).

pub mod assets;
pub mod scene;
pub mod ui;

use std::time::{Duration, Instant};

use bevy::camera::RenderTarget;
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::system::SystemParam;
use bevy::light::{DirectionalLight, GlobalAmbientLight, PointLight, SpotLight};
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::pbr::{DistanceFog, StandardMaterial};
use bevy::prelude::*;
use bevy::text::{ComputedTextBlock, TextColor, TextLayoutInfo};
use bevy::ui::{
    BackgroundColor, BorderColor, CalculatedClip, ComputedNode, ComputedUiTargetCamera,
    UiGlobalTransform, UiStack,
};
use bevy::window::{PrimaryWindow, Window, WindowResolution};

use nvf_assets::nif_material::NifMaterial;
use nvf_assets::nif_surface_blend::NifBlendMaterial;
use nvf_switch_render::{FramePacket, NativeRenderer};

use crate::distant_lights::GlowMaterial;
use crate::grass::GrassMaterial;
use crate::imagespace::ImageSpaceGrade;
use crate::sky::{SkyMaterial, SkyState};
use crate::terrain::TerrainMaterial;
use crate::tree::{BarkMaterial, BillboardMaterial, LeafMaterial};
use crate::water::WaterMaterial;

use assets::GpuAssets;
use scene::{SceneScratch, StaticBatchCache};

#[derive(Resource)]
struct SchedClock {
    t_first: Instant,
    t_pre: Instant,
    t_upd: Instant,
    t_post: Instant,
    pre_ms: f64,
    upd_ms: f64,
    post_ms: f64,
    other_ms: f64,
    samples: u64,
}

impl Default for SchedClock {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            t_first: now,
            t_pre: now,
            t_upd: now,
            t_post: now,
            pre_ms: 0.0,
            upd_ms: 0.0,
            post_ms: 0.0,
            other_ms: 0.0,
            samples: 0,
        }
    }
}

fn mark_first(mut c: ResMut<SchedClock>) { c.t_first = Instant::now(); }
fn mark_pre(mut c: ResMut<SchedClock>) { c.t_pre = Instant::now(); }
fn mark_upd(mut c: ResMut<SchedClock>) { c.t_upd = Instant::now(); }
fn mark_post(mut c: ResMut<SchedClock>) { c.t_post = Instant::now(); }

pub struct SwitchNativePlugin;

impl Plugin for SwitchNativePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SchedClock>()
            .add_systems(First, mark_first)
            .add_systems(PreUpdate, mark_pre)
            .add_systems(Update, mark_upd)
            .add_systems(PostUpdate, mark_post)
            .add_systems(Last, render_frame);
    }
}

struct NativeState {
    renderer: Option<NativeRenderer>,
    failed: bool,
    gpu_assets: GpuAssets,
    batch_cache: StaticBatchCache,
    scratch: SceneScratch,
    start: Instant,
    frames: u64,
    last_log: Instant,
    extract_ms_sum: f64,
    extract_ms_count: u64,
}

impl Default for NativeState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            renderer: None,
            failed: false,
            gpu_assets: GpuAssets::default(),
            batch_cache: StaticBatchCache::default(),
            scratch: SceneScratch::default(),
            start: now,
            frames: 0,
            last_log: now,
            extract_ms_sum: 0.0,
            extract_ms_count: 0,
        }
    }
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
struct SceneCamLights<'w, 's> {
    clear_color: Option<Res<'w, ClearColor>>,
    ambient: Option<Res<'w, GlobalAmbientLight>>,
    sky_state: Option<Res<'w, SkyState>>,
    cameras_3d: Query<
        'w,
        's,
        (
            &'static Camera,
            &'static GlobalTransform,
            Option<&'static RenderTarget>,
            Option<&'static RenderLayers>,
            Option<&'static DistanceFog>,
            Option<&'static ImageSpaceGrade>,
        ),
        With<Camera3d>,
    >,
    sun_q: Query<'w, 's, (&'static DirectionalLight, &'static GlobalTransform)>,
    point_lights: Query<
        'w,
        's,
        (
            &'static PointLight,
            &'static GlobalTransform,
            &'static InheritedVisibility,
        ),
    >,
    spot_lights: Query<
        'w,
        's,
        (
            &'static SpotLight,
            &'static GlobalTransform,
            &'static InheritedVisibility,
        ),
    >,
    all_gt: Query<'w, 's, &'static GlobalTransform>,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
struct SceneMeshes<'w, 's> {
    nif_q: Query<
        'w,
        's,
        (
            Entity,
            &'static Mesh3d,
            &'static MeshMaterial3d<NifMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
            Option<&'static SkinnedMesh>,
        ),
    >,
    changed_nifs: Query<
        'w,
        's,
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
    nif_blend_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<NifBlendMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
    std_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<StandardMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
            Option<&'static SkinnedMesh>,
        ),
    >,
    terrain_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<TerrainMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
    bark_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<BarkMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
    leaf_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<LeafMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
    billboard_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<BillboardMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
    grass_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<GrassMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
    water_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<WaterMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
    sky_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<SkyMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
    glow_q: Query<
        'w,
        's,
        (
            &'static Mesh3d,
            &'static MeshMaterial3d<GlowMaterial>,
            &'static GlobalTransform,
            &'static InheritedVisibility,
            Option<&'static RenderLayers>,
        ),
    >,
}

#[derive(SystemParam)]
struct MaterialAssets<'w> {
    inv_binds: Res<'w, Assets<SkinnedMeshInverseBindposes>>,
    nif_mats: Res<'w, Assets<NifMaterial>>,
    nif_blend_mats: Res<'w, Assets<NifBlendMaterial>>,
    std_mats: Res<'w, Assets<StandardMaterial>>,
    terrain_mats: Res<'w, Assets<TerrainMaterial>>,
    bark_mats: Res<'w, Assets<BarkMaterial>>,
    leaf_mats: Res<'w, Assets<LeafMaterial>>,
    billboard_mats: Res<'w, Assets<BillboardMaterial>>,
    grass_mats: Res<'w, Assets<GrassMaterial>>,
    water_mats: Res<'w, Assets<WaterMaterial>>,
    sky_mats: Res<'w, Assets<SkyMaterial>>,
    glow_mats: Res<'w, Assets<GlowMaterial>>,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
struct UiParams<'w, 's> {
    ui_stack: Option<Res<'w, UiStack>>,
    cameras_all: Query<'w, 's, (Entity, &'static Camera, Option<&'static RenderTarget>)>,
    ui_nodes: Query<
        'w,
        's,
        (
            &'static ComputedNode,
            &'static UiGlobalTransform,
            &'static InheritedVisibility,
            Option<&'static ComputedUiTargetCamera>,
            Option<&'static CalculatedClip>,
            Option<&'static BackgroundColor>,
            Option<&'static BorderColor>,
            Option<&'static ImageNode>,
            Option<&'static TextLayoutInfo>,
            Option<&'static ComputedTextBlock>,
            Option<&'static TextShadow>,
        ),
    >,
    text_colors: Query<'w, 's, &'static TextColor>,
    atlas_layouts: Res<'w, Assets<TextureAtlasLayout>>,
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    mut state: Local<NativeState>,
    mut sched: ResMut<SchedClock>,
    mut primary_win: Query<&mut Window, With<PrimaryWindow>>,
    mut mesh_events: MessageReader<AssetEvent<Mesh>>,
    mut image_events: MessageReader<AssetEvent<Image>>,
    cam_lights: SceneCamLights,
    scene_meshes: SceneMeshes,
    mats: MaterialAssets,
    ui_params: UiParams,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
) {
    let state = &mut *state;
    if state.failed {
        return;
    }

    if state.renderer.is_none() {
        let swap_interval = std::env::var("NVF_SWITCH_SWAP_INTERVAL")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(1);
        let threaded = std::env::var("NVF_SWITCH_RENDER_THREAD").as_deref() != Ok("0");
        match NativeRenderer::open(swap_interval, threaded) {
            Ok(r) => {
                let line = format!(
                    "nvforever switch: native deko3d open {}x{}, swap_interval={}, threaded={}",
                    r.width, r.height, swap_interval, threaded
                );
                bevy::log::info!("{line}");
                crate::salida_switch(&line);
                if let Ok(mut win) = primary_win.single_mut() {
                    if win.resolution.physical_width() != r.width || win.resolution.physical_height() != r.height {
                        win.resolution = WindowResolution::new(r.width, r.height).with_scale_factor_override(1.0);
                    }
                }
                state.renderer = Some(r);
            }
            Err(e) => {
                let line = format!("nvforever switch: failed opening native deko3d: {e}");
                bevy::log::error!("{line}");
                crate::salida_switch(&line);
                state.failed = true;
                return;
            }
        }
    }

    let t0 = Instant::now();
    // Accumulate rough per-schedule elapsed wall times since First -> PreUpdate -> Update -> PostUpdate -> Last.
    let d_pre = sched.t_upd.saturating_duration_since(sched.t_pre).as_secs_f64() * 1e3;
    let d_upd = sched.t_post.saturating_duration_since(sched.t_upd).as_secs_f64() * 1e3;
    let d_post = t0.saturating_duration_since(sched.t_post).as_secs_f64() * 1e3;
    let d_first = sched.t_pre.saturating_duration_since(sched.t_first).as_secs_f64() * 1e3;
    sched.pre_ms += d_pre;
    sched.upd_ms += d_upd;
    sched.post_ms += d_post;
    sched.other_ms += d_first;
    sched.samples += 1;

    let (swap_w, swap_h) = {
        let r = state.renderer.as_ref().unwrap();
        (r.width, r.height)
    };
    if let Ok(mut win) = primary_win.single_mut() {
        if win.resolution.physical_width() != swap_w || win.resolution.physical_height() != swap_h {
            win.resolution = WindowResolution::new(swap_w, swap_h).with_scale_factor_override(1.0);
        }
    }
    let elapsed_sec = state.start.elapsed().as_secs_f32();
    let mut pkt = FramePacket::default();

    // Strictly bounded single-frame upload ring budget (shared by meshes, textures, AND static batches)
    // with > 4 MiB headroom under NVS_UPLOAD_RING_BYTES (24 MiB) so uploads can never overflow the ring.
    let mut upload_budget: usize = if state.frames < 300 {
        18 * 1024 * 1024
    } else {
        10 * 1024 * 1024
    };

    state.gpu_assets.process_events(&mut mesh_events, &mut image_events, &mut pkt);

    // Extract UI first so offscreen RTT cameras (Pip-Boy, Terminal) register their texture slots
    // before 3D meshes referencing those RTT textures are extracted.
    ui::extract_ui(
        swap_w,
        swap_h,
        ui_params.ui_stack.as_deref(),
        &ui_params.cameras_all,
        &ui_params.ui_nodes,
        &ui_params.text_colors,
        &ui_params.atlas_layouts,
        &mut images,
        &mut state.gpu_assets,
        &mut pkt,
        &mut upload_budget,
    );

    let (batches_drawn, batched_ents) = scene::extract_scene_3d(
        swap_w,
        swap_h,
        elapsed_sec,
        cam_lights.clear_color.as_deref(),
        cam_lights.ambient.as_deref(),
        cam_lights.sky_state.as_deref(),
        &cam_lights.cameras_3d,
        &cam_lights.sun_q,
        &cam_lights.point_lights,
        &cam_lights.spot_lights,
        &scene_meshes.nif_q,
        &scene_meshes.changed_nifs,
        &scene_meshes.nif_blend_q,
        &scene_meshes.std_q,
        &scene_meshes.terrain_q,
        &scene_meshes.bark_q,
        &scene_meshes.leaf_q,
        &scene_meshes.billboard_q,
        &scene_meshes.grass_q,
        &scene_meshes.water_q,
        &scene_meshes.sky_q,
        &scene_meshes.glow_q,
        &cam_lights.all_gt,
        &mats.inv_binds,
        &mats.nif_mats,
        &mats.nif_blend_mats,
        &mats.std_mats,
        &mats.terrain_mats,
        &mats.bark_mats,
        &mats.leaf_mats,
        &mats.billboard_mats,
        &mats.grass_mats,
        &mats.water_mats,
        &mats.sky_mats,
        &mats.glow_mats,
        &mut meshes,
        &mut images,
        &mut state.gpu_assets,
        &mut state.batch_cache,
        &mut state.scratch,
        &mut pkt,
        &mut upload_budget,
    );

    let n_cmds = pkt.cmds.len();
    let n_ui = pkt.ui_batches.len();
    let n_lights = pkt.lights.len();
    let n_bones = pkt.bones.len();

    let extract_ms = t0.elapsed().as_secs_f64() * 1e3;
    state.extract_ms_sum += extract_ms;
    state.extract_ms_count += 1;

    if let Some(r) = state.renderer.as_mut() {
        let ok = r.submit(pkt);
        if !ok && state.frames == 0 {
            crate::salida_switch("nvforever switch: first native frame submit failed");
        }
    }

    state.frames += 1;
    if state.last_log.elapsed() >= Duration::from_secs(5) {
        let rep = state.renderer.as_ref().map(|r| r.report()).unwrap_or_default();
        let avg_ext = state.extract_ms_sum / state.extract_ms_count.max(1) as f64;
        let sc_n = sched.samples.max(1) as f64;
        let g = rep.gpu;
        bevy::log::info!(
            "[NativePerf] frame={} extract_ms={:.2} record_ms={:.2} sched_ms=(f={:.1} pre={:.1} upd={:.1} post={:.1}) gpu_ms={:.2} (up={:.2} sh={:.2} opq={:.2} ter={:.2} act={:.2} skyw={:.2} bld={:.2} post={:.2} ui={:.2}) draws={} batches={} batch_ents={} ui_batches={} lights={} bones={} meshes={} tex={} buf_mb={:.1}/{:.1} img_mb={:.1}/{:.1}",
            state.frames,
            avg_ext,
            rep.record_ms,
            sched.other_ms / sc_n,
            sched.pre_ms / sc_n,
            sched.upd_ms / sc_n,
            sched.post_ms / sc_n,
            g.gpu_total_ms,
            g.gpu_upload_ms,
            g.gpu_shadow_ms,
            g.gpu_opaque_ms,
            g.gpu_terrain_ms,
            g.gpu_actors_ms,
            g.gpu_sky_water_ms,
            g.gpu_blend_ms,
            g.gpu_post_ms,
            g.gpu_ui_ms,
            n_cmds,
            batches_drawn,
            batched_ents,
            n_ui,
            n_lights,
            n_bones,
            g.live_meshes,
            g.live_textures,
            g.buf_pool_used_bytes as f64 / (1024.0 * 1024.0),
            g.buf_pool_cap_bytes as f64 / (1024.0 * 1024.0),
            g.img_pool_used_bytes as f64 / (1024.0 * 1024.0),
            g.img_pool_cap_bytes as f64 / (1024.0 * 1024.0),
        );
        state.last_log = Instant::now();
        state.extract_ms_sum = 0.0;
        state.extract_ms_count = 0;
        sched.pre_ms = 0.0;
        sched.upd_ms = 0.0;
        sched.post_ms = 0.0;
        sched.other_ms = 0.0;
        sched.samples = 0;
    }
}
