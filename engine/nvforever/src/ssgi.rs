//! 1-bounce linear HDR Screen-Space Global Illumination (the `ssgi` row, docs/design/graphics-enhanced.md §3.27; #3827).
//!
//! Runs on the main [`FlyCam`] view in [`Core3dSystems::EarlyPostProcess`] after any
//! temporal upscaler (`dlss_pass`, `fsr_pass`) and before `bloom`, `bright_pass_hdr`, and
//! tonemapping:
//! 1. If the prepass depth is multisampled, resolves sample 0 once to a single-sampled
//!    depth target.
//! 2. `prefilter` (#5222): per half-resolution texel, the emitter light of its drawn texels
//!    (skipping sky, `FIRST_PERSON_DEPTH`, and `SCREEN_MARK`) and an emitter normal; then
//!    `downsample` makes the light's levels ([`LIGHT_MIPS`]).
//! 3. `trace`: half-resolution horizon-based diffuse indirect radiance march over nearby lit
//!    surfaces (`SSGI_RADIUS`), reading the prefilter's light and normals at each step.
//! 4. `denoise`: half-resolution 4×4 reverse-Z plane-aware bilateral filter matching `ssao.wesl`.
//! 5. `composite`: full-resolution depth-aware 2×2 upsample modulated by estimated surface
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
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, Buffer,
    CachedPipelineState, CachedRenderPipelineId, ColorTargetState, ColorWrites, CompareFunction,
    DepthStencilState, Extent3d, FilterMode, FragmentState, LoadOp, Operations, PipelineCache,
    RenderPassColorAttachment, RenderPassDepthStencilAttachment, RenderPassDescriptor,
    RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages,
    ShaderType, StoreOp, TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType,
    TextureUsages, TextureViewDescriptor, UniformBuffer,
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
/// The prefilter's light levels at most (#5222): the trace's widest emitter footprint, 16 picture
/// pixels across 1.4 times, is level 3.5 of a native half texel (ssgi.wesl `prefiltered_light`).
const LIGHT_MIPS: u32 = 5;

/// The light levels a half-resolution target of `size` gets: [`LIGHT_MIPS`], fewer when it is
/// too small for them (each level halves it, down to 1 texel).
fn light_mips(size: UVec2) -> u32 {
    (u32::BITS - size.max_element().max(1).leading_zeros()).min(LIGHT_MIPS)
}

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
    prefilter_layout: BindGroupLayoutDescriptor,
    downsample_layout: BindGroupLayoutDescriptor,
    trace_layout: BindGroupLayoutDescriptor,
    denoise_layout: BindGroupLayoutDescriptor,
    composite_layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    /// The resolve, prefilter, downsample, trace and two denoise pipelines, queued by
    /// [`prepare`] the first time a view carries [`ScreenSpaceGi`]: with the row off (every
    /// preset) none is compiled.
    queued: Option<SsgiPipelineIds>,
    /// Their descriptors until then, in that order.
    pending: [RenderPipelineDescriptor; 6],
    composite_base: RenderPipelineDescriptor,
    composite: HashMap<TextureFormat, CachedRenderPipelineId>,
}

#[derive(Clone, Copy)]
struct SsgiPipelineIds {
    resolve: CachedRenderPipelineId,
    prefilter: CachedRenderPipelineId,
    downsample: CachedRenderPipelineId,
    trace: CachedRenderPipelineId,
    denoise: CachedRenderPipelineId,
    denoise_wide: CachedRenderPipelineId,
}

impl SsgiPipelines {
    /// The pipeline ids, queueing the pipelines on the first call.
    fn ids(&mut self, cache: &PipelineCache) -> SsgiPipelineIds {
        *self.queued.get_or_insert_with(|| {
            let [resolve, prefilter, downsample, trace, denoise, denoise_wide] =
                self.pending.clone().map(|d| cache.queue_render_pipeline(d));
            SsgiPipelineIds { resolve, prefilter, downsample, trace, denoise, denoise_wide }
        })
    }
}

#[derive(Component)]
struct SsgiView {
    format: TextureFormat,
    multi: bool,
    resolve: Option<CachedTexture>,
    /// The prefilter's light (with [`light_mips`] levels) and emitter normals.
    light: CachedTexture,
    normals: CachedTexture,
    raw: CachedTexture,
    denoised: CachedTexture,
    composite: CachedRenderPipelineId,
    uniform: Buffer,
}

fn init_pipelines(
    mut commands: Commands,
    device: Res<RenderDevice>,
    assets: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
) {
    let resolve_layout = BindGroupLayoutDescriptor::new(
        "ssgi_resolve_layout",
        &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (texture_depth_2d_multisampled(),)),
    );
    let prefilter_layout = BindGroupLayoutDescriptor::new(
        "ssgi_prefilter_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (0, texture_depth_2d()),
                (1, uniform_buffer::<SsgiUniform>(false)),
                (2, texture_2d(TextureSampleType::Float { filterable: true })),
            ),
        ),
    );
    let downsample_layout = BindGroupLayoutDescriptor::new(
        "ssgi_downsample_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (3, sampler(SamplerBindingType::Filtering)),
                (7, texture_2d(TextureSampleType::Float { filterable: true })),
            ),
        ),
    );
    let trace_layout = BindGroupLayoutDescriptor::new(
        "ssgi_trace_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (0, texture_depth_2d()),
                (1, uniform_buffer::<SsgiUniform>(false)),
                (3, sampler(SamplerBindingType::Filtering)),
                (5, texture_2d(TextureSampleType::Float { filterable: true })),
                (6, texture_2d(TextureSampleType::Float { filterable: false })),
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

    let half_target = || vec![Some(ColorTargetState { format: SSGI_FORMAT, blend: None, write_mask: ColorWrites::ALL })];
    let mut prefilter_desc = base("ssgi_prefilter_pipeline", "prefilter");
    prefilter_desc.layout = vec![prefilter_layout.clone()];
    if let Some(f) = prefilter_desc.fragment.as_mut() {
        f.targets = [half_target(), half_target()].concat();
    }
    let mut downsample_desc = base("ssgi_downsample_pipeline", "downsample");
    downsample_desc.layout = vec![downsample_layout.clone()];
    if let Some(f) = downsample_desc.fragment.as_mut() {
        f.targets = half_target();
    }
    let mut trace_desc = base("ssgi_trace_pipeline", "trace");
    trace_desc.layout = vec![trace_layout.clone()];
    if let Some(f) = trace_desc.fragment.as_mut() {
        f.targets = half_target();
    }

    let mut denoise_desc = base("ssgi_denoise_pipeline", "denoise");
    denoise_desc.layout = vec![denoise_layout.clone()];
    if let Some(f) = denoise_desc.fragment.as_mut() {
        f.targets = half_target();
    }

    let mut denoise_wide_desc = base("ssgi_denoise_wide_pipeline", "denoise_wide");
    denoise_wide_desc.layout = vec![denoise_layout.clone()];
    if let Some(f) = denoise_wide_desc.fragment.as_mut() {
        f.targets = half_target();
    }

    let mut composite_base = base("ssgi_composite_pipeline", "composite");
    composite_base.layout = vec![composite_layout.clone()];

    // Linear between the light levels too: the trace reads a fractional level (`prefiltered_light`).
    let sampler = device.create_sampler(&SamplerDescriptor {
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..default()
    });

    commands.insert_resource(SsgiPipelines {
        resolve_layout,
        prefilter_layout,
        downsample_layout,
        trace_layout,
        denoise_layout,
        composite_layout,
        sampler,
        queued: None,
        pending: [resolve_desc, prefilter_desc, downsample_desc, trace_desc, denoise_desc, denoise_wide_desc],
        composite_base,
        composite: HashMap::default(),
    });
}

/// The half-resolution targets' size: half the drawn texels each way. Under an upscaler the
/// world is drawn at its render size and the depth expanded to the picture's, so the trace and
/// denoise stages work on the render size's half (#5222: the picture's half cost 2.25 times the
/// pixels at FSR Quality, 4 times at Performance, for no more drawn detail). `upscaled` is the
/// upscaler's (render, output) size.
fn half_size(picture: UVec2, upscaled: Option<(UVec2, UVec2)>) -> UVec2 {
    let drawn = match upscaled {
        Some((render, output)) if render != output => render,
        _ => picture,
    };
    ((drawn.max(UVec2::ONE) + UVec2::ONE) / 2).max(UVec2::ONE)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare(
    mut commands: Commands,
    cache: Res<PipelineCache>,
    mut pipelines: ResMut<SsgiPipelines>,
    mut textures: ResMut<TextureCache>,
    mut uniform_buffers: ResMut<SsgiUniformBuffers>,
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    views: Query<(
        Entity,
        &ExtractedView,
        &Msaa,
        &ScreenSpaceGi,
        Option<&ExtractedCamera>,
        Option<&crate::upscaler::prep::PreparedUpscale>,
    )>,
    stale: Query<Entity, (With<SsgiView>, Without<ScreenSpaceGi>)>,
) {
    for entity in &stale {
        commands.entity(entity).remove::<SsgiView>();
    }
    uniform_buffers.0.retain(|e, _| views.contains(*e));
    if !views.is_empty() {
        pipelines.ids(&cache);
    }

    for (entity, view, msaa, gi, camera, upscale) in &views {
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

        let upscaled = upscale.map(|u| (u.render_size, u.output_size));
        let half_size = half_size(view.viewport.zw(), upscaled);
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
        let normals = textures.get(&device, half_desc("ssgi_emitter_normals"));
        let light = textures.get(
            &device,
            TextureDescriptor { mip_level_count: light_mips(half_size), ..half_desc("ssgi_emitter_light") },
        );

        let render_scale = match upscaled {
            Some((render, output)) if render != output => Vec4::new(
                render.x.max(1) as f32,
                render.y.max(1) as f32,
                output.x.max(1) as f32,
                output.y.max(1) as f32,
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

        commands.entity(entity).insert(SsgiView {
            format,
            multi,
            resolve,
            light,
            normals,
            raw,
            denoised,
            composite,
            uniform: buffer.clone(),
        });
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn ssgi_pass(
    view: ViewQuery<(&ViewTarget, &ViewPrepassTextures, &SsgiView)>,
    pipelines: Res<SsgiPipelines>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    mut ctx: RenderContext,
    mut active_logged: Local<bool>,
    mut error_logged: Local<bool>,
) {
    let (target, prepass, ssgi) = view.into_inner();
    let Some(ids) = pipelines.queued else { return };
    if !crate::ssao::format_matches(target, ssgi.format)
        || crate::ssao::depth_multisampled(prepass) != Some(ssgi.multi)
    {
        return;
    }
    let Some(depth_tex) = prepass.depth.as_ref() else { return };
    if depth_tex.texture.texture.size() != target.main_texture().size() {
        return;
    }
    let (
        Some(prefilter_pipe),
        Some(downsample_pipe),
        Some(trace_pipe),
        Some(denoise_pipe),
        Some(denoise_wide_pipe),
        Some(composite_pipe),
    ) = (
        cache.get_render_pipeline(ids.prefilter),
        cache.get_render_pipeline(ids.downsample),
        cache.get_render_pipeline(ids.trace),
        cache.get_render_pipeline(ids.denoise),
        cache.get_render_pipeline(ids.denoise_wide),
        cache.get_render_pipeline(ssgi.composite),
    ) else {
        if !*error_logged {
            for (name, id) in [
                ("prefilter", ids.prefilter),
                ("downsample", ids.downsample),
                ("trace", ids.trace),
                ("denoise", ids.denoise),
                ("denoise_wide", ids.denoise_wide),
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
        let Some(pipe) = cache.get_render_pipeline(ids.resolve) else {
            if !*error_logged {
                if let CachedPipelineState::Err(err) = cache.get_render_pipeline_state(ids.resolve) {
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

    let Some(prepass_depth_view) = prepass.depth_only_view() else { return };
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
        let layout = cache.get_bind_group_layout(&pipelines.resolve_layout);
        let group = device.create_bind_group(
            "ssgi_resolve_depth_group",
            &layout,
            &BindGroupEntries::sequential((prepass_depth_view,)),
        );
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
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        &resolved.default_view
    } else {
        prepass_depth_view
    };

    let post = target.post_process_write();
    let uniform_binding = ssgi.uniform.as_entire_binding();

    // Sub-spans (`nvf_ssgi/trace` and so on, logged with `--log-frame-times`): each stage's cost.
    // The prefilter: the emitter light and normals once per half texel, then the light's levels.
    let stage = diagnostics.time_span(ctx.command_encoder(), "prefilter");
    let prefilter_layout = cache.get_bind_group_layout(&pipelines.prefilter_layout);
    let prefilter_group = device.create_bind_group(
        "ssgi_prefilter_group",
        &prefilter_layout,
        &BindGroupEntries::with_indices(((0, depth_view), (1, uniform_binding.clone()), (2, post.source))),
    );
    let level_view = |level: u32| {
        ssgi.light.texture.create_view(&TextureViewDescriptor {
            label: Some("ssgi_emitter_light_level"),
            base_mip_level: level,
            mip_level_count: Some(1),
            ..default()
        })
    };
    let top = level_view(0);
    let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("ssgi_prefilter_pass"),
        color_attachments: &[
            Some(RenderPassColorAttachment {
                view: &top,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            }),
            Some(RenderPassColorAttachment {
                view: &ssgi.normals.default_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            }),
        ],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(prefilter_pipe);
    pass.set_bind_group(0, &prefilter_group, &[]);
    pass.draw(0..3, 0..1);
    drop(pass);
    let downsample_layout = cache.get_bind_group_layout(&pipelines.downsample_layout);
    let mut above = top;
    for level in 1..ssgi.light.texture.mip_level_count() {
        let below = level_view(level);
        let group = device.create_bind_group(
            "ssgi_downsample_group",
            &downsample_layout,
            &BindGroupEntries::with_indices(((3, &pipelines.sampler), (7, &above))),
        );
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some("ssgi_downsample_pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &below,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(downsample_pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        above = below;
    }
    stage.end(ctx.command_encoder());

    let trace_layout = cache.get_bind_group_layout(&pipelines.trace_layout);
    let trace_group = device.create_bind_group(
        "ssgi_trace_group",
        &trace_layout,
        &BindGroupEntries::with_indices((
            (0, depth_view),
            (1, uniform_binding.clone()),
            (3, &pipelines.sampler),
            (5, &ssgi.light.default_view),
            (6, &ssgi.normals.default_view),
        )),
    );
    let stage = diagnostics.time_span(ctx.command_encoder(), "trace");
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
    trace_pass.set_bind_group(0, &trace_group, &[]);
    trace_pass.draw(0..3, 0..1);
    drop(trace_pass);
    stage.end(ctx.command_encoder());

    let denoise_layout = cache.get_bind_group_layout(&pipelines.denoise_layout);
    let denoise_group = device.create_bind_group(
        "ssgi_denoise_group",
        &denoise_layout,
        &BindGroupEntries::with_indices((
            (0, depth_view),
            (1, uniform_binding.clone()),
            (4, &ssgi.raw.default_view),
        )),
    );
    let stage = diagnostics.time_span(ctx.command_encoder(), "denoise");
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
    denoise_pass.set_bind_group(0, &denoise_group, &[]);
    denoise_pass.draw(0..3, 0..1);
    drop(denoise_pass);
    stage.end(ctx.command_encoder());

    let denoise_wide_group = device.create_bind_group(
        "ssgi_denoise_wide_group",
        &denoise_layout,
        &BindGroupEntries::with_indices((
            (0, depth_view),
            (1, uniform_binding.clone()),
            (4, &ssgi.denoised.default_view),
        )),
    );
    let stage = diagnostics.time_span(ctx.command_encoder(), "denoise_wide");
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
    denoise_wide_pass.set_bind_group(0, &denoise_wide_group, &[]);
    denoise_wide_pass.draw(0..3, 0..1);
    drop(denoise_wide_pass);
    stage.end(ctx.command_encoder());

    let composite_layout = cache.get_bind_group_layout(&pipelines.composite_layout);
    let composite_group = device.create_bind_group(
        "ssgi_composite_group",
        &composite_layout,
        &BindGroupEntries::with_indices((
            (0, depth_view),
            (1, uniform_binding),
            (2, post.source),
            (4, &ssgi.raw.default_view),
        )),
    );
    let stage = diagnostics.time_span(ctx.command_encoder(), "composite");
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
    composite_pass.set_bind_group(0, &composite_group, &[]);
    composite_pass.draw(0..3, 0..1);
    drop(composite_pass);
    stage.end(ctx.command_encoder());

    span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;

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
                &["prefilter", "downsample", "trace", "denoise", "denoise_wide", "composite"]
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
    fn the_half_targets_follow_the_drawn_size() {
        let picture = UVec2::new(3840, 2160);
        assert_eq!(half_size(picture, None), UVec2::new(1920, 1080), "native: the picture's half");
        let quality = Some((UVec2::new(2560, 1440), picture));
        assert_eq!(half_size(picture, quality), UVec2::new(1280, 720), "FSR Quality: the render size's half");
        let performance = Some((UVec2::new(1920, 1080), picture));
        assert_eq!(half_size(picture, performance), UVec2::new(960, 540), "Performance");
        assert_eq!(half_size(picture, Some((picture, picture))), UVec2::new(1920, 1080), "native AA: the picture's half");
        assert_eq!(half_size(UVec2::new(1281, 721), None), UVec2::new(641, 361), "odd sizes round up");
        assert_eq!(half_size(UVec2::ZERO, None), UVec2::ONE, "never empty");
    }

    #[test]
    fn the_light_gets_its_levels_down_to_one_texel() {
        assert_eq!(light_mips(UVec2::new(960, 540)), LIGHT_MIPS);
        assert_eq!(light_mips(UVec2::new(8, 3)), 4, "8, 4, 2, 1");
        assert_eq!(light_mips(UVec2::new(16, 1)), LIGHT_MIPS);
        assert_eq!(light_mips(UVec2::ONE), 1);
        assert_eq!(light_mips(UVec2::ZERO), 1);
    }

    #[test]
    fn the_trace_reads_the_prefilter_not_the_picture() {
        let source = include_str!("ssgi.wesl").replace("
", "
");
        let march = &source[source.find("fn march_slice_side(").unwrap()..source.find("fn resolve_depth(").unwrap()];
        // #5222: one light read and one normal read a step, from the prefilter's targets.
        assert!(march.contains("prefiltered_light(st, step_px)") && march.contains("emitter_normal(st, q_pos)"), "{march}");
        assert!(!march.contains("textureSample") && !march.contains("emitter_normal_at"), "no picture taps or depth normals in the march");
        assert_eq!(march.matches("raw_depth_at(").count(), 1, "one depth read a step");
        // The levels the trace may read stay within what prepare makes.
        assert!(source.contains("let top = f32(textureNumLevels(light_tex) - 1);"));
    }

    #[test]
    fn the_shader_maps_half_texels_through_the_drawn_size() {
        let source = include_str!("ssgi.wesl").replace("
", "
");
        // Every stage finds its picture pixel through `half_origin`, and the composite its
        // half texel through `pitch()`: none may assume the targets are the picture's half.
        assert_eq!(source.matches("let px = half_origin(half);").count(), 3, "trace, denoise, denoise_wide");
        assert!(!source.contains("half * 2;"), "no stage takes half * 2 as its picture pixel");
        assert!(!source.contains("q * 2 - px"), "tap offsets go through the drawn size");
        assert!(source.contains("let t = vec2<f32>(px) * 0.5 / pitch();"), "the composite's half texel");
        assert_eq!(source.matches("if z >= fade_end() * BEYOND_FADE {").count(), 2, "both denoise stages skip far pixels");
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
