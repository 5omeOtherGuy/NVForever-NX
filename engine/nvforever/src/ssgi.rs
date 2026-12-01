//! 1-bounce linear HDR Screen-Space Global Illumination (the `ssgi` row, docs/design/graphics-enhanced.md §3.27; #3827).
//!
//! Runs on the main [`FlyCam`] view in [`Core3dSystems::EarlyPostProcess`] after any
//! temporal upscaler (`dlss_pass`, `fsr_pass`) and before `bloom`, `bright_pass_hdr`, and
//! tonemapping:
//! 1. If the prepass depth is multisampled, resolves sample 0 once to a single-sampled
//!    depth target.
//! 2. `trace`: half-resolution horizon-based diffuse indirect radiance march over nearby lit
//!    surfaces (`SSGI_RADIUS`, skipping sky, `FIRST_PERSON_DEPTH`, and `SCREEN_MARK`).
//! 3. `denoise`: half-resolution 4×4 reverse-Z plane-aware bilateral filter matching `ssao.wesl`.
//! 4. `composite`: full-resolution depth-aware 2×2 upsample modulated by estimated surface
//!    diffuse reflectance and added to the linear HDR picture.
//!
//! Controlled by the `ssgi` graphics setting (off in both presets; live-toggled via
//! `Graphics::ssgi` / `graphics::apply`) and can be overridden per run, in a build with the developer aids (dev_aids.rs), via `NVF_SSGI=1`
//! / `0` / `debug`.

use crate::fly::FlyCam;
use bevy::core_pipeline::prepass::ViewPrepassTextures;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::render_resource::binding_types::{
    sampler, texture_2d, texture_depth_2d, texture_depth_2d_multisampled, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, Buffer, BufferId,
    CachedPipelineState, CachedRenderPipelineId, ColorTargetState, ColorWrites, CompareFunction,
    DepthStencilState, Extent3d, FilterMode, FragmentState, LoadOp, Operations, PipelineCache,
    RenderPassColorAttachment, RenderPassDepthStencilAttachment, RenderPassDescriptor,
    RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages,
    ShaderType, StoreOp, TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType,
    TextureUsages, TextureViewId, UniformBuffer,
};
use bevy::shader::ShaderCacheError;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};

const SSGI_RADIUS: f32 = 900.0;
const SSGI_MAX_SCREEN_RADIUS: f32 = 260.0;
const SSGI_FADE_START: f32 = 3500.0;
const SSGI_FADE_END: f32 = 6500.0;
const SSGI_STRENGTH_OUTDOORS: f32 = 2.40;
const SSGI_STRENGTH_INDOORS: f32 = 0.75;
const SSGI_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
const RESOLVED_DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;

/// Whether 1-bounce SSGI is active: `NVF_SSGI` env var overrides (`1`/`debug` on,
/// `0`/`off` off), otherwise follows the `ssgi` graphics setting (off by default).
pub(crate) fn effective_enabled(setting_on: bool) -> bool {
    effective_enabled_with_env(setting_on, crate::dev_aids::var("NVF_SSGI").as_deref())
}

fn effective_enabled_with_env(setting_on: bool, env_val: Option<&str>) -> bool {
    match env_val.map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) if matches!(v.as_str(), "0" | "off" | "false" | "no") => false,
        Some(v) if matches!(v.as_str(), "1" | "on" | "true" | "yes" | "debug") => true,
        _ => setting_on,
    }
}

/// Optional `NVF_SSGI=debug`: visualizes the denoised bounce irradiance directly.
fn debug_mode() -> bool {
    crate::dev_aids::var("NVF_SSGI").is_some_and(|v| v.trim().eq_ignore_ascii_case("debug"))
}

fn strength_for_interior(interior: bool) -> f32 {
    if interior {
        SSGI_STRENGTH_INDOORS
    } else {
        SSGI_STRENGTH_OUTDOORS
    }
}

/// Camera component enabling 1-bounce HDR Screen-Space Global Illumination.
#[derive(Component, ExtractComponent, Clone, Copy, Debug)]
#[extract_app(bevy::render::RenderApp)]
pub struct ScreenSpaceGi {
    pub strength: f32,
}

impl Default for ScreenSpaceGi {
    fn default() -> Self {
        Self { strength: SSGI_STRENGTH_OUTDOORS }
    }
}

pub struct SsgiPlugin;

impl Plugin for SsgiPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "ssgi.wesl");
        app.add_plugins(ExtractComponentPlugin::<ScreenSpaceGi>::default())
            .add_systems(PostUpdate, follow_ssgi);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
        render_app
            .init_resource::<SsgiUniformBuffers>()
            .add_systems(RenderStartup, init_pipelines)
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources))
            .add_systems(
                Core3d,
                ssgi_pass
                    .in_set(Core3dSystems::EarlyPostProcess)
                    .after(crate::dlss::dlss_pass)
                    .after(crate::fsr::fsr_pass)
                    .before(bevy::post_process::bloom::bloom)
                    .before(crate::post::bright_pass_hdr),
            );
    }
}

fn follow_ssgi(sky: Option<Res<crate::sky::SkyState>>, mut cams: Query<&mut ScreenSpaceGi, With<FlyCam>>) {
    let want = strength_for_interior(sky.as_ref().is_some_and(|s| s.interior.is_some()));
    for mut gi in &mut cams {
        if gi.strength != want {
            gi.strength = want;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
struct SsgiUniform {
    params: Vec4,
    proj: Vec4,
    render_scale: Vec4,
}

#[derive(Resource, Default)]
struct SsgiUniformBuffers(HashMap<Entity, (UniformBuffer<SsgiUniform>, SsgiUniform)>);

#[derive(Resource)]
struct SsgiPipelines {
    resolve_layout: BindGroupLayoutDescriptor,
    trace_layout: BindGroupLayoutDescriptor,
    denoise_layout: BindGroupLayoutDescriptor,
    composite_layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    resolve: CachedRenderPipelineId,
    trace: CachedRenderPipelineId,
    denoise: CachedRenderPipelineId,
    denoise_wide: CachedRenderPipelineId,
    composite_base: RenderPipelineDescriptor,
    composite: HashMap<TextureFormat, CachedRenderPipelineId>,
}

#[derive(Component)]
struct SsgiView {
    format: TextureFormat,
    multi: bool,
    resolve: Option<CachedTexture>,
    raw: CachedTexture,
    denoised: CachedTexture,
    composite: CachedRenderPipelineId,
    uniform: Buffer,
    bind_groups: SsgiBindGroupCache,
}

// The layouts and sampler are fixed by init_pipelines. The keys track all
// per-view bindings, including the buffer identity rather than its contents.
type DepthUniformKey = (TextureViewId, BufferId);

#[derive(Default)]
struct SsgiBindGroupCache {
    resolve: BindGroupCache<TextureViewId, 2>,
    // A double-buffered prepass can alternate depth independently of the
    // two ViewTarget color sources.
    trace: BindGroupCache<(DepthUniformKey, TextureViewId), 4>,
    denoise: BindGroupCache<(DepthUniformKey, TextureViewId), 2>,
    denoise_wide: BindGroupCache<(DepthUniformKey, TextureViewId), 2>,
    composite: BindGroupCache<(DepthUniformKey, TextureViewId, TextureViewId), 4>,
}

struct BindGroupCache<K, const N: usize>([Option<(K, BindGroup)>; N]);

impl<K, const N: usize> Default for BindGroupCache<K, N> {
    fn default() -> Self {
        Self([const { None }; N])
    }
}

impl<K: Eq, const N: usize> BindGroupCache<K, N> {
    fn get_or_create(&mut self, key: K, create: impl FnOnce() -> BindGroup) -> &BindGroup {
        // Keep the most recently used entry at the front.
        if let Some(index) = self.0.iter().position(|entry| {
            entry.as_ref().is_some_and(|(cached, _)| *cached == key)
        }) {
            self.0[..=index].rotate_right(1);
        } else {
            self.0.rotate_right(1);
            self.0[0] = Some((key, create()));
        }
        &self.0[0].as_ref().unwrap().1
    }
}

fn init_pipelines(
    mut commands: Commands,
    device: Res<RenderDevice>,
    cache: Res<PipelineCache>,
    assets: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
) {
    let resolve_layout = BindGroupLayoutDescriptor::new(
        "ssgi_resolve_layout",
        &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (texture_depth_2d_multisampled(),)),
    );
    let trace_layout = BindGroupLayoutDescriptor::new(
        "ssgi_trace_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_depth_2d(),
                uniform_buffer::<SsgiUniform>(false),
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
            ),
        ),
    );
    let denoise_layout = BindGroupLayoutDescriptor::new(
        "ssgi_denoise_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (0, texture_depth_2d()),
                (1, uniform_buffer::<SsgiUniform>(false)),
                (4, texture_2d(TextureSampleType::Float { filterable: false })),
            ),
        ),
    );
    let composite_layout = BindGroupLayoutDescriptor::new(
        "ssgi_composite_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (0, texture_depth_2d()),
                (1, uniform_buffer::<SsgiUniform>(false)),
                (2, texture_2d(TextureSampleType::Float { filterable: true })),
                (4, texture_2d(TextureSampleType::Float { filterable: false })),
            ),
        ),
    );

    let shader = assets.load("embedded://nvforever/ssgi.wesl");
    let base = |label: &'static str, entry: &'static str| RenderPipelineDescriptor {
        label: Some(label.into()),
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.clone(),
            entry_point: Some(entry.into()),
            ..default()
        }),
        ..default()
    };

    let mut resolve_desc = base("ssgi_resolve_depth_pipeline", "resolve_depth");
    resolve_desc.layout = vec![resolve_layout.clone()];
    resolve_desc.depth_stencil = Some(DepthStencilState {
        format: RESOLVED_DEPTH_FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(CompareFunction::Always),
        stencil: default(),
        bias: default(),
    });
    if let Some(f) = resolve_desc.fragment.as_mut() {
        f.shader_defs.push("MULTISAMPLED".into());
    }
    let resolve = cache.queue_render_pipeline(resolve_desc);

    let half_target = || vec![Some(ColorTargetState { format: SSGI_FORMAT, blend: None, write_mask: ColorWrites::ALL })];
    let mut trace_desc = base("ssgi_trace_pipeline", "trace");
    trace_desc.layout = vec![trace_layout.clone()];
    if let Some(f) = trace_desc.fragment.as_mut() {
        f.targets = half_target();
    }
    let trace = cache.queue_render_pipeline(trace_desc);

    let mut denoise_desc = base("ssgi_denoise_pipeline", "denoise");
    denoise_desc.layout = vec![denoise_layout.clone()];
    if let Some(f) = denoise_desc.fragment.as_mut() {
        f.targets = half_target();
    }
    let denoise = cache.queue_render_pipeline(denoise_desc);

    let mut denoise_wide_desc = base("ssgi_denoise_wide_pipeline", "denoise_wide");
    denoise_wide_desc.layout = vec![denoise_layout.clone()];
    if let Some(f) = denoise_wide_desc.fragment.as_mut() {
        f.targets = half_target();
    }
    let denoise_wide = cache.queue_render_pipeline(denoise_wide_desc);

    let mut composite_base = base("ssgi_composite_pipeline", "composite");
    composite_base.layout = vec![composite_layout.clone()];

    let sampler = device.create_sampler(&SamplerDescriptor {
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..default()
    });

    commands.insert_resource(SsgiPipelines {
        resolve_layout,
        trace_layout,
        denoise_layout,
        composite_layout,
        sampler,
        resolve,
        trace,
        denoise,
        denoise_wide,
        composite_base,
        composite: HashMap::default(),
    });
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare(
    mut commands: Commands,
    cache: Res<PipelineCache>,
    mut pipelines: ResMut<SsgiPipelines>,
    mut textures: ResMut<TextureCache>,
    mut uniform_buffers: ResMut<SsgiUniformBuffers>,
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    mut views: Query<(
        Entity,
        &ExtractedView,
        &Msaa,
        &ScreenSpaceGi,
        Option<&ExtractedCamera>,
        Option<&crate::upscaler::prep::PreparedUpscale>,
        Option<&mut SsgiView>,
    )>,
    stale: Query<Entity, (With<SsgiView>, Without<ScreenSpaceGi>)>,
) {
    for entity in &stale {
        commands.entity(entity).remove::<SsgiView>();
    }
    uniform_buffers.0.retain(|e, _| views.contains(*e));

    for (entity, view, msaa, gi, camera, upscale, existing) in &mut views {
        let proj_x = view.clip_from_view.x_axis.x;
        let proj_y = view.clip_from_view.y_axis.y;
        let near = view.clip_from_view.w_axis.z;
        if proj_x.abs() <= 1e-4 || proj_y.abs() <= 1e-4 || near <= 0.0 {
            continue;
        }
        let multi = msaa.samples() > 1;
        let resolve = camera.and_then(|c| c.physical_target_size).filter(|_| multi).map(|target| {
            textures.get(
                &device,
                TextureDescriptor {
                    label: Some("ssgi_resolved_depth"),
                    size: Extent3d { width: target.x.max(1), height: target.y.max(1), depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: RESOLVED_DEPTH_FORMAT,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            )
        });
        if multi && resolve.is_none() {
            continue;
        }

        let format = view.target_format;
        let composite = match pipelines.composite.get(&format) {
            Some(id) => *id,
            None => {
                let mut d = pipelines.composite_base.clone();
                if let Some(f) = d.fragment.as_mut() {
                    f.targets = vec![Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL })];
                }
                let id = cache.queue_render_pipeline(d);
                pipelines.composite.insert(format, id);
                id
            }
        };

        let picture = view.viewport.zw().max(UVec2::ONE);
        let half_size = ((picture + UVec2::ONE) / 2).max(UVec2::ONE);
        let half_desc = |label: &'static str| TextureDescriptor {
            label: Some(label),
            size: Extent3d { width: half_size.x, height: half_size.y, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: SSGI_FORMAT,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        };
        let raw = textures.get(&device, half_desc("ssgi_raw"));
        let denoised = textures.get(&device, half_desc("ssgi_denoised"));

        let render_scale = match upscale {
            Some(u) if u.render_size != u.output_size => Vec4::new(
                u.render_size.x.max(1) as f32,
                u.render_size.y.max(1) as f32,
                u.output_size.x.max(1) as f32,
                u.output_size.y.max(1) as f32,
            ),
            _ => Vec4::ONE,
        };
        let strength = if debug_mode() { -4.0 } else { gi.strength };
        let uniform_val = SsgiUniform {
            params: Vec4::new(SSGI_RADIUS, strength, near, SSGI_FADE_END),
            proj: Vec4::new(proj_x, proj_y, SSGI_MAX_SCREEN_RADIUS, SSGI_FADE_START),
            render_scale,
        };
        let entry = uniform_buffers.0.entry(entity).or_insert_with(|| {
            let mut buf = UniformBuffer::from(uniform_val);
            buf.set_label(Some("ssgi_uniform"));
            buf.write_buffer(&device, &queue);
            (buf, uniform_val)
        });
        if entry.1 != uniform_val {
            entry.0.set(uniform_val);
            entry.0.write_buffer(&device, &queue);
            entry.1 = uniform_val;
        }
        let Some(buffer) = entry.0.buffer() else { continue };

        let mut prepared = SsgiView {
            format,
            multi,
            resolve,
            raw,
            denoised,
            composite,
            uniform: buffer.clone(),
            bind_groups: default(),
        };
        if let Some(mut existing) = existing {
            prepared.bind_groups = std::mem::take(&mut existing.bind_groups);
            if existing.multi && !multi {
                prepared.bind_groups.resolve = default();
            }
            *existing = prepared;
        } else {
            commands.entity(entity).insert(prepared);
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn ssgi_pass(
    view: ViewQuery<(&ViewTarget, &ViewPrepassTextures, &mut SsgiView)>,
    pipelines: Res<SsgiPipelines>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    mut ctx: RenderContext,
    mut active_logged: Local<bool>,
    mut error_logged: Local<bool>,
) {
    let (target, prepass, mut ssgi) = view.into_inner();
    let ssgi = &mut *ssgi;
    if !crate::ssao::format_matches(target, ssgi.format)
        || crate::ssao::depth_multisampled(prepass) != Some(ssgi.multi)
    {
        return;
    }
    let Some(depth_tex) = prepass.depth.as_ref() else { return };
    if depth_tex.texture.texture.size() != target.main_texture().size() {
        return;
    }
    let (Some(trace_pipe), Some(denoise_pipe), Some(denoise_wide_pipe), Some(composite_pipe)) = (
        cache.get_render_pipeline(pipelines.trace),
        cache.get_render_pipeline(pipelines.denoise),
        cache.get_render_pipeline(pipelines.denoise_wide),
        cache.get_render_pipeline(ssgi.composite),
    ) else {
        if !*error_logged {
            for (name, id) in [
                ("trace", pipelines.trace),
                ("denoise", pipelines.denoise),
                ("denoise_wide", pipelines.denoise_wide),
                ("composite", ssgi.composite),
            ] {
                if let CachedPipelineState::Err(err) = cache.get_render_pipeline_state(id) {
                    if !matches!(
                        err,
                        ShaderCacheError::ShaderImportNotYetAvailable | ShaderCacheError::ShaderNotLoaded(_)
                    ) {
                        warn!("ssgi: {name} pipeline compilation failed: {err:?}");
                        *error_logged = true;
                    }
                }
            }
        }
        return;
    };
    let resolve_pipe = if ssgi.multi {
        let Some(resolve) = ssgi.resolve.as_ref() else { return };
        if resolve.texture.size() != depth_tex.texture.texture.size() {
            return;
        }
        let Some(pipe) = cache.get_render_pipeline(pipelines.resolve) else {
            if !*error_logged {
                if let CachedPipelineState::Err(err) = cache.get_render_pipeline_state(pipelines.resolve) {
                    if !matches!(
                        err,
                        ShaderCacheError::ShaderImportNotYetAvailable | ShaderCacheError::ShaderNotLoaded(_)
                    ) {
                        warn!("ssgi: resolve pipeline compilation failed: {err:?}");
                        *error_logged = true;
                    }
                }
            }
            return;
        };
        Some((resolve, pipe))
    } else {
        None
    };

    // Core3d's Depth32Float prepass texture has only a depth aspect.
    // Its cached default view is stable, while DepthStencilAttachment
    // creates an equivalent depth-only view each frame.
    let prepass_depth_view = &depth_tex.texture.default_view;
    if !*active_logged {
        info!(
            "ssgi: active (1-bounce HDR half-res trace + plane-aware denoise, {})",
            if ssgi.multi { "MSAA resolved depth" } else { "single-sampled depth" }
        );
        *active_logged = true;
    }

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "nvf_ssgi");

    let depth_view = if let Some((resolved, resolve_pipeline)) = resolve_pipe {
        let group = ssgi.bind_groups.resolve.get_or_create(prepass_depth_view.id(), || {
            let layout = cache.get_bind_group_layout(&pipelines.resolve_layout);
            device.create_bind_group(
                "ssgi_resolve_depth_group",
                &layout,
                &BindGroupEntries::sequential((prepass_depth_view,)),
            )
        });
        let ops = Operations { load: LoadOp::Clear(0.0), store: StoreOp::Store };
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some("ssgi_resolve_depth_pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &resolved.default_view,
                depth_ops: Some(ops),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(resolve_pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        &resolved.default_view
    } else {
        prepass_depth_view
    };

    let post = target.post_process_write();
    let depth_uniform = (depth_view.id(), ssgi.uniform.id());

    let trace_group = ssgi.bind_groups.trace.get_or_create((depth_uniform, post.source.id()), || {
        let layout = cache.get_bind_group_layout(&pipelines.trace_layout);
        device.create_bind_group(
            "ssgi_trace_group",
            &layout,
            &BindGroupEntries::sequential((
                depth_view,
                ssgi.uniform.as_entire_binding(),
                post.source,
                &pipelines.sampler,
            )),
        )
    });
    let mut trace_pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("ssgi_trace_pass"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &ssgi.raw.default_view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations::default(),
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    trace_pass.set_pipeline(trace_pipe);
    trace_pass.set_bind_group(0, trace_group, &[]);
    trace_pass.draw(0..3, 0..1);
    drop(trace_pass);

    let denoise_group = ssgi.bind_groups.denoise.get_or_create(
        (depth_uniform, ssgi.raw.default_view.id()),
        || {
            let layout = cache.get_bind_group_layout(&pipelines.denoise_layout);
            device.create_bind_group(
                "ssgi_denoise_group",
                &layout,
                &BindGroupEntries::with_indices((
                    (0, depth_view),
                    (1, ssgi.uniform.as_entire_binding()),
                    (4, &ssgi.raw.default_view),
                )),
            )
        },
    );
    let mut denoise_pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("ssgi_denoise_pass"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &ssgi.denoised.default_view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations::default(),
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    denoise_pass.set_pipeline(denoise_pipe);
    denoise_pass.set_bind_group(0, denoise_group, &[]);
    denoise_pass.draw(0..3, 0..1);
    drop(denoise_pass);

    let denoise_wide_group = ssgi.bind_groups.denoise_wide.get_or_create(
        (depth_uniform, ssgi.denoised.default_view.id()),
        || {
            let layout = cache.get_bind_group_layout(&pipelines.denoise_layout);
            device.create_bind_group(
                "ssgi_denoise_wide_group",
                &layout,
                &BindGroupEntries::with_indices((
                    (0, depth_view),
                    (1, ssgi.uniform.as_entire_binding()),
                    (4, &ssgi.denoised.default_view),
                )),
            )
        },
    );
    let mut denoise_wide_pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("ssgi_denoise_wide_pass"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &ssgi.raw.default_view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations::default(),
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    denoise_wide_pass.set_pipeline(denoise_wide_pipe);
    denoise_wide_pass.set_bind_group(0, denoise_wide_group, &[]);
    denoise_wide_pass.draw(0..3, 0..1);
    drop(denoise_wide_pass);

    let composite_group = ssgi.bind_groups.composite.get_or_create(
        (depth_uniform, post.source.id(), ssgi.raw.default_view.id()),
        || {
            let layout = cache.get_bind_group_layout(&pipelines.composite_layout);
            device.create_bind_group(
                "ssgi_composite_group",
                &layout,
                &BindGroupEntries::with_indices((
                    (0, depth_view),
                    (1, ssgi.uniform.as_entire_binding()),
                    (2, post.source),
                    (4, &ssgi.raw.default_view),
                )),
            )
        },
    );
    let mut composite_pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("ssgi_composite_pass"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: post.destination,
            depth_slice: None,
            resolve_target: None,
            ops: Operations::default(),
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    composite_pass.set_pipeline(composite_pipe);
    composite_pass.set_bind_group(0, composite_group, &[]);
    composite_pass.draw(0..3, 0..1);
    drop(composite_pass);

    span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_group_cache_hits_and_rebuilds_when_bindings_change() {
        let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let device = RenderDevice::from(device);
        let layout = device.create_bind_group_layout("ssgi test layout", &[]);
        let mut cache = BindGroupCache::<_, 1>::default();
        let mut builds = 0;
        let mut create = || {
            builds += 1;
            device.create_bind_group("ssgi test group", &layout, &[])
        };
        let depth = TextureViewId::new();
        let raw = TextureViewId::new();
        let uniform = BufferId::new();
        let key = ((depth, uniform), raw);
        let original = cache.get_or_create(key, &mut create).id();
        assert_eq!(cache.get_or_create(key, &mut create).id(), original);

        let resized_depth = TextureViewId::new();
        let resized_raw = TextureViewId::new();
        let resized = ((resized_depth, uniform), resized_raw);
        let after_resize = cache.get_or_create(resized, &mut create).id();
        assert_ne!(after_resize, original);
        let new_uniform = ((resized_depth, BufferId::new()), resized_raw);
        let after_buffer_change = cache.get_or_create(new_uniform, &mut create).id();
        assert_ne!(after_buffer_change, after_resize);
        assert_eq!(cache.get_or_create(new_uniform, &mut create).id(), after_buffer_change);
        assert_eq!(builds, 3);
    }

    #[test]
    fn bind_group_cache_reuses_both_ping_pong_sources() {
        let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let device = RenderDevice::from(device);
        let layout = device.create_bind_group_layout("ssgi test layout", &[]);
        let mut cache = BindGroupCache::<_, 2>::default();
        let mut builds = 0;
        let mut create = || {
            builds += 1;
            device.create_bind_group("ssgi test group", &layout, &[])
        };
        let depth_uniform = (TextureViewId::new(), BufferId::new());
        let a = (depth_uniform, TextureViewId::new());
        let b = (depth_uniform, TextureViewId::new());
        let a_id = cache.get_or_create(a, &mut create).id();
        let b_id = cache.get_or_create(b, &mut create).id();
        assert_ne!(a_id, b_id);
        for (key, id) in [(a, a_id), (b, b_id)].into_iter().cycle().take(16) {
            assert_eq!(cache.get_or_create(key, &mut create).id(), id);
        }
        assert_eq!(builds, 2);

        let c = (depth_uniform, TextureViewId::new());
        cache.get_or_create(c, || device.create_bind_group("ssgi test group", &layout, &[]));
        assert_eq!(cache.get_or_create(b, || panic!("evicted most recently used source")).id(), b_id);
        assert_ne!(
            cache.get_or_create(a, || device.create_bind_group("ssgi test group", &layout, &[])).id(),
            a_id,
        );
    }

    #[test]
    fn trace_cache_covers_independent_depth_and_color_pairs() {
        let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let device = RenderDevice::from(device);
        let layout = device.create_bind_group_layout("ssgi test layout", &[]);
        let mut cache = SsgiBindGroupCache::default();
        let uniform = BufferId::new();
        let [depth_a, depth_b, color_a, color_b] = [(); 4].map(|()| TextureViewId::new());
        let keys = [
            ((depth_a, uniform), color_a),
            ((depth_b, uniform), color_b),
            ((depth_a, uniform), color_b),
            ((depth_b, uniform), color_a),
        ];
        let ids = keys.map(|key| {
            cache.trace.get_or_create(key, || device.create_bind_group("ssgi test group", &layout, &[])).id()
        });
        for (key, id) in keys.into_iter().zip(ids).cycle().take(16) {
            assert_eq!(cache.trace.get_or_create(key, || panic!("evicted a live depth/color pair")).id(), id);
        }
    }

    #[test]
    fn bind_groups_follow_the_prepared_view_lifetime() {
        use bevy::render::view::RetainedViewEntity;

        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let device = RenderDevice::from(device);
        let layout = device.create_bind_group_layout("ssgi test layout", &[]);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<bevy::shader::Shader>()
            .init_resource::<FullscreenShader>()
            .insert_resource(device.clone())
            .insert_resource(RenderQueue::new(queue))
            .insert_resource(PipelineCache::new(device.clone(), true))
            .init_resource::<TextureCache>()
            .init_resource::<SsgiUniformBuffers>()
            .add_systems(Startup, init_pipelines)
            .add_systems(Update, prepare);
        let views = [(); 2].map(|()| {
            app.world_mut().spawn((
                ExtractedView {
                    retained_view_entity: RetainedViewEntity::new(Entity::PLACEHOLDER.into(), None, 0),
                    clip_from_view: bevy::camera::CameraProjection::get_clip_from_view(&PerspectiveProjection::default()),
                    world_from_view: default(),
                    clip_from_world: None,
                    target_format: SSGI_FORMAT,
                    viewport: UVec4::new(0, 0, 32, 32),
                    color_grading: default(),
                    invert_culling: false,
                },
                Msaa::Off,
                ScreenSpaceGi::default(),
            )).id()
        });
        app.update();

        let key = ((TextureViewId::new(), BufferId::new()), TextureViewId::new());
        let [a, b] = views;
        let ids = views.map(|entity| {
            app.world_mut().get_mut::<SsgiView>(entity).unwrap().bind_groups.trace
                .get_or_create(key, || device.create_bind_group("ssgi test group", &layout, &[]))
                .id()
        });
        assert_ne!(ids[0], ids[1]);

        app.world_mut().entity_mut(a).remove::<ScreenSpaceGi>();
        app.update();
        assert!(app.world().get::<SsgiView>(a).is_none());
        assert_eq!(
            app.world_mut().get_mut::<SsgiView>(b).unwrap().bind_groups.trace
                .get_or_create(key, || panic!("another view's toggle invalidated this cache"))
                .id(),
            ids[1],
        );

        app.world_mut().entity_mut(a).insert(ScreenSpaceGi::default());
        assert!(app.world_mut().despawn(b));
        app.update();
        assert!(app.world().get::<SsgiView>(b).is_none());
        assert_ne!(
            app.world_mut().get_mut::<SsgiView>(a).unwrap().bind_groups.trace
                .get_or_create(key, || device.create_bind_group("ssgi test group", &layout, &[]))
                .id(),
            ids[0],
        );
    }

    fn resolved_shader(multisampled: bool) -> String {
        let source = include_str!("ssgi.wesl").replace("\r\n", "\n");
        let mut out = String::from(
            "struct FullscreenVertexOutput { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32>, };\nconst FIRST_PERSON_DEPTH_SHARE: f32 = 0.015625;\n",
        );
        for line in source.lines() {
            if line.starts_with("import ") {
                continue;
            }
            let line = if let Some(rest) = line.strip_prefix("@if(MULTISAMPLED) ") {
                if !multisampled {
                    continue;
                }
                rest
            } else if let Some(rest) = line.strip_prefix("@if(!MULTISAMPLED) ") {
                if multisampled {
                    continue;
                }
                rest
            } else {
                line
            };
            assert!(
                line.trim_start().starts_with("//") || !line.contains("@if"),
                "unhandled conditional in ssgi.wesl: {line}"
            );
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    #[test]
    fn the_shader_is_valid_wgsl_with_either_depth() {
        use wgpu::naga;
        for multisampled in [false, true] {
            let source = resolved_shader(multisampled);
            let module = naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|e| panic!("multisampled {multisampled}: {}", e.emit_to_string(&source)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::default(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("multisampled {multisampled}: {e:?}"));
            let expected: &[&str] = if multisampled {
                &["resolve_depth"]
            } else {
                &["trace", "denoise", "denoise_wide", "composite"]
            };
            for entry in expected {
                assert!(module.entry_points.iter().any(|e| e.name == *entry), "missing entry point {entry}");
            }
        }
    }

    #[test]
    fn uniform_matches_shader_layout() {
        let source = include_str!("ssgi.wesl");
        let fields = ["params: vec4<f32>,", "proj: vec4<f32>,", "render_scale: vec4<f32>,"];
        let at: Vec<usize> = fields.iter().map(|f| source.find(f).unwrap_or_else(|| panic!("{f}"))).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "uniform fields in Rust order");
        assert_eq!(<SsgiUniform as ShaderType>::min_size().get(), 3 * 16);
    }

    #[test]
    fn strength_adapts_to_interior_and_exterior() {
        assert_eq!(strength_for_interior(false), SSGI_STRENGTH_OUTDOORS);
        assert_eq!(strength_for_interior(true), SSGI_STRENGTH_INDOORS);
        assert!(strength_for_interior(false) > strength_for_interior(true));
    }

    #[test]
    fn effective_enabled_defaults_to_setting_and_respects_env_override() {
        assert!(!effective_enabled_with_env(false, None));
        assert!(effective_enabled_with_env(true, None));
        assert!(effective_enabled_with_env(false, Some("1")));
        assert!(effective_enabled_with_env(false, Some("debug")));
        assert!(effective_enabled_with_env(false, Some("true")));
        assert!(!effective_enabled_with_env(true, Some("0")));
        assert!(!effective_enabled_with_env(true, Some("off")));
        assert!(!effective_enabled_with_env(true, Some("false")));
        assert!(effective_enabled_with_env(true, Some("")));
    }

    #[test]
    fn composes_via_bevy_wesl_for_both_depth_modes() {
        use crate::mesh_blend_shader_tests::{compose, vendored_modules};
        use bevy::shader::ShaderDefVal;
        let mut modules = vendored_modules();
        for (name, source) in [
            ("nvforever/ssgi", include_str!("ssgi.wesl")),
            ("nvf_assets/first_person_depth", include_str!("../../nvf-assets/src/first_person_depth.wesl")),
        ] {
            modules.push((format!("embedded://{name}.wesl"), source.into()));
        }
        for multi in [false, true] {
            let defs = vec![ShaderDefVal::Bool("MULTISAMPLED".into(), multi)];
            let source = compose(&modules, "embedded://nvforever/ssgi.wesl", &defs);
            assert!(source.contains("trace") && source.contains("composite"), "multi {multi}");
        }
    }
}
