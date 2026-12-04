//! The settings sweep's measuring, in its engine process (#5229; docs/design/benchmark-mode.md,
//! "Settings sweep"). Once warm-up is over (runtime.rs [`Phase::Sweep`]) the camera stands at
//! the scene's first key and [`drive`] walks the plan's steps (sweep.rs `Plan::steps`): for
//! each, the variant's rows set through the settings registry as a change on the page would
//! set them, a wait until the pipeline gate reports nothing pending and streaming has settled,
//! a window of [`WINDOW`] whose frames and GPU samples runtime.rs keeps as it keeps a scene's,
//! and the rows put back. A window in which a pipeline was still compiling is measured again
//! (sweep_report.rs `measure_again`). The results go to the job's report file, which the driver
//! turns into `sweep.json` and `sweep.md`.
//!
//! Nothing here writes the player's INI: the rows were registered with no file to write
//! (settings.rs `register_for_benchmark`, `setup_rows_only` lets go of it after reading).
//!
//! [`Phase::Sweep`]: super::runtime

use super::sweep::{self, Plan, Request, Row, Value};
use super::sweep_report::{self, Machine, Measurement, NotMeasured, Raw, Step};
use super::Runtime;
use bevy::prelude::*;
use nvf_play::settings::Settings;
use std::time::{Duration, Instant};

/// How long each measurement's window is [design, #5229].
pub(crate) const WINDOW: Duration = Duration::from_secs(3);
/// The least time from a change to its window, whatever the gate says [design: the issue's
/// note that `--graphics-cycle` skipped only half a second and read high after a switch].
const SETTLE_MIN: Duration = Duration::from_secs(1);
/// Render frames the gate must report after a change before its count is trusted (the main
/// world's reading may be a frame or two old: pipeline_gate.rs).
const SETTLE_FRAMES: u32 = 2;
/// A change that has not settled by then is not measured.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);
/// GPU timestamps arrive a few frames late (runtime.rs's drain).
const GPU_DRAIN: Duration = Duration::from_millis(500);
/// The measuring stops here, so the short run with its loading stays within its stated
/// ceiling of ten minutes; the variants left are listed as not measured, and a last baseline
/// is still measured.
pub(crate) const MEASURE_CEILING: Duration = Duration::from_secs(9 * 60);

/// Why variants are left when the measuring reached [`MEASURE_CEILING`].
const CEILING: &str = "the short run's ten-minute ceiling was reached first";

#[derive(Clone, Copy, Debug)]
enum Stage {
    /// Set the step's rows (nothing for a baseline).
    Apply,
    /// Wait for the gate and streaming: since when, and the gate's render frames then.
    Settle { since: Instant, gate_frames: u32 },
    /// The window is open: when it began, the pipelines asked for then, whether any was busy.
    Measure { start: Instant, asked: u32, busy: bool },
    /// The window is shut; GPU samples still come in.
    Drain { end: Instant, compiled: bool },
}

#[derive(Resource)]
struct SweepRun {
    plan: Plan,
    rows: Vec<Row>,
    steps: Vec<Option<usize>>,
    at: usize,
    stage: Stage,
    remeasured: u32,
    results: Vec<Step>,
    not_measured: Vec<NotMeasured>,
    began: Instant,
    baseline_rows: std::collections::BTreeMap<String, String>,
    /// What the upscaler did not draw of the request at the baseline, if anything.
    upscaler_at_baseline: Option<String>,
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, drive.after(super::runtime::tick));
}

/// One step of the sweep a frame, once warm-up is over.
fn drive(world: &mut World) {
    if !world.get_resource::<Runtime>().is_some_and(Runtime::sweeping) {
        return;
    }
    let Some(mut run) = world.remove_resource::<SweepRun>() else {
        start(world);
        return;
    };
    let now = Instant::now();
    let gate = world.resource::<crate::pipeline_gate::PipelineGate>().clone();
    match run.stage {
        Stage::Apply => apply(world, &mut run, now),
        Stage::Settle { since, gate_frames } => {
            let streamed = world.resource::<crate::world::Streamer>().settled && world.resource::<crate::lod::LodState>().gen_pending() == 0;
            if streamed && settled_for_window(now - since, gate.frames().saturating_sub(gate_frames), gate.busy()) {
                if let Some(why) = run.step_variant().and_then(|_| upscaler_changed(world, run.upscaler_at_baseline.as_deref())) {
                    run.skip_step(world, why);
                } else {
                    world.resource_mut::<Runtime>().begin_window(now);
                    run.stage = Stage::Measure { start: now, asked: gate.asked(), busy: false };
                }
            } else if now - since >= SETTLE_TIMEOUT {
                let why = format!("did not settle within {} s ({} pipelines still compiling)", SETTLE_TIMEOUT.as_secs(), gate.busy());
                if run.step_variant().is_none() {
                    error!("benchmark sweep: a baseline {why}");
                    world.write_message(AppExit::error());
                    return;
                }
                run.skip_step(world, why);
            }
        }
        Stage::Measure { start, asked, busy } => {
            let busy = busy || gate.busy() > 0;
            if now - start >= WINDOW {
                world.resource_mut::<Runtime>().end_window(now);
                run.stage = Stage::Drain { end: now, compiled: busy || gate.asked() != asked };
            } else {
                run.stage = Stage::Measure { start, asked, busy };
            }
        }
        Stage::Drain { end, compiled } => {
            if now - end >= GPU_DRAIN {
                let (frames, gpu) = world.resource_mut::<Runtime>().take_window();
                let measurement = Measurement::from_window(&frames, &gpu);
                if sweep_report::measure_again(compiled, run.remeasured) {
                    run.remeasured += 1;
                    info!("benchmark sweep: a pipeline compiled during the window of {}; measured again", run.step_name());
                    run.stage = Stage::Settle { since: now, gate_frames: gate.frames() };
                } else {
                    info!("benchmark sweep: {}: {}", run.step_name(), line(&measurement, compiled));
                    run.results.push(Step { variant: run.step_variant(), measurement, remeasured: run.remeasured, compiled });
                    run.next_step(world);
                }
            }
        }
    }
    if run.at >= run.steps.len() {
        finish(world, run);
    } else {
        world.insert_resource(run);
    }
}

/// Whether a change has settled enough for its window: [`SETTLE_MIN`] past, two render frames
/// reported since and no pipeline pending (streaming is checked beside it).
pub(crate) fn settled_for_window(since: Duration, gate_frames: u32, busy: u32) -> bool {
    since >= SETTLE_MIN && gate_frames >= SETTLE_FRAMES && busy == 0
}

/// The plan, from the rows as they stand after warm-up (the upscaler's status exists by then),
/// and the steps; the plan's left-out rows are the report's first not-measured entries.
fn start(world: &mut World) {
    let request = world.resource::<Request>().clone();
    let rows = sweep::describe(world);
    let plan = sweep::plan_rows(nvf_play::settings_layout::SECTIONS, &rows, request.mode, &request.rows);
    let steps = plan.steps();
    let not_measured = plan.skipped.iter().map(|s| NotMeasured { key: s.key.to_owned(), choice: s.choice.clone(), reason: s.reason.clone() }).collect();
    info!(
        "benchmark sweep: {} variants, {} baselines, {} rows or choices left out; each window {} s",
        plan.variants.len(),
        steps.iter().filter(|s| s.is_none()).count(),
        plan.skipped.len(),
        WINDOW.as_secs()
    );
    let run = SweepRun {
        upscaler_at_baseline: upscaler_changed(world, None),
        baseline_rows: crate::settings::benchmark_texts(world),
        plan,
        rows,
        steps,
        at: 0,
        stage: Stage::Apply,
        remeasured: 0,
        results: Vec::new(),
        not_measured,
        began: Instant::now(),
    };
    world.insert_resource(run);
}

/// Set the step's rows, in order (the rows it needs first). A row that cannot be set, or a
/// row still greyed once the rows it needs are set, leaves the variant not measured.
fn apply(world: &mut World, run: &mut SweepRun, now: Instant) {
    let gate_frames = world.resource::<crate::pipeline_gate::PipelineGate>().frames();
    let Some(v) = run.step_variant() else {
        run.stage = Stage::Settle { since: now, gate_frames };
        return;
    };
    if now - run.began >= MEASURE_CEILING {
        // The variants left are listed; the last baseline is still measured.
        let last = run.steps.len() - 1;
        for step in run.at..last {
            if let Some(v) = run.steps[step] {
                let row = run.plan.variants[v].row();
                run.not_measured.push(NotMeasured { key: row.key.to_owned(), choice: Some(row.text.clone()), reason: CEILING.into() });
            }
        }
        info!("benchmark sweep: {CEILING}; {} variants left", last - run.at);
        run.at = last;
        run.stage = Stage::Settle { since: now, gate_frames };
        return;
    }
    let changes = run.plan.variants[v].changes.clone();
    let checks_greyed = run.plan.variants[v].greyed_now.is_some();
    for (n, change) in changes.iter().enumerate() {
        let measured_row = n + 1 == changes.len();
        let result = if measured_row && checks_greyed {
            // Greyed at the baseline while a row it needs was not set: the game's answer now.
            greyed(world, change.key).map_or(Ok(()), |status| Err(format!("still greyed once the rows it needs are set: {status}")))
        } else {
            Ok(())
        }
        .and_then(|()| set_value(world, change.key, &change.value));
        if let Err(why) = result {
            restore(world, &run.rows, &changes[..n]);
            run.not_measured.push(NotMeasured { key: run.plan.variants[v].row().key.to_owned(), choice: Some(run.plan.variants[v].row().text.clone()), reason: why.clone() });
            info!("benchmark sweep: {} not measured: {why}", run.step_name());
            run.at += 1;
            return;
        }
    }
    run.stage = Stage::Settle { since: now, gate_frames };
}

impl SweepRun {
    fn step_variant(&self) -> Option<usize> {
        self.steps.get(self.at).copied().flatten()
    }

    /// The step as the log names it.
    fn step_name(&self) -> String {
        match self.step_variant() {
            None => format!("baseline {}", self.steps[..=self.at.min(self.steps.len() - 1)].iter().filter(|s| s.is_none()).count()),
            Some(v) => {
                let variant = &self.plan.variants[v];
                let row = variant.row();
                let mut name = format!("variant {} ({} = {}", v + 1, row.key, row.text);
                for c in &variant.changes[..variant.changes.len() - 1] {
                    name.push_str(&format!(", with {} = {}", c.key, c.text));
                }
                name.push(')');
                name
            }
        }
    }

    /// The step's variant is not measured, for `why`: its rows go back and the next step
    /// follows.
    fn skip_step(&mut self, world: &mut World, why: String) {
        info!("benchmark sweep: {} not measured: {why}", self.step_name());
        if let Some(v) = self.step_variant() {
            let row = self.plan.variants[v].row();
            self.not_measured.push(NotMeasured { key: row.key.to_owned(), choice: Some(row.text.clone()), reason: why });
        }
        self.next_step(world);
    }

    /// Put the step's rows back and go on.
    fn next_step(&mut self, world: &mut World) {
        if let Some(v) = self.step_variant() {
            let changes = self.plan.variants[v].changes.clone();
            restore(world, &self.rows, &changes);
        }
        self.remeasured = 0;
        self.at += 1;
        self.stage = Stage::Apply;
    }
}

/// Put `changes`' rows back to their baseline values, the last set first (a row before the
/// rows it needs, while they still hold).
fn restore(world: &mut World, rows: &[Row], changes: &[sweep::Change]) {
    for change in changes.iter().rev() {
        let Some(row) = rows.iter().find(|r| r.key == change.key) else { continue };
        if let Err(why) = set_value(world, row.key, &row.baseline) {
            warn!("benchmark sweep: {} could not be put back to {}: {why}", row.key, change.baseline);
        }
    }
}

/// Why row `key` is greyed now (`Settings::disabled_status`), if it is.
fn greyed(world: &World, key: &str) -> Option<&'static str> {
    let settings = world.resource::<Settings>();
    settings.disabled_status(world, settings.index(key)?)
}

/// Set row `key` to `value` as a change on the page would (`nvf_play::settings`'s `flip`,
/// `pick`, `set_slider`: logged `settings: <key> <value>`; the INI is not written, for the
/// run has none). Nothing is done when it already holds the value.
fn set_value(world: &mut World, key: &str, value: &Value) -> Result<(), String> {
    let settings = world.resource::<Settings>();
    let i = settings.index(key).ok_or_else(|| sweep::NOT_REGISTERED.to_owned())?;
    if let Some(status) = settings.disabled_status(world, i) {
        return Err(format!("greyed: {status}"));
    }
    let setting = settings.list()[i];
    let list = settings.choices(i);
    match value {
        Value::Switch(on) => {
            if (setting.get)(world) != *on {
                nvf_play::settings::flip(world, i).ok_or("not taken")?;
            }
        }
        Value::Choice(name) => {
            let list = list.ok_or("not a list")?;
            if (list.chosen)(world) != *name && !nvf_play::settings::pick(world, i, name) {
                let why = world.resource::<Settings>().choice_unavailable(world, i, name);
                return Err(why.unwrap_or_else(|| "not taken".into()));
            }
        }
        Value::Part(v) => {
            nvf_play::settings::set_slider(world, i, *v).ok_or("not taken")?;
        }
    }
    Ok(())
}

/// What the upscaler does not draw of the request, when it differs from `at_baseline`: a
/// choice that cannot draw here (FSR without its support, review point 3) or DLSS until a
/// restart (review point 4). The plan leaves such choices out already (sweep.rs
/// `upscaler_reach`); this catches what the plan could not see.
fn upscaler_changed(world: &World, at_baseline: Option<&str>) -> Option<String> {
    let requested = world.get_resource::<crate::graphics::Graphics>()?.upscaler;
    let status = world.get_resource::<crate::upscaler::UpscalerStatus>()?;
    let now = (status.effective() != requested || status.restart_pending()).then(|| status.describe(requested));
    match (now, at_baseline) {
        (Some(now), Some(before)) if now == before => None,
        (Some(now), _) => Some(format!("the upscaler asked for does not draw: {now}")),
        (None, _) => None,
    }
}

/// A measurement's log line.
fn line(m: &Measurement, compiled: bool) -> String {
    let opt = |v: Option<f64>| v.map_or_else(|| "-".to_owned(), |v| format!("{v:.2}"));
    format!(
        "frame {:.2} ms, GPU {} ms, main thread {} ms, render thread {} ms over {} frames{}",
        m.frame_ms,
        opt(m.gpu_ms),
        opt(m.main_thread_ms),
        opt(m.render_thread_ms),
        m.frames,
        if compiled { " (a pipeline still compiled)" } else { "" }
    )
}

/// The sweep is over: its results to the job's report file, then the process ends.
fn finish(world: &mut World, run: SweepRun) {
    let request = world.resource::<Request>().clone();
    let runtime = world.resource::<Runtime>();
    let (scene, preset, path) = runtime.sweep_target();
    let machine = runtime.conditions().map_or_else(Machine::default, |c| Machine {
        cpu: c.cpu.clone(),
        adapter: c.adapter.clone(),
        backend: c.backend.clone(),
        driver: c.driver.clone(),
        width_px: c.width_px,
        height_px: c.height_px,
    });
    let measured = run.results.iter().filter(|s| s.variant.is_some()).count();
    let elapsed = run.began.elapsed();
    let raw = Raw {
        mode: request.mode.name().to_owned(),
        baseline_source: request.baseline.id().to_owned(),
        scene: scene.to_owned(),
        preset: preset.to_owned(),
        machine,
        baseline_rows: run.baseline_rows,
        variants: run.plan.variant_infos(),
        steps: run.results,
        not_measured: run.not_measured,
        headings: run.plan.headings.iter().map(|(h, why)| ((*h).to_owned(), why.clone())).collect(),
        window_s: WINDOW.as_secs_f64(),
        elapsed_s: elapsed.as_secs_f64(),
    };
    let path = path.to_owned();
    info!("benchmark sweep: done: {measured} of {} variants measured in {:.0} s", run.plan.variants.len(), elapsed.as_secs_f64());
    let result = super::report::write_json(&path, &Some(raw));
    world.resource_mut::<Runtime>().finish();
    world.write_message(super::exit_status(result));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_measured_once_the_gate_and_the_clock_agree() {
        let s = Duration::from_millis;
        assert!(!settled_for_window(s(500), 10, 0), "too soon after the change");
        assert!(!settled_for_window(s(1500), 1, 0), "the gate has not reported twice since");
        assert!(!settled_for_window(s(1500), 5, 3), "pipelines still compiling");
        assert!(settled_for_window(s(1000), 2, 0));
    }

    #[test]
    fn the_stated_ceiling_leaves_time_for_loading() {
        assert!(MEASURE_CEILING < Duration::from_secs(600));
        assert!(WINDOW + SETTLE_MIN + GPU_DRAIN < Duration::from_secs(10), "a step stays short");
    }
}
