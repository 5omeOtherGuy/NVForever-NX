use super::path::Waypoint;
use super::report::{self, Conditions, Frame, GpuSample, SceneReport, Stats};
use super::Job;
use bevy::diagnostic::{DiagnosticsStore, SystemInfo};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::diagnostic::RenderDiagnosticsRecorded;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::PrimaryWindow;
use std::time::{Duration, Instant};

const MAX_FRAMES: usize = 250_000;
const LOAD_TIMEOUT: Duration = Duration::from_secs(120);
const GPU_DRAIN: Duration = Duration::from_millis(500);

#[derive(Resource)]
pub(crate) struct Runtime {
    job: Job,
    launched: Instant,
    phase: Phase,
    load_s: f64,
    warmup_s: f64,
    conditions: Option<Conditions>,
    frames: Vec<Frame>,
    gpu_samples: Vec<GpuSample>,
    last_gpu_import: Option<Instant>,
}

enum Phase {
    Loading,
    Warmup(Instant),
    Measuring { start: Instant, previous: Instant },
    Drain { start: Instant, end: Instant },
    Capturing(Instant),
    Done,
}

impl Runtime {
    pub(super) fn measuring(&self) -> bool {
        matches!(self.phase, Phase::Measuring { .. })
    }

    pub(super) fn new(job: Job, launched: Instant) -> Self {
        Self {
            job,
            launched,
            phase: Phase::Loading,
            load_s: 0.0,
            warmup_s: 0.0,
            conditions: None,
            frames: Vec::new(),
            gpu_samples: Vec::new(),
            last_gpu_import: None,
        }
    }

    fn gpu(&mut self, inputs: &Inputs, start: Instant, end: Instant) {
        let Some((imported, recorded)) = inputs.gpu_frame.as_ref().and_then(|r| r.0) else {
            return;
        };
        if self.last_gpu_import == Some(imported) {
            return;
        }
        self.last_gpu_import = Some(imported);
        if !(start..end).contains(&recorded) {
            return;
        }
        let mut wall_ms = None;
        let mut passes_ms = std::collections::BTreeMap::new();
        for diagnostic in inputs.diagnostics.iter() {
            let Some(name) = diagnostic
                .path()
                .as_str()
                .strip_prefix("render/")
                .and_then(|s| s.strip_suffix("/elapsed_gpu"))
            else {
                continue;
            };
            let Some(m) = diagnostic
                .measurement()
                .filter(|m| m.time == imported && m.value.is_finite() && m.value >= 0.0)
            else {
                continue;
            };
            if name == "zz:wall" {
                wall_ms = Some(m.value);
            } else if !name.contains('/') && !name.starts_with("zz:") && !name.starts_with("enc:") {
                passes_ms.insert(name.to_owned(), m.value);
            }
        }
        if wall_ms.is_some() || !passes_ms.is_empty() {
            self.gpu_samples.push(GpuSample {
                recorded_elapsed_ns: nanos(recorded - start),
                wall_ms,
                passes_ms,
            });
        }
    }

    fn save(&mut self) -> Result<(), String> {
        let frames = std::mem::take(&mut self.frames);
        if frames.is_empty() {
            return Err("benchmark produced no measured frames".into());
        }
        self.gpu_samples
            .sort_unstable_by_key(|s| s.recorded_elapsed_ns);
        report::write_json(
            &self.job.report,
            &SceneReport {
                path: self.job.scene.clone(),
                load_s: self.load_s,
                warmup_s: self.warmup_s,
                conditions: self
                    .conditions
                    .take()
                    .ok_or("benchmark window metadata unavailable")?,
                stats: Stats::from_frames(frames.iter().map(|f| f.duration_ns)),
                frames,
                gpu_samples: std::mem::take(&mut self.gpu_samples),
                workload: self.job.torture.map(super::torture::Workload::descriptor),
            },
        )
    }
}

#[derive(SystemParam)]
pub(super) struct Inputs<'w, 's> {
    window: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    adapter: Option<Res<'w, RenderAdapterInfo>>,
    graphics: Res<'w, crate::graphics::Graphics>,
    sky: Res<'w, crate::sky::SkyState>,
    drawn: Option<Res<'w, crate::upscaler::UpscaleDrawn>>,
    clock: Res<'w, crate::perf_overlay::split::SplitClock>,
    budget: Option<Res<'w, crate::memory_budget::MemoryBudget>>,
    diagnostics: Res<'w, DiagnosticsStore>,
    gpu_frame: Option<Res<'w, RenderDiagnosticsRecorded>>,
    entities: Query<'w, 's, Entity>,
    args: Res<'w, crate::Args>,
    streamer: Res<'w, crate::world::Streamer>,
    lod: Res<'w, crate::lod::LodState>,
    pipelines: Res<'w, crate::pipeline_gate::PipelineGate>,
    simulation: Option<Res<'w, super::torture::Simulation>>,
}

impl Inputs<'_, '_> {
    fn conditions(&self, msaa_samples: u32) -> Result<Conditions, String> {
        let window = self.window.single().map_err(|e| e.to_string())?;
        let cpu = SystemInfo::default().cpu;
        let adapter = self.adapter.as_deref();
        Ok(Conditions {
            cpu: (!cpu.is_empty()).then_some(cpu),
            adapter: adapter.map(|a| a.name.clone()),
            backend: adapter.map(|a| format!("{:?}", a.backend)),
            driver: adapter.map(|a| format!("{} {}", a.driver, a.driver_info)),
            width_px: window.resolution.physical_width(),
            height_px: window.resolution.physical_height(),
            present_mode: format!("{:?}", window.present_mode),
            graphics: self.graphics.describe(),
            sun_shadows: self.sky.shadows,
            lamp_shadows: format!(
                "{:?}",
                self.args
                    .light_shadows
                    .unwrap_or(crate::light_shadows::LightShadowMode::Off)
            ),
            upscaler_requested: self.graphics.upscaler.describe(),
            upscaler_drawn: self
                .drawn
                .as_ref()
                .and_then(|d| d.get())
                .map(|v| format!("{v:?}")),
            msaa_samples,
            fov_degrees: self.args.fov,
            stream_radius: self.streamer.radius,
            plugins: self.args.plugins.clone(),
        })
    }
}

fn nanos(span: Duration) -> u64 {
    u64::try_from(span.as_nanos()).unwrap_or(u64::MAX)
}

fn pose(t: &mut Transform, cam: &mut crate::fly::FlyCam, p: Waypoint) {
    t.translation = crate::world::game_to_bevy().transform_point(Vec3::new(p.x, p.y, p.z));
    cam.yaw = -p.yaw.to_radians();
    cam.pitch = p.pitch.to_radians();
    t.rotation = Quat::from_euler(EulerRot::YXZ, cam.yaw, cam.pitch, 0.0);
}

pub(super) fn tick(
    mut run: ResMut<Runtime>,
    mut camera: Query<(&mut Transform, &mut crate::fly::FlyCam, &Msaa), crate::fly::WorldCamera>,
    inputs: Inputs,
    mut commands: Commands,
    mut exit: MessageWriter<AppExit>,
) {
    let now = Instant::now();
    let cpu = inputs.clock.0.take();
    let result = (|| -> Result<(), String> {
        match run.phase {
            Phase::Loading => {
                if now - run.launched >= LOAD_TIMEOUT {
                    return Err("benchmark start cell loading timed out".into());
                }
                if run.job.synthetic() || (inputs.streamer.settled && inputs.lod.gen_pending() == 0)
                {
                    run.load_s = (now - run.launched).as_secs_f64();
                    run.phase = Phase::Warmup(now);
                }
            }
            Phase::Warmup(began) => {
                let elapsed = (now - began).as_secs_f64();
                let warmup = run.job.scene.warmup_secs;
                if elapsed > warmup + LOAD_TIMEOUT.as_secs_f64() {
                    return Err("benchmark render pipeline warmup timed out".into());
                }
                if elapsed >= warmup
                    && inputs.pipelines.frames() >= 2
                    && inputs.pipelines.busy() == 0
                {
                    let (_, _, msaa) = camera.single().map_err(|e| e.to_string())?;
                    run.conditions = Some(inputs.conditions(msaa.samples())?);
                    let start = Instant::now();
                    run.warmup_s = (start - began).as_secs_f64();
                    info!(
                        "benchmark {}: load {:.2} s, warmup {:.2} s",
                        run.job.scene.id, run.load_s, run.warmup_s
                    );
                    run.phase = Phase::Measuring {
                        start,
                        previous: start,
                    };
                }
            }
            Phase::Measuring { start, previous } => {
                if run.frames.len() == MAX_FRAMES {
                    return Err("benchmark exceeded the frame capture limit".into());
                }
                let vram = inputs.budget.as_ref().and_then(|b| b.vram_use_mb);
                run.frames.push(Frame {
                    duration_ns: nanos(now - previous),
                    main_thread_ms: cpu.main,
                    render_thread_ms: cpu.render,
                    surface_wait_ms: cpu.wait,
                    loaded_cells: inputs.streamer.loaded.len(),
                    entities: inputs.entities.iter().len(),
                    vram_used_mib: vram.map(|(use_mb, _)| use_mb),
                    vram_budget_mib: vram.map(|(_, budget)| budget),
                    physics_step_ms: inputs.simulation.as_ref().and_then(|sim| sim.step_ms),
                });
                run.gpu(&inputs, start, now);
                let (mut transform, mut cam, _) = camera.single_mut().map_err(|e| e.to_string())?;
                let elapsed = (now - start).as_secs_f64();
                pose(&mut transform, &mut cam, run.job.scene.pose(elapsed));
                run.phase = if elapsed >= run.job.scene.duration() {
                    Phase::Drain { start, end: now }
                } else {
                    Phase::Measuring {
                        start,
                        previous: now,
                    }
                };
            }
            Phase::Drain { start, end } => {
                run.gpu(&inputs, start, end);
                if now - end >= GPU_DRAIN {
                    run.save()?;
                    if let Some(path) = run.job.screenshot.clone() {
                        commands.spawn(Screenshot::primary_window()).observe(
                            move |capture: On<ScreenshotCaptured>,
                                  mut exit: MessageWriter<AppExit>| {
                                let result = (|| -> Result<(), String> {
                                    let rgb = capture
                                        .image
                                        .clone()
                                        .try_into_dynamic()
                                        .map_err(|e| e.to_string())?
                                        .to_rgb8();
                                    let mut encoder = png::Encoder::new(
                                        report::writer(&path)?,
                                        rgb.width(),
                                        rgb.height(),
                                    );
                                    encoder.set_color(png::ColorType::Rgb);
                                    let mut writer =
                                        encoder.write_header().map_err(|e| e.to_string())?;
                                    writer
                                        .write_image_data(rgb.as_raw())
                                        .map_err(|e| e.to_string())?;
                                    writer.finish().map_err(|e| e.to_string())
                                })();
                                exit.write(exit_status(result));
                            },
                        );
                        run.phase = Phase::Capturing(now);
                    } else {
                        exit.write(AppExit::Success);
                        run.phase = Phase::Done;
                    }
                }
            }
            Phase::Capturing(since) if now - since >= Duration::from_secs(20) => {
                return Err("benchmark screenshot timed out".into())
            }
            Phase::Capturing(_) | Phase::Done => {}
        }
        Ok(())
    })();
    if result.is_err() {
        run.phase = Phase::Done;
        exit.write(exit_status(result));
    }
}

pub(crate) fn exit_status(result: Result<(), String>) -> AppExit {
    match result {
        Ok(()) => AppExit::Success,
        Err(e) => {
            eprintln!("benchmark: {e}");
            AppExit::error()
        }
    }
}
