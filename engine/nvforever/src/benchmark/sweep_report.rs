//! The settings sweep's measurements and report (#5229; docs/design/benchmark-mode.md,
//! "Settings sweep"): what the sweep's engine process measured ([`Raw`]), the noise rule, the
//! comparison of each variant with the baselines around it, the ranking, and the report as
//! `sweep.json` ([`SweepReport`]) and `sweep.md` ([`SweepReport::markdown`]). Everything here
//! is plain data, so the rules are tested without a renderer.

use super::report::{Frame, GpuSample};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The report's schema; a change that breaks a reader raises it.
pub(crate) const SCHEMA_VERSION: u32 = 1;

/// A difference is real when it is more than this many times the noise ([`noise`]) ...
pub(crate) const NOISE_FACTOR: f64 = 2.0;
/// ... and more than this many milliseconds [design, #5229].
pub(crate) const FLOOR_MS: f64 = 0.2;

/// How many passes a row's line names, those that moved most.
const TOP_PASSES: usize = 3;

/// One measurement's means over its window, in milliseconds: the frame (start to start), the
/// GPU (the render diagnostics' whole-frame span, `zz:wall`), the main thread and the render
/// thread (the performance overlay's split clock), and each GPU pass.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct Measurement {
    pub frames: usize,
    pub frame_ms: f64,
    pub gpu_ms: Option<f64>,
    pub main_thread_ms: Option<f64>,
    pub render_thread_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub passes_ms: BTreeMap<String, f64>,
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = values.fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| sum / n as f64)
}

impl Measurement {
    /// The means of one window's frames and GPU samples (runtime.rs fills both as a benchmark
    /// scene's are filled).
    pub(crate) fn from_window(frames: &[Frame], gpu: &[GpuSample]) -> Self {
        let mut passes: BTreeMap<String, (f64, usize)> = BTreeMap::new();
        for sample in gpu {
            for (pass, ms) in &sample.passes_ms {
                let entry = passes.entry(pass.clone()).or_default();
                entry.0 += ms;
                entry.1 += 1;
            }
        }
        Self {
            frames: frames.len(),
            frame_ms: mean(frames.iter().map(|f| f.duration_ns as f64 / 1e6)).unwrap_or(0.0),
            gpu_ms: mean(gpu.iter().filter_map(|s| s.wall_ms)),
            main_thread_ms: mean(frames.iter().filter_map(|f| f.main_thread_ms.map(f64::from))),
            render_thread_ms: mean(frames.iter().filter_map(|f| f.render_thread_ms.map(f64::from))),
            passes_ms: passes.into_iter().map(|(k, (s, n))| (k, s / n as f64)).collect(),
        }
    }

    fn metric(&self, m: Metric) -> Option<f64> {
        match m {
            Metric::Frame => (self.frames > 0).then_some(self.frame_ms),
            Metric::Gpu => self.gpu_ms,
            Metric::Main => self.main_thread_ms,
            Metric::Render => self.render_thread_ms,
        }
    }
}

/// The four times the sweep compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Metric {
    Frame,
    Gpu,
    Main,
    Render,
}

/// One value per time, in milliseconds; `None` where it was not measured.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct Times {
    pub frame_ms: Option<f64>,
    pub gpu_ms: Option<f64>,
    pub main_thread_ms: Option<f64>,
    pub render_thread_ms: Option<f64>,
}

impl Times {
    fn get(&self, m: Metric) -> Option<f64> {
        match m {
            Metric::Frame => self.frame_ms,
            Metric::Gpu => self.gpu_ms,
            Metric::Main => self.main_thread_ms,
            Metric::Render => self.render_thread_ms,
        }
    }

    fn from_fn(f: impl Fn(Metric) -> Option<f64>) -> Self {
        Self { frame_ms: f(Metric::Frame), gpu_ms: f(Metric::Gpu), main_thread_ms: f(Metric::Main), render_thread_ms: f(Metric::Render) }
    }
}

/// Whether a difference is real: more than [`NOISE_FACTOR`] times the noise ([`noise`]) and
/// more than [`FLOOR_MS`] [design, #5229]. Without a noise (fewer than two baselines) nothing
/// is real.
pub(crate) fn is_real(delta: f64, noise: Option<f64>) -> bool {
    noise.is_some_and(|noise| delta.abs() > NOISE_FACTOR * noise && delta.abs() > FLOOR_MS)
}

/// Whether a window is measured again: a pipeline was still compiling in it (the gate counted
/// one busy, or a new one was asked for), and it has not been measured again
/// [`MAX_REMEASURES`] times already. A window measured that often anyway is kept, marked.
pub(crate) fn measure_again(compiled: bool, remeasured: u32) -> bool {
    compiled && remeasured < MAX_REMEASURES
}

/// How many times a window in which a pipeline compiled is measured again.
pub(crate) const MAX_REMEASURES: u32 = 2;

/// What one step of the sweep measured: a baseline, or a variant by its index in the plan.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct Step {
    /// `None`: a baseline.
    pub variant: Option<usize>,
    pub measurement: Measurement,
    /// Windows measured again because a pipeline compiled in them.
    pub remeasured: u32,
    /// The window kept still had a pipeline compiling (after [`MAX_REMEASURES`]).
    pub compiled: bool,
    /// The window kept still had the world loading, fading or unloading something (cells,
    /// the full-detail ring, distant objects: sweep_run.rs `still_busy`).
    #[serde(default)]
    pub loading: bool,
}

/// A planned variant as the report names it (sweep.rs `Variant`).
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct VariantInfo {
    pub key: String,
    pub label: String,
    pub value: String,
    pub baseline: String,
    /// The rows it needs, set with it: (key, value).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<(String, String)>,
    /// The variant it is compared with (an index into the variants); `None`: the baselines.
    pub reference: Option<usize>,
    /// Only the reference of the rows that need it.
    #[serde(default)]
    pub reference_only: bool,
}

/// A row, or a choice of it, the sweep did not measure, and why.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct NotMeasured {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    pub reason: String,
}

/// The machine and the run, as the engine process saw them (no path, user or plugin name).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct Machine {
    pub cpu: Option<String>,
    pub adapter: Option<String>,
    pub backend: Option<String>,
    pub driver: Option<String>,
    pub width_px: u32,
    pub height_px: u32,
}

/// What the sweep's engine process hands its driver (the job's hidden report file).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct Raw {
    pub mode: String,
    pub baseline_source: String,
    pub scene: String,
    pub preset: String,
    pub machine: Machine,
    /// Every swept row's value at the baseline, as the INI would keep it.
    pub baseline_rows: BTreeMap<String, String>,
    pub variants: Vec<VariantInfo>,
    pub steps: Vec<Step>,
    pub not_measured: Vec<NotMeasured>,
    /// Display headings left out, and why.
    pub headings: Vec<(String, String)>,
    pub window_s: f64,
    pub elapsed_s: f64,
    /// The performance overlay drawn in every window, as `--benchmark-overlay` set it.
    #[serde(default)]
    pub overlay: bool,
}

/// One measured row in the report, against the baselines around it (or its reference).
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct RowResult {
    pub rank: usize,
    pub key: String,
    pub label: String,
    pub value: String,
    pub baseline: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<(String, String)>,
    /// "the baselines" or "variant n" (its reference, the rows it needs alone).
    pub against: String,
    pub measurement: Measurement,
    /// The change in each time.
    pub delta: Times,
    /// Which changes are real ([`is_real`]).
    pub real: RealTimes,
    /// The GPU passes that moved most: (pass, change in ms).
    pub passes: Vec<(String, f64)>,
    pub remeasured: u32,
    pub compiled: bool,
    #[serde(default)]
    pub loading: bool,
}

/// [`is_real`] for each time.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct RealTimes {
    pub frame: bool,
    pub gpu: bool,
    pub main_thread: bool,
    pub render_thread: bool,
}

impl RealTimes {
    fn any(&self) -> bool {
        self.frame || self.gpu || self.main_thread || self.render_thread
    }
}

/// `sweep.json`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct SweepReport {
    pub schema_version: u32,
    pub engine_version: String,
    pub engine_revision: Option<String>,
    pub revision_unavailable: Option<String>,
    pub mode: String,
    pub baseline_source: String,
    pub scene: String,
    pub preset: String,
    pub machine: Machine,
    pub window_s: f64,
    pub duration_s: f64,
    /// The performance overlay drawn in every window, as `--benchmark-overlay` set it.
    pub overlay: bool,
    pub noise_factor: f64,
    pub floor_ms: f64,
    pub baseline_rows: BTreeMap<String, String>,
    pub baselines: Vec<Measurement>,
    /// The noise per time: the largest difference between two neighbouring baselines
    /// ([`noise`]).
    pub noise: Times,
    pub rows: Vec<RowResult>,
    pub not_measured: Vec<NotMeasured>,
    pub headings_left_out: Vec<(String, String)>,
    /// What this slice of the sweep does not measure at all, and why.
    pub out_of_scope: Vec<(String, String)>,
}

/// What the short run of this slice does not do (docs/design/benchmark-mode.md).
pub(crate) const OUT_OF_SCOPE: &[(&str, &str)] = &[
    ("the long run (--benchmark-sweep long)", "not measured yet: only its plan is printed (--benchmark-sweep-plan)"),
    ("rows that take effect at the next start", "each needs a process of its own, which comes with the long run"),
    ("uploading the report", "not part of the sweep yet (#5090)"),
    ("a launcher entry", "not offered yet"),
];

/// The noise of the baselines' `m`: the largest difference between two neighbouring
/// baselines (measured one after the other, a few variants apart); `None` with fewer than two
/// [design, #5229]. A variant is compared with the baselines around it, so what matters is
/// how far a baseline moves from one to the next, not how far the first and the last of a
/// run drifted apart: the spread of all of them (the rule before) counted that drift too.
pub(crate) fn noise(baselines: &[&Measurement], m: Metric) -> Option<f64> {
    let values: Vec<f64> = baselines.iter().filter_map(|b| b.metric(m)).collect();
    values.windows(2).map(|w| (w[1] - w[0]).abs()).reduce(f64::max)
}

/// How many baselines on each side of a variant its reference is taken from.
pub(crate) const AROUND: usize = 2;

/// The baselines around step `at`: the [`AROUND`] nearest before and after (fewer at the
/// ends).
fn around(steps: &[Step], at: usize) -> Vec<&Measurement> {
    let before = steps[..at].iter().rev().filter(|s| s.variant.is_none()).take(AROUND);
    let after = steps[at + 1..].iter().filter(|s| s.variant.is_none()).take(AROUND);
    before.chain(after).map(|s| &s.measurement).collect()
}

/// The median of `values` (the mean of the middle two for an even count); `None` for none.
pub(crate) fn median(values: impl Iterator<Item = f64>) -> Option<f64> {
    let mut v: Vec<f64> = values.collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// Step `at`'s change from the baselines around it ([`around`]: the median of up to four, so
/// one baseline caught off its usual value does not move every variant beside it [design,
/// #5229; observed 2026-12-04 on the VM: single baselines 0.3 ms under the rest, each right
/// after a row with much to release or rebuild was put back]), per time and per pass.
fn change(steps: &[Step], at: usize) -> (Times, BTreeMap<String, f64>) {
    let base = around(steps, at);
    let m = &steps[at].measurement;
    let times = Times::from_fn(|metric| {
        let around = median(base.iter().filter_map(|b| b.metric(metric)))?;
        Some(m.metric(metric)? - around)
    });
    let pass_around = |pass: &str| median(base.iter().map(|b| b.passes_ms.get(pass).copied().unwrap_or(0.0))).unwrap_or(0.0);
    let mut passes = BTreeMap::new();
    for (pass, ms) in &m.passes_ms {
        passes.insert(pass.clone(), ms - pass_around(pass));
    }
    // A pass the baselines drew and the variant does not: all of its time is saved.
    for b in &base {
        for pass in b.passes_ms.keys() {
            if !m.passes_ms.contains_key(pass) {
                passes.insert(pass.clone(), -pass_around(pass));
            }
        }
    }
    (times, passes)
}

impl Raw {
    /// The report: the noise, each measured variant's change (from the baselines around it,
    /// less its reference's change where it has one), ranked; the build's revision is the
    /// driver's.
    pub(crate) fn analyse(self, revision: Result<String, &str>) -> SweepReport {
        let baselines: Vec<&Measurement> = self.steps.iter().filter(|s| s.variant.is_none()).map(|s| &s.measurement).collect();
        let noise = Times::from_fn(|m| noise(&baselines, m));
        let changes: BTreeMap<usize, (usize, Times, BTreeMap<String, f64>)> = self
            .steps
            .iter()
            .enumerate()
            .filter_map(|(at, s)| {
                let v = s.variant?;
                let (times, passes) = change(&self.steps, at);
                Some((v, (at, times, passes)))
            })
            .collect();
        let mut not_measured = self.not_measured.clone();
        let mut rows = Vec::new();
        for (v, (at, times, passes)) in &changes {
            let info = &self.variants[*v];
            if info.reference_only {
                continue;
            }
            let (times, passes, against) = match info.reference {
                None => (*times, passes.clone(), "the baselines".to_string()),
                Some(r) => match changes.get(&r) {
                    Some((_, ref_times, ref_passes)) => {
                        let t = Times::from_fn(|m| Some(times.get(m)? - ref_times.get(m)?));
                        let mut p = passes.clone();
                        for (pass, ms) in ref_passes {
                            *p.entry(pass.clone()).or_default() -= ms;
                        }
                        (t, p, format!("variant {}", r + 1))
                    }
                    None => {
                        not_measured.push(NotMeasured {
                            key: info.key.clone(),
                            choice: Some(info.value.clone()),
                            reason: format!("measured, but its reference (variant {}) was not", r + 1),
                        });
                        continue;
                    }
                },
            };
            let real = RealTimes {
                frame: times.frame_ms.is_some_and(|d| is_real(d, noise.frame_ms)),
                gpu: times.gpu_ms.is_some_and(|d| is_real(d, noise.gpu_ms)),
                main_thread: times.main_thread_ms.is_some_and(|d| is_real(d, noise.main_thread_ms)),
                render_thread: times.render_thread_ms.is_some_and(|d| is_real(d, noise.render_thread_ms)),
            };
            let mut moved: Vec<(String, f64)> = passes.into_iter().collect();
            moved.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()).then_with(|| a.0.cmp(&b.0)));
            moved.truncate(TOP_PASSES);
            let step = &self.steps[*at];
            rows.push(RowResult {
                rank: 0,
                key: info.key.clone(),
                label: info.label.clone(),
                value: info.value.clone(),
                baseline: info.baseline.clone(),
                with: info.with.clone(),
                against,
                measurement: step.measurement.clone(),
                delta: times,
                real,
                passes: moved,
                remeasured: step.remeasured,
                compiled: step.compiled,
                loading: step.loading,
            });
        }
        rank(&mut rows);
        SweepReport {
            schema_version: SCHEMA_VERSION,
            engine_version: env!("CARGO_PKG_VERSION").to_owned(),
            engine_revision: revision.as_ref().ok().cloned(),
            revision_unavailable: revision.err().map(str::to_owned),
            mode: self.mode,
            baseline_source: self.baseline_source,
            scene: self.scene,
            preset: self.preset,
            machine: self.machine,
            window_s: self.window_s,
            duration_s: self.elapsed_s,
            overlay: self.overlay,
            noise_factor: NOISE_FACTOR,
            floor_ms: FLOOR_MS,
            baseline_rows: self.baseline_rows,
            baselines: baselines.into_iter().cloned().collect(),
            noise,
            rows,
            not_measured,
            headings_left_out: self.headings,
            out_of_scope: OUT_OF_SCOPE.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect(),
        }
    }
}

/// A row's cost for the ranking: the larger of its frame and GPU change.
fn cost(row: &RowResult) -> f64 {
    row.delta.frame_ms.unwrap_or(0.0).max(row.delta.gpu_ms.unwrap_or(0.0))
}

/// Rank the rows: those with a real change first, each part by cost (the larger of the frame
/// and GPU change), dearest first; ties by key and value, so the order is stable. Ranks from 1.
pub(crate) fn rank(rows: &mut [RowResult]) {
    rows.sort_by(|a, b| {
        b.real
            .any()
            .cmp(&a.real.any())
            .then_with(|| cost(b).total_cmp(&cost(a)))
            .then_with(|| a.key.cmp(&b.key))
            .then_with(|| a.value.cmp(&b.value))
    });
    for (i, row) in rows.iter_mut().enumerate() {
        row.rank = i + 1;
    }
}

/// A change as the table shows it: signed, two places, "(within noise)" unless real.
fn cell(delta: Option<f64>, real: bool) -> String {
    match delta {
        None => "-".into(),
        Some(d) if real => format!("{d:+.2}"),
        Some(d) => format!("{d:+.2} (within noise)"),
    }
}

fn ms(v: Option<f64>) -> String {
    v.map_or_else(|| "-".into(), |v| format!("{v:.2}"))
}

fn escape(s: &str) -> String {
    s.replace('|', "\\|")
}

impl SweepReport {
    /// `sweep.md`: the run, the rows ranked by cost, the baselines and the noise, what was not
    /// measured and why.
    pub(crate) fn markdown(&self) -> String {
        let mut out = String::new();
        let m = &self.machine;
        let _ = writeln!(out, "# Settings sweep\n");
        let _ = writeln!(out, "- Run: {} ({} baseline), scene {}, look {}", self.mode, self.baseline_source, self.scene, self.preset);
        let _ = writeln!(
            out,
            "- Build: {} {}",
            self.engine_version,
            self.engine_revision.as_deref().unwrap_or_else(|| self.revision_unavailable.as_deref().unwrap_or("revision unknown"))
        );
        let _ = writeln!(out, "- Processor: {}", m.cpu.as_deref().unwrap_or("unknown"));
        let _ = writeln!(
            out,
            "- GPU: {} ({}, driver {})",
            m.adapter.as_deref().unwrap_or("unknown"),
            m.backend.as_deref().unwrap_or("unknown backend"),
            m.driver.as_deref().unwrap_or("unknown").trim()
        );
        let _ = writeln!(out, "- Window: {} x {}", m.width_px, m.height_px);
        let _ = writeln!(out, "- Each measurement: {:.1} s; the measuring took {:.0} s", self.window_s, self.duration_s);
        let _ = writeln!(
            out,
            "- Performance overlay: {} in every measurement (--benchmark-overlay)",
            if self.overlay { "drawn" } else { "not drawn" }
        );
        let _ = writeln!(
            out,
            "- Noise (the largest difference between neighbouring baselines, of {}): frame {} ms, GPU {} ms, main thread {} ms, render thread {} ms. A change is real above {} times that and {} ms.\n",
            self.baselines.len(),
            ms(self.noise.frame_ms),
            ms(self.noise.gpu_ms),
            ms(self.noise.main_thread_ms),
            ms(self.noise.render_thread_ms),
            self.noise_factor,
            self.floor_ms
        );
        let _ = writeln!(out, "## Rows by cost\n");
        let _ = writeln!(out, "| # | Row | Value (baseline) | Against | Frame ms | GPU ms | Main thread ms | Render thread ms | Passes that moved most |");
        let _ = writeln!(out, "| ---: | --- | --- | --- | ---: | ---: | ---: | ---: | --- |");
        for r in &self.rows {
            let mut value = format!("{} ({})", r.value, r.baseline);
            for (k, v) in &r.with {
                let _ = write!(value, ", with {k} = {v}");
            }
            if r.compiled {
                value.push_str("; a pipeline still compiled");
            }
            if r.loading {
                value.push_str("; the world still loaded something");
            }
            let passes: Vec<String> = r.passes.iter().map(|(p, d)| format!("{p} {d:+.2}")).collect();
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                r.rank,
                escape(&r.label),
                escape(&value),
                r.against,
                cell(r.delta.frame_ms, r.real.frame),
                cell(r.delta.gpu_ms, r.real.gpu),
                cell(r.delta.main_thread_ms, r.real.main_thread),
                cell(r.delta.render_thread_ms, r.real.render_thread),
                escape(&passes.join(", "))
            );
        }
        let _ = writeln!(out, "\n## Baselines\n");
        let _ = writeln!(out, "| # | Frames | Frame ms | GPU ms | Main thread ms | Render thread ms |");
        let _ = writeln!(out, "| ---: | ---: | ---: | ---: | ---: | ---: |");
        for (i, b) in self.baselines.iter().enumerate() {
            let _ = writeln!(
                out,
                "| {} | {} | {:.2} | {} | {} | {} |",
                i + 1,
                b.frames,
                b.frame_ms,
                ms(b.gpu_ms),
                ms(b.main_thread_ms),
                ms(b.render_thread_ms)
            );
        }
        if !self.not_measured.is_empty() || !self.headings_left_out.is_empty() {
            let _ = writeln!(out, "\n## Not measured\n");
            for n in &self.not_measured {
                match &n.choice {
                    Some(c) => writeln!(out, "- {} {}: {}", n.key, escape(c), n.reason),
                    None => writeln!(out, "- {}: {}", n.key, n.reason),
                }
                .ok();
            }
            for (heading, why) in &self.headings_left_out {
                let _ = writeln!(out, "- Display > {heading}: {why}");
            }
        }
        let _ = writeln!(out, "\n## Not in this run\n");
        for (what, why) in &self.out_of_scope {
            let _ = writeln!(out, "- {what}: {why}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ms: f64, main: f32, render: f32) -> Frame {
        Frame {
            duration_ns: (ms * 1e6) as u64,
            main_thread_ms: Some(main),
            render_thread_ms: Some(render),
            surface_wait_ms: None,
            loaded_cells: 1,
            entities: 1,
            vram_used_mib: None,
            vram_budget_mib: None,
            physics_step_ms: None,
        }
    }

    fn measured(frame_ms: f64, gpu_ms: f64, pass: f64) -> Measurement {
        Measurement {
            frames: 100,
            frame_ms,
            gpu_ms: Some(gpu_ms),
            main_thread_ms: Some(2.0),
            render_thread_ms: Some(1.0),
            passes_ms: [("bloom".to_string(), pass), ("main_opaque".to_string(), 3.0)].into(),
        }
    }

    fn step(variant: Option<usize>, m: Measurement) -> Step {
        Step { variant, measurement: m, remeasured: 0, compiled: false, loading: false }
    }

    fn variant(key: &str, value: &str, reference: Option<usize>, reference_only: bool) -> VariantInfo {
        VariantInfo {
            key: key.into(),
            label: key.into(),
            value: value.into(),
            baseline: "Off".into(),
            with: Vec::new(),
            reference,
            reference_only,
        }
    }

    #[test]
    fn the_noise_rule_wants_twice_the_noise_and_a_fifth_of_a_millisecond() {
        assert!(is_real(0.5, Some(0.2)));
        assert!(!is_real(0.4, Some(0.2)), "exactly twice the noise is not more");
        assert!(!is_real(0.15, Some(0.01)), "under the floor");
        assert!(is_real(-0.5, Some(0.1)), "a saving counts as a cost does");
        assert!(!is_real(5.0, None), "no noise without two baselines");
    }

    #[test]
    fn the_noise_is_the_largest_step_between_neighbouring_baselines_not_the_drift() {
        let drifting = [measured(10.0, 2.0, 0.0), measured(10.5, 2.1, 0.0), measured(11.0, 2.0, 0.0), measured(11.5, 2.3, 0.0)];
        let refs: Vec<&Measurement> = drifting.iter().collect();
        // The spread of all four is 1.5 ms; neighbours move 0.5 ms at most.
        assert!((noise(&refs, Metric::Frame).unwrap() - 0.5).abs() < 1e-9);
        assert!((noise(&refs, Metric::Gpu).unwrap() - 0.3).abs() < 1e-9);
        assert_eq!(noise(&refs[..1], Metric::Frame), None, "one baseline has no noise");
        let mut no_gpu = drifting[1].clone();
        no_gpu.gpu_ms = None;
        assert!(noise(&[&drifting[0], &no_gpu, &drifting[2]], Metric::Gpu).unwrap().abs() < 1e-9, "a baseline without GPU time is passed over");
    }

    #[test]
    fn a_window_that_compiled_is_measured_again_up_to_twice() {
        assert!(!measure_again(false, 0));
        assert!(measure_again(true, 0));
        assert!(measure_again(true, MAX_REMEASURES - 1));
        assert!(!measure_again(true, MAX_REMEASURES), "kept and marked after that");
    }

    #[test]
    fn a_window_has_its_means() {
        let frames = [frame(10.0, 4.0, 2.0), frame(20.0, 6.0, 4.0)];
        let gpu = [
            GpuSample { recorded_elapsed_ns: 0, wall_ms: Some(8.0), passes_ms: [("a".to_string(), 1.0)].into() },
            GpuSample { recorded_elapsed_ns: 1, wall_ms: None, passes_ms: [("a".to_string(), 3.0), ("b".to_string(), 2.0)].into() },
        ];
        let m = Measurement::from_window(&frames, &gpu);
        assert_eq!(m.frames, 2);
        assert!((m.frame_ms - 15.0).abs() < 1e-9);
        assert_eq!((m.gpu_ms, m.main_thread_ms, m.render_thread_ms), (Some(8.0), Some(5.0), Some(3.0)));
        assert_eq!(m.passes_ms, [("a".to_string(), 2.0), ("b".to_string(), 2.0)].into());
        assert_eq!(Measurement::from_window(&[], &[]).gpu_ms, None);
    }

    fn raw() -> Raw {
        Raw {
            mode: "short".into(),
            baseline_source: "defaults".into(),
            scene: "goodsprings-day".into(),
            preset: "vanilla".into(),
            machine: Machine { cpu: Some("Some CPU".into()), adapter: Some("Some GPU".into()), backend: Some("Vulkan".into()), driver: Some("1.2".into()), width_px: 1280, height_px: 720 },
            baseline_rows: [("bloom".to_string(), "0".to_string())].into(),
            variants: vec![
                variant("bloom", "On", None, false),
                variant("fog", "On", None, false),
                variant("parent", "On", None, true),
                variant("child", "On", Some(2), false),
            ],
            steps: vec![
                step(None, measured(10.0, 8.0, 0.0)),
                step(Some(0), measured(11.5, 9.4, 1.4)),
                step(Some(1), measured(10.1, 8.1, 0.0)),
                step(None, measured(10.1, 8.1, 0.0)),
                step(Some(2), measured(12.0, 10.0, 0.0)),
                step(Some(3), measured(12.6, 10.6, 0.0)),
                step(None, measured(10.0, 8.0, 0.0)),
            ],
            not_measured: vec![NotMeasured { key: "quality".into(), choice: None, reason: "it sets other rows".into() }],
            headings: vec![("Screen".into(), "the window is the benchmark's own (--size)".into())],
            window_s: 3.0,
            elapsed_s: 42.0,
            overlay: true,
        }
    }

    #[test]
    fn rows_are_compared_with_the_baselines_around_them_and_ranked_by_cost() {
        let report = raw().analyse(Ok("abc".into()));
        // Three baselines: frame 10.0, 10.1, 10.0 -> neighbours 0.1 apart at most.
        assert_eq!(report.baselines.len(), 3);
        assert!((report.noise.frame_ms.unwrap() - 0.1).abs() < 1e-9);
        let keys: Vec<&str> = report.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["bloom", "child", "fog"], "real changes first by cost; the reference alone is no row");
        let bloom = &report.rows[0];
        // Against the median of the three baselines around it (10.0, 10.1, 10.0).
        assert!((bloom.delta.frame_ms.unwrap() - 1.5).abs() < 1e-9);
        assert!(bloom.real.frame && bloom.real.gpu && !bloom.real.main_thread);
        assert_eq!(bloom.passes[0].0, "bloom", "the pass that moved most first");
        assert_eq!(bloom.against, "the baselines");
        let child = &report.rows[1];
        // 12.6 - 12.0, both against the same baselines.
        assert!((child.delta.frame_ms.unwrap() - 0.6).abs() < 1e-9);
        assert_eq!(child.against, "variant 3");
        let fog = &report.rows[2];
        assert!(!fog.real.frame, "0.05 ms is within noise");
        assert_eq!(report.rows.iter().map(|r| r.rank).collect::<Vec<_>>(), [1, 2, 3]);
        let md = report.markdown();
        assert!(md.contains("| 1 | bloom | On (Off) | the baselines | +1.50 | +1.40 |"), "{md}");
        assert!(md.contains("(within noise)"), "{md}");
        assert!(md.contains("- quality: it sets other rows"), "{md}");
        assert!(md.contains("- Display > Screen: "), "{md}");
        assert!(md.contains("- the long run (--benchmark-sweep long): "), "{md}");
        assert!(md.contains("- Performance overlay: drawn in every measurement (--benchmark-overlay)"), "{md}");
    }

    #[test]
    fn one_baseline_off_its_usual_value_does_not_move_the_variants_beside_it() {
        assert_eq!(median([3.0, 2.67, 3.0, 3.1].into_iter()), Some(3.0));
        assert_eq!(median([2.0].into_iter()), Some(2.0));
        assert_eq!(median(std::iter::empty()), None);
        let mut raw = raw();
        // Baselines 3.0, a dip to 2.67, 3.0, 3.0 around variants that change nothing.
        raw.variants = vec![variant("a", "On", None, false), variant("b", "On", None, false)];
        raw.steps = vec![
            step(None, measured(8.6, 3.0, 0.0)),
            step(None, measured(8.6, 2.67, 0.0)),
            step(Some(0), measured(8.6, 3.0, 0.0)),
            step(None, measured(8.6, 3.0, 0.0)),
            step(Some(1), measured(8.6, 3.0, 0.0)),
            step(None, measured(8.6, 3.0, 0.0)),
        ];
        let report = raw.analyse(Ok("abc".into()));
        for row in &report.rows {
            assert!(row.delta.gpu_ms.unwrap().abs() < 1e-9, "{}: {:?}", row.key, row.delta);
        }
    }

    #[test]
    fn a_row_whose_reference_was_not_measured_is_listed_not_ranked() {
        let mut raw = raw();
        raw.steps.remove(4);
        let report = raw.analyse(Err("no git"));
        assert!(report.rows.iter().all(|r| r.key != "child"));
        assert!(report.not_measured.iter().any(|n| n.key == "child" && n.reason.contains("its reference (variant 3) was not")));
        assert_eq!(report.revision_unavailable.as_deref(), Some("no git"));
    }

    #[test]
    fn the_report_round_trips_and_names_no_path() {
        let report = raw().analyse(Ok("abc".into()));
        let json = serde_json::to_string_pretty(&report).unwrap();
        let back: SweepReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back, report);
        assert!(json.contains("\"schema_version\": 1"));
        assert!(json.contains("\"baseline_rows\""));
        assert!(json.contains("\"noise\""));
        assert!(!json.contains('\\') && !json.contains(":/"), "no path in the report: {json}");
        let raw_json = serde_json::to_string(&raw()).unwrap();
        assert_eq!(serde_json::from_str::<Raw>(&raw_json).unwrap(), raw());
    }
}
