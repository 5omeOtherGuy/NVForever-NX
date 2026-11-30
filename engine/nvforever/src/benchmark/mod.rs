//! Serial benchmark orchestration. Each scene starts a fresh engine process.

mod path;
mod report;
mod runtime;
mod torture;

pub(crate) use runtime::{exit_status, Runtime};
pub(crate) use torture::Pool;

use crate::{graphics::Preset, Args};
use bevy::prelude::*;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const WEATHER_SEED: u64 = crate::sky::DEFAULT_WEATHER_SEED;

fn is_ttw(selection: &str) -> bool {
    matches!(
        selection,
        "ttw" | "ttw-megaton-night" | "ttw-dc-ruins" | "ttw-capital-stream"
    )
}

fn ttw_loaded(plugins: &[String]) -> bool {
    ["Fallout3.esm", "TaleOfTwoWastelands.esm"]
        .iter()
        .all(|master| plugins.iter().any(|p| p.eq_ignore_ascii_case(master)))
}

const TTW_REQUIRED: &str =
    "TTW requires Fallout3.esm and TaleOfTwoWastelands.esm in the active load order";

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Job {
    scene: path::Scene,
    preset: String,
    builtin: bool,
    ttw: bool,
    torture: Option<torture::Workload>,
    report: PathBuf,
    screenshot: Option<PathBuf>,
}

pub(crate) fn compare(paths: &[PathBuf]) -> Result<(), String> {
    let before: report::Report = report::read_json(&paths[0])?;
    let after = report::read_json(&paths[1])?;
    print!("{}", before.compare(&after)?);
    Ok(())
}

fn preset_name(preset: Preset) -> &'static str {
    match preset {
        Preset::Vanilla => "vanilla",
        Preset::Enhanced => "enhanced",
    }
}

fn presets(args: &Args) -> Result<Vec<Preset>, String> {
    let presets = if args.benchmark_presets.is_empty() {
        vec![args.graphics.unwrap_or(Preset::Vanilla)]
    } else {
        args.benchmark_presets.clone()
    };
    if presets.len() > 2 || (presets.len() == 2 && presets[0] == presets[1]) {
        return Err("benchmark presets must be distinct".into());
    }
    Ok(presets)
}

pub(crate) fn run(args: &Args, selection: &str, line: &[String]) -> Result<(), String> {
    if cfg!(target_os = "android") {
        return Err("benchmark runs require the desktop executable".into());
    }
    let (scenes, builtin) = path::Suite::load(selection)?;
    let ttw = is_ttw(selection);
    if torture::selection(selection) && args.benchmark_actors {
        return Err("torture scenes use their own procedural rigs".into());
    }
    let presets = presets(args)?;
    let install = crate::setup::game_install(args.data.as_deref())?;
    let out = match &args.benchmark_out {
        Some(path) => path.clone(),
        None => fnv_install::EngineHome::default_root()
            .ok_or("benchmark output requires --benchmark-out when no engine home is available")?
            .join("benchmarks")
            .join(uuid::Uuid::new_v4().to_string()),
    };
    let out = std::path::absolute(&out).map_err(|e| e.to_string())?;
    fnv_install::guard_write(&out, Some(&install)).map_err(|e| e.to_string())?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::create_dir(&out).map_err(|e| {
        format!(
            "benchmark requires a new output directory ({}): {e}",
            out.display()
        )
    })?;
    if args.benchmark_screenshots {
        std::fs::create_dir(out.join("screenshots")).map_err(|e| e.to_string())?;
    }
    let revision = revision();
    let mut report = report::Report {
        schema_version: report::SCHEMA_VERSION,
        engine_version: env!("CARGO_PKG_VERSION").to_owned(),
        engine_revision: revision.as_ref().ok().cloned(),
        revision_unavailable: revision.err().map(str::to_owned),
        builtin,
        actors: args.benchmark_actors,
        weather_seed: WEATHER_SEED,
        skipped: Vec::new(),
        presets: Vec::new(),
    };
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    for preset in presets {
        let name = preset_name(preset);
        let mut results = Vec::new();
        for scene in &scenes {
            eprintln!("benchmark: {name} / {}", scene.id);
            let stem = format!("{name}-{}", scene.id);
            let job = Job {
                scene: scene.clone(),
                preset: name.to_owned(),
                builtin,
                ttw,
                torture: torture::selection(selection)
                    .then(|| torture::Workload::named(&scene.id))
                    .flatten(),
                report: out.join(format!(".{stem}.json")),
                screenshot: args
                    .benchmark_screenshots
                    .then(|| out.join("screenshots").join(format!("{stem}.png"))),
            };
            let mut command = Command::new(&executable);
            command
                .args(&line[1..])
                .arg("--benchmark-job")
                .stdin(Stdio::piped());
            // Test aids can move the camera, override the renderer or write extra output.
            for (key, _) in std::env::vars_os() {
                if key.to_str().is_some_and(|key| {
                    let key = key.to_ascii_uppercase();
                    key.starts_with("NVF_PLAY_TEST_") || key == "NVF_PLAY_AIDS_FROM_SCRIPTS"
                }) {
                    command.env_remove(key);
                }
            }
            command
                .env("NVF_PLAY_TEST_PROFILE_ENCODERS", "1")
                .env("NVF_REPORTS", "0");
            let payload = serde_json::to_vec(&job).map_err(|e| e.to_string())?;
            let mut child = command.spawn().map_err(|e| format!("{stem}: {e}"))?;
            if let Err(e) = child
                .stdin
                .take()
                .expect("piped child stdin")
                .write_all(&payload)
            {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{stem}: {e}"));
            }
            let deadline = Instant::now() + Duration::from_secs(900);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => break,
                    Ok(Some(status)) => return Err(format!("{stem} exited with {status}")),
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(100))
                    }
                    wait => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!(
                            "{stem}: {}",
                            wait.err()
                                .map_or_else(|| "scene timed out".into(), |e| e.to_string())
                        ));
                    }
                }
            }
            let result: Option<report::SceneReport> = report::read_json(&job.report)?;
            let Some(result) = result else {
                if !ttw {
                    return Err(format!("{stem}: missing scene capture"));
                }
                report.skipped.push(format!("{stem} — {TTW_REQUIRED}"));
                std::fs::remove_file(&job.report).map_err(|e| e.to_string())?;
                continue;
            };
            if result.path.id != job.scene.id || result.frames.is_empty() {
                return Err(format!("{stem}: incomplete scene capture"));
            }
            results.push(result);
        }
        if !results.is_empty() {
            report
                .presets
                .push(report::PresetReport::new(name.to_owned(), results));
        }
    }
    report::write_json(&out.join("benchmark.json"), &report)?;
    let markdown = report.markdown();
    let mut summary = report::writer(&out.join("benchmark.md"))?;
    summary
        .write_all(markdown.as_bytes())
        .and_then(|_| summary.flush())
        .map_err(|e| e.to_string())?;
    for preset in &report.presets {
        for scene in &preset.scenes {
            let path = out.join(format!(".{}-{}.json", preset.name, scene.path.id));
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
        }
    }
    println!("{markdown}");
    eprintln!("benchmark complete: {}", out.display());
    Ok(())
}

fn revision() -> Result<String, &'static str> {
    let built = std::env::current_exe()
        .and_then(std::fs::metadata)
        .and_then(|m| m.modified())
        .ok();
    crate::frame_telemetry::git_paths::engine_revision(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        built,
    )
}

impl Job {
    pub(crate) fn receive(args: &mut Args) -> Result<Self, String> {
        let mut data = Vec::new();
        std::io::stdin()
            .take(1 << 20)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        let job: Job =
            serde_json::from_slice(&data).map_err(|e| format!("invalid benchmark job: {e}"))?;
        job.scene.validate()?;
        let start = job.scene.waypoints[0];
        args.world.clone_from(&job.scene.world);
        args.cell.clone_from(&job.scene.cell);
        args.hour = job.scene.hour;
        args.weather = Some(job.scene.weather.clone());
        args.weather_seed = Some(WEATHER_SEED);
        args.day = Some(job.scene.day);
        args.pos = Some(format!("{},{},{}", start.x, start.y, start.z));
        args.eye_height = 0.0;
        args.heading = start.yaw;
        args.pitch = start.pitch;
        args.time_scale = 0.0;
        args.no_actors = !args.benchmark_actors;
        if args.benchmark_actors {
            args.npc_packages = vec!["all".into()];
            args.npc_timescale = 0.0;
        }
        args.no_overlay = true;
        args.no_music = true;
        args.no_sound = true;
        args.no_voice = true;
        args.frame_generation = Some(crate::frame_gen::FrameGenKind::Off);
        args.graphics = Some(Preset::from_str(&job.preset, false)?);
        if !args.no_sun_shadows && args.sun_shadows.is_none() {
            args.sun_shadows = Some(crate::shadow_rate::SunShadowMode::Quality);
        }
        if job.builtin {
            args.plugins = vec!["FalloutNV.esm".into()];
            args.mo2 = None;
            args.mod_layers.clear();
        }
        if matches!(job.scene.id.as_str(), "strip-night" | "ttw-megaton-night")
            && (job.builtin || job.ttw)
            && args.light_shadows.is_none()
        {
            args.light_shadows = Some(crate::light_shadows::LightShadowMode::Performance);
        }
        if job.synthetic() {
            args.no_lod = true;
            args.no_lodgen = true;
            args.no_grass = true;
            args.no_sun_shadows = true;
            args.sun_shadows = None;
        }
        Ok(job)
    }

    pub(crate) fn builtin(&self) -> bool {
        self.builtin
    }

    pub(crate) fn ttw(&self) -> bool {
        self.ttw
    }

    pub(crate) fn synthetic(&self) -> bool {
        self.torture.is_some()
    }
    pub(crate) fn skip_if_missing_ttw(&self, plugins: &[String]) -> Option<AppExit> {
        if !self.ttw || ttw_loaded(plugins) {
            return None;
        }
        eprintln!("benchmark: {} skipped. {TTW_REQUIRED}", self.scene.id);
        Some(exit_status(report::write_json(
            &self.report,
            &None::<report::SceneReport>,
        )))
    }

    pub(crate) fn apply_graphics(&self, graphics: &mut crate::graphics::Graphics) {
        if self.builtin && self.scene.id == "hoover-vista" && self.preset == "enhanced" {
            graphics.volumetric_clouds = true;
        }
        if self.torture == Some(torture::Workload::Overdraw) {
            graphics.volumetric_clouds = true;
            graphics.volumetric_light = true;
            graphics.water_reflections = true;
            graphics.water_effects = true;
        }
    }

    pub(crate) fn validate_world(
        &self,
        world: &crate::world::WorldData,
        interior: bool,
    ) -> Result<(), String> {
        if self.synthetic() {
            return Ok(());
        }
        let cell = &self.scene.cell;
        let grid = cell
            .split_once(',')
            .and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)));
        let cell_exists = world
            .index
            .cell_by_name(cell)
            .is_some_and(|c| c.world.is_none() || c.world == Some(world.world))
            || grid.is_some_and(|g| world.grid_cell(g).is_some());
        if !cell_exists {
            return Err(format!(
                "{}: no cell {cell} in {}",
                self.scene.id, self.scene.world
            ));
        }
        if !interior {
            for p in &self.scene.waypoints {
                let grid = fnv_world::cell_of(p.x, p.y);
                if world.grid_cell(grid).is_none() {
                    return Err(format!(
                        "{}: waypoint {},{} is outside mapped cells",
                        self.scene.id, p.x, p.y
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn install(app: &mut App, job: Job, start: Instant) {
    crate::graphics::ensure_render_diagnostics(app);
    if let Some(workload) = job.torture {
        torture::install(app, workload);
    }
    app.add_plugins(crate::pipeline_gate::PipelineGatePlugin)
        .insert_resource(Runtime::new(job, start))
        .insert_resource(bevy::winit::WinitSettings::continuous())
        .add_systems(Update, runtime::tick.before(crate::fly::fly));
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn ttw_is_opt_in_and_requires_both_active_masters() {
        let (stock, _) = path::Suite::load("all").unwrap();
        assert!(stock.iter().all(|scene| !is_ttw(&scene.id)));
        let (ttw, stock_only) = path::Suite::load("ttw").unwrap();
        assert_eq!(ttw.len(), 3);
        assert!(!stock_only);
        assert!(!ttw_loaded(&[
            "FalloutNV.esm".into(),
            "Fallout3.esm".into()
        ]));
        assert!(!ttw_loaded(&["TaleOfTwoWastelands.esm".into()]));
        assert!(ttw_loaded(&[
            "FALLOUT3.ESM".into(),
            "TaleOfTwoWastelands.esm".into()
        ]));
    }

    #[test]
    fn benchmark_cli_selects_its_own_mode_and_validates_presets() {
        let parse = |opts: &[&str]| {
            let line = std::iter::once("nvforever")
                .chain(opts.iter().copied())
                .map(String::from)
                .collect();
            Args::try_parse_from(crate::with_default_mode(line))
        };
        let args = parse(&["--benchmark=all", "--benchmark-presets", "vanilla,enhanced"]).unwrap();
        assert!(!args.play && !args.menu);
        assert_eq!(presets(&args).unwrap(), [Preset::Vanilla, Preset::Enhanced]);
        let duplicate = parse(&[
            "--benchmark",
            "all",
            "--benchmark-presets",
            "vanilla,vanilla",
        ])
        .unwrap();
        assert!(presets(&duplicate).is_err());
        assert!(parse(&["--benchmark", "all", "--auto-fly", "4000"]).is_err());
        assert!(
            !parse(&["--benchmark-compare", "left.json", "right.json"])
                .unwrap()
                .play
        );
    }
}
