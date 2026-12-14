#[cfg(feature = "std")]
use core::panic::AssertUnwindSafe;
#[cfg(feature = "std")]
use alloc::vec::Vec;
#[cfg(feature = "std")]
use bevy_platform::cell::SyncUnsafeCell;
#[cfg(feature = "std")]
use core::sync::atomic::{AtomicUsize, Ordering};

use fixedbitset::FixedBitSet;

#[cfg(feature = "trace")]
use alloc::string::ToString as _;
#[cfg(feature = "trace")]
use tracing::info_span;

#[cfg(feature = "std")]
use crate::{error::BevyError, system::BoxedSystem};
use crate::{
    error::{ErrorContext, ErrorHandler},
    schedule::{
        is_apply_deferred, BoxedCondition, ConditionWithAccess, SystemExecutor, SystemSchedule,
    },
    system::{RunSystemError, ScheduleSystem},
    world::World,
};

#[cfg(feature = "hotpatching")]
use crate::{change_detection::DetectChanges, HotPatchChanges};

use super::__rust_begin_short_backtrace;

#[cfg(feature = "std")]
enum ExecWave {
    Serial(usize),
    Parallel(Vec<usize>),
}

#[cfg(feature = "std")]
std::thread_local! {
    static IN_WAVE_EXECUTOR: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

#[cfg(feature = "std")]
fn sys_prof_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("NVF_SWITCH_SYS_PROF").as_deref() == Ok("1"))
}

/// Runs the schedule using a single thread (or coarse lock-free parallel waves when enabled).
///
/// Useful if you're dealing with a single-threaded environment, saving your threads for
/// other things, or just trying minimize overhead.
#[derive(Default)]
pub struct SingleThreadedExecutor {
    /// System sets whose conditions have been evaluated.
    evaluated_sets: FixedBitSet,
    /// Systems that have run or been skipped.
    completed_systems: FixedBitSet,
    /// Systems that have run but have not had their buffers applied.
    unapplied_systems: FixedBitSet,
    /// Compact list of systems with unapplied deferred buffers (avoids O(N/32) bitset scans).
    unapplied_list: alloc::vec::Vec<usize>,
    /// Precomputed CSR ranges into `set_cond_flat` for each system's conditional sets.
    set_cond_ranges: alloc::vec::Vec<(u32, u32)>,
    /// Flat list of set indices with conditions for each system.
    set_cond_flat: alloc::vec::Vec<usize>,
    /// Precomputed flag for whether each system is `apply_deferred`.
    apply_deferred_flags: FixedBitSet,
    /// Setting when true applies deferred system buffers after all systems have run
    apply_final_deferred: bool,
    /// When true, groups non-conflicting Send systems into coarse parallel waves.
    #[cfg(feature = "std")]
    parallel_waves: bool,
    /// Precomputed execution waves when `parallel_waves` is enabled.
    #[cfg(feature = "std")]
    waves: Vec<ExecWave>,
    /// Reusable scratch buffer of runnable system indices for the current parallel wave.
    #[cfg(feature = "std")]
    runnable_scratch: Vec<usize>,
    /// Optional env-gated (`NVF_SWITCH_SYS_PROF=1`) per-system wall-time accumulator (us).
    #[cfg(feature = "std")]
    prof_us: Vec<u64>,
    #[cfg(feature = "std")]
    prof_runs: u32,
}

#[cfg(feature = "std")]
fn systems_can_coexist(schedule: &SystemSchedule, a: usize, b: usize) -> bool {
    let sys_a = &schedule.systems[a];
    let sys_b = &schedule.systems[b];
    if !sys_a.access.is_compatible(&sys_b.access) {
        return false;
    }
    for cond in &schedule.system_conditions[a] {
        if !sys_b.access.is_compatible(&cond.access) {
            return false;
        }
    }
    for cond in &schedule.system_conditions[b] {
        if !sys_a.access.is_compatible(&cond.access) {
            return false;
        }
    }
    for set_idx in schedule.sets_with_conditions_of_systems[a].ones() {
        for cond in &schedule.set_conditions[set_idx] {
            if !sys_b.access.is_compatible(&cond.access) {
                return false;
            }
        }
    }
    for set_idx in schedule.sets_with_conditions_of_systems[b].ones() {
        for cond in &schedule.set_conditions[set_idx] {
            if !sys_a.access.is_compatible(&cond.access) {
                return false;
            }
        }
    }
    true
}

#[cfg(feature = "std")]
fn build_exec_waves(schedule: &SystemSchedule) -> Vec<ExecWave> {
    let sys_count = schedule.systems.len();
    if sys_count < 16 {
        return Vec::new();
    }
    let is_parallel: Vec<bool> = (0..sys_count)
        .map(|i| {
            let s = &schedule.systems[i];
            s.system.is_send() && !s.access.is_exclusive() && !is_apply_deferred(&*s.system)
        })
        .collect();
    let mut remaining = schedule.system_dependencies.clone();
    let mut ready: Vec<usize> = (0..sys_count).filter(|&i| remaining[i] == 0).collect();
    let mut waves: Vec<ExecWave> = Vec::new();
    let mut assigned = 0usize;

    while !ready.is_empty() {
        ready.sort_unstable();
        let mut wave: Vec<usize> = Vec::new();
        for &c in &ready {
            if !is_parallel[c] {
                continue;
            }
            if wave.iter().all(|&w| systems_can_coexist(schedule, c, w)) {
                wave.push(c);
            }
        }
        if !wave.is_empty() {
            ready.retain(|x| !wave.contains(x));
            assigned += wave.len();
            for &u in &wave {
                for &dep in &schedule.system_dependents[u] {
                    remaining[dep] -= 1;
                    if remaining[dep] == 0 {
                        ready.push(dep);
                    }
                }
            }
            if wave.len() == 1 {
                waves.push(ExecWave::Serial(wave[0]));
            } else {
                waves.push(ExecWave::Parallel(wave));
            }
        } else {
            let s = ready.remove(0);
            assigned += 1;
            for &dep in &schedule.system_dependents[s] {
                remaining[dep] -= 1;
                if remaining[dep] == 0 {
                    ready.push(dep);
                }
            }
            waves.push(ExecWave::Serial(s));
        }
    }
    if assigned != sys_count {
        return Vec::new();
    }
    let par_waves = waves.iter().filter(|w| matches!(w, ExecWave::Parallel(_))).count();
    let par_sys: usize = waves
        .iter()
        .map(|w| match w {
            ExecWave::Parallel(v) => v.len(),
            ExecWave::Serial(_) => 0,
        })
        .sum();
    let max_wave = waves
        .iter()
        .map(|w| match w {
            ExecWave::Parallel(v) => v.len(),
            ExecWave::Serial(_) => 1,
        })
        .max()
        .unwrap_or(0);
    std::eprintln!(
        "[WaveExec] sys={sys_count} waves={} par_waves={par_waves} par_sys={par_sys} max_wave={max_wave}",
        waves.len()
    );
    waves
}

impl SystemExecutor for SingleThreadedExecutor {
    fn init(&mut self, schedule: &SystemSchedule) {
        // pre-allocate space
        let sys_count = schedule.system_ids.len();
        let set_count = schedule.set_ids.len();
        self.evaluated_sets = FixedBitSet::with_capacity(set_count);
        self.completed_systems = FixedBitSet::with_capacity(sys_count);
        self.unapplied_systems = FixedBitSet::with_capacity(sys_count);
        self.unapplied_list.clear();
        self.set_cond_ranges.clear();
        self.set_cond_ranges.reserve(sys_count);
        self.set_cond_flat.clear();
        self.apply_deferred_flags = FixedBitSet::with_capacity(sys_count);
        for (i, sys) in schedule.systems.iter().enumerate() {
            let start = self.set_cond_flat.len() as u32;
            self.set_cond_flat
                .extend(schedule.sets_with_conditions_of_systems[i].ones());
            let end = self.set_cond_flat.len() as u32;
            self.set_cond_ranges.push((start, end));
            if is_apply_deferred(&*sys.system) {
                self.apply_deferred_flags.insert(i);
            }
        }
        #[cfg(feature = "std")]
        {
            self.waves = if self.parallel_waves {
                build_exec_waves(schedule)
            } else {
                Vec::new()
            };
            self.runnable_scratch.clear();
        }
    }

    fn run(
        &mut self,
        schedule: &mut SystemSchedule,
        world: &mut World,
        _skip_systems: Option<&FixedBitSet>,
        error_handler: ErrorHandler,
    ) {
        // If stepping is enabled, make sure we skip those systems that should
        // not be run.
        #[cfg(feature = "bevy_debug_stepping")]
        if let Some(skipped_systems) = _skip_systems {
            // mark skipped systems as completed
            self.completed_systems |= skipped_systems;
        }

        #[cfg(feature = "hotpatching")]
        let hotpatch_tick = world
            .get_resource_ref::<HotPatchChanges>()
            .map(|r| r.last_changed())
            .unwrap_or_default();

        #[cfg(feature = "std")]
        if !self.waves.is_empty() {
            let pool = bevy_tasks::ComputeTaskPool::try_get().filter(|p| p.thread_num() > 0);
            let nested = IN_WAVE_EXECUTOR.with(|c| c.get());
            let use_pool = if nested { None } else { pool };

            let wave_count = self.waves.len();
            for wave_idx in 0..wave_count {
                let (is_serial, val) = match &self.waves[wave_idx] {
                    ExecWave::Serial(system_index) => (true, *system_index),
                    ExecWave::Parallel(indices) => (false, indices.len()),
                };
                if is_serial {
                    let system_index = val;
                    let should_run = self.eval_conditions_for(
                        schedule,
                        world,
                        error_handler,
                        system_index,
                    );
                    if !should_run {
                        continue;
                    }
                    if is_apply_deferred(&*schedule.systems[system_index].system) {
                        self.apply_deferred(schedule, world, error_handler);
                        continue;
                    }
                    let system = &mut schedule.systems[system_index].system;
                    #[cfg(feature = "hotpatching")]
                    if hotpatch_tick.is_newer_than(system.get_last_run(), world.change_tick()) {
                        system.refresh_hotpatch();
                    }
                    run_single_system(system, world, error_handler);
                    if system.has_deferred() {
                        self.unapplied_systems.insert(system_index);
                    }
                } else {
                    let len = val;
                    // Evaluate all wave conditions serially on the main thread before dispatch.
                    // Safe because `systems_can_coexist` guarantees no system in this wave
                    // conflicts with any condition of another system in this wave.
                    let mut runnable = core::mem::take(&mut self.runnable_scratch);
                    runnable.clear();
                    for k in 0..len {
                        let system_index = match &self.waves[wave_idx] {
                            ExecWave::Parallel(v) => v[k],
                            ExecWave::Serial(_) => unreachable!(),
                        };
                        if self.eval_conditions_for(
                            schedule,
                            world,
                            error_handler,
                            system_index,
                        ) {
                            runnable.push(system_index);
                        }
                    }
                    if runnable.len() >= 2
                        && let Some(pool) = use_pool
                    {
                        struct WaveGuard;
                        impl Drop for WaveGuard {
                            fn drop(&mut self) {
                                IN_WAVE_EXECUTOR.with(|c| c.set(false));
                            }
                        }
                        IN_WAVE_EXECUTOR.with(|c| c.set(true));
                        let _guard = WaveGuard;

                        let systems_cell =
                            SyncUnsafeCell::from_mut(schedule.systems.as_mut_slice())
                                .as_slice_of_cells();
                        let world_cell = world.as_unsafe_world_cell();
                        let next = AtomicUsize::new(0);
                        let runnable_slice: &[usize] = &runnable;
                        let n_workers = (runnable_slice.len() - 1).min(pool.thread_num());

                        let worker_loop = |next: &AtomicUsize| {
                            loop {
                                let pos = next.fetch_add(1, Ordering::Relaxed);
                                if pos >= runnable_slice.len() {
                                    break;
                                }
                                let sys_idx = runnable_slice[pos];
                                // SAFETY:
                                // - Each `pos` is claimed by at most one thread.
                                // - All systems in `runnable_slice` are Send, non-exclusive,
                                //   and mutually access-compatible (`systems_can_coexist`).
                                unsafe {
                                    let sys = &mut (*systems_cell[sys_idx].get()).system;
                                    if let Err(RunSystemError::Failed(err)) =
                                        __rust_begin_short_backtrace::run_unsafe(sys, world_cell)
                                    {
                                        error_handler(
                                            err,
                                            ErrorContext::System {
                                                name: sys.name(),
                                                last_run: sys.get_last_run(),
                                            },
                                        );
                                    }
                                }
                            }
                        };

                        pool.scope(|scope| {
                            for _ in 0..n_workers {
                                let next_ref = &next;
                                scope.spawn(async move {
                                    worker_loop(next_ref);
                                });
                            }
                            worker_loop(&next);
                        });

                        for &sys_idx in &runnable {
                            if schedule.systems[sys_idx].system.has_deferred() {
                                self.unapplied_systems.insert(sys_idx);
                            }
                        }
                    } else {
                        for &sys_idx in &runnable {
                            let system = &mut schedule.systems[sys_idx].system;
                            run_single_system(system, world, error_handler);
                            if system.has_deferred() {
                                self.unapplied_systems.insert(sys_idx);
                            }
                        }
                    }
                    self.runnable_scratch = runnable;
                }
            }

            if self.apply_final_deferred {
                self.apply_deferred(schedule, world, error_handler);
            }
            self.evaluated_sets.clear();
            self.completed_systems.clear();
            return;
        }

        let mut any_skipped = false;
        #[cfg(feature = "bevy_debug_stepping")]
        if let Some(skipped_systems) = _skip_systems {
            if !skipped_systems.is_clear() {
                any_skipped = true;
            }
        }
        let mut any_evaluated_sets = false;
        #[cfg(feature = "std")]
        let do_prof = sys_prof_enabled() && schedule.systems.len() >= 15;
        #[cfg(feature = "std")]
        if do_prof && self.prof_us.len() != schedule.systems.len() {
            self.prof_us.resize(schedule.systems.len(), 0);
        }

        for system_index in 0..schedule.systems.len() {
            let (cond_start, cond_end) = self.set_cond_ranges[system_index];
            let has_sys_cond = !schedule.system_conditions[system_index].is_empty();

            if any_skipped
                && self.completed_systems.contains(system_index)
                && !has_sys_cond
                && (cond_start == cond_end
                    || self.set_cond_flat[cond_start as usize..cond_end as usize]
                        .iter()
                        .all(|&set_idx| self.evaluated_sets.contains(set_idx)))
            {
                continue;
            }

            let system = &mut schedule.systems[system_index].system;

            #[cfg(feature = "trace")]
            let name = system.name();
            #[cfg(feature = "trace")]
            let should_run_span = info_span!("check_conditions", name = name.to_string()).entered();

            let mut should_run = !any_skipped || !self.completed_systems.contains(system_index);
            if cond_start != cond_end {
                for &set_idx in &self.set_cond_flat[cond_start as usize..cond_end as usize] {
                    if self.evaluated_sets.contains(set_idx) {
                        continue;
                    }

                    // evaluate system set's conditions
                    let set_conditions_met = evaluate_and_fold_conditions(
                        &mut schedule.set_conditions[set_idx],
                        world,
                        error_handler,
                        system,
                        true,
                    );

                    if !set_conditions_met {
                        self.completed_systems
                            .union_with(&schedule.systems_in_sets_with_conditions[set_idx]);
                        any_skipped = true;
                    }

                    should_run &= set_conditions_met;
                    self.evaluated_sets.insert(set_idx);
                    any_evaluated_sets = true;
                }
            }

            // evaluate system's conditions
            if has_sys_cond {
                let system_conditions_met = evaluate_and_fold_conditions(
                    &mut schedule.system_conditions[system_index],
                    world,
                    error_handler,
                    system,
                    false,
                );
                should_run &= system_conditions_met;
            }

            #[cfg(feature = "trace")]
            should_run_span.exit();

            #[cfg(feature = "hotpatching")]
            if hotpatch_tick.is_newer_than(system.get_last_run(), world.change_tick()) {
                system.refresh_hotpatch();
            }

            if !should_run {
                continue;
            }

            if self.apply_deferred_flags.contains(system_index) {
                self.apply_deferred_list(schedule, world, error_handler);
                continue;
            }

            let f = |system: &mut _| {
                if let Err(RunSystemError::Failed(err)) =
                    __rust_begin_short_backtrace::run_without_applying_deferred(system, world)
                {
                    error_handler(
                        err,
                        ErrorContext::System {
                            name: system.name(),
                            last_run: system.get_last_run(),
                        },
                    );
                }
            };

            #[cfg(feature = "std")]
            let prof_t0 = if do_prof { Some(std::time::Instant::now()) } else { None };

            #[cfg(all(feature = "std", not(target_os = "horizon")))]
            {
                handle_unwind(f, system, error_handler, "System panicked");
            }

            #[cfg(any(not(feature = "std"), target_os = "horizon"))]
            {
                let mut f = f;
                (f)(system);
            }

            #[cfg(feature = "std")]
            if let Some(t0) = prof_t0 {
                self.prof_us[system_index] += t0.elapsed().as_micros() as u64;
            }

            if system.has_deferred() {
                self.unapplied_list.push(system_index);
            }
        }

        #[cfg(feature = "std")]
        if do_prof {
            self.prof_runs += 1;
            if self.prof_runs >= 60 {
                let mut ranked: Vec<(u64, usize)> = self
                    .prof_us
                    .iter()
                    .enumerate()
                    .filter(|&(_, &us)| us > 0)
                    .map(|(i, &us)| (us, i))
                    .collect();
                ranked.sort_unstable_by(|a, b| b.0.cmp(&a.0));
                let total_ms: f64 = ranked.iter().map(|(u, _)| *u as f64).sum::<f64>() / (1000.0 * self.prof_runs as f64);
                let mut line = alloc::format!(
                    "[SysProf] n={} total_ms={:.2}",
                    schedule.systems.len(),
                    total_ms
                );
                for (us, idx) in ranked.into_iter().take(12) {
                    let ms = us as f64 / (1000.0 * self.prof_runs as f64);
                    let raw = schedule.systems[idx].system.name();
                    let short = raw.rsplit("::").next().unwrap_or(&raw);
                    let _ = core::fmt::Write::write_fmt(
                        &mut line,
                        format_args!(" | {}={:.2}", short, ms),
                    );
                }
                #[cfg(target_os = "horizon")]
                {
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .append(true)
                        .create(true)
                        .open("sdmc:/switch/nvforever-dk3d/salida.txt")
                    {
                        let _ = writeln!(f, "{line}");
                    }
                }
                std::eprintln!("{line}");
                self.prof_us.fill(0);
                self.prof_runs = 0;
            }
        }

        if self.apply_final_deferred {
            self.apply_deferred_list(schedule, world, error_handler);
        }
        if any_evaluated_sets {
            self.evaluated_sets.clear();
        }
        if any_skipped {
            self.completed_systems.clear();
        }
    }

    fn set_apply_final_deferred(&mut self, apply_final_deferred: bool) {
        self.apply_final_deferred = apply_final_deferred;
    }
}

impl SingleThreadedExecutor {
    /// Creates a new single-threaded executor for use in a [`Schedule`].
    ///
    /// [`Schedule`]: crate::schedule::Schedule
    pub const fn new() -> Self {
        Self {
            evaluated_sets: FixedBitSet::new(),
            completed_systems: FixedBitSet::new(),
            unapplied_systems: FixedBitSet::new(),
            unapplied_list: alloc::vec::Vec::new(),
            set_cond_ranges: alloc::vec::Vec::new(),
            set_cond_flat: alloc::vec::Vec::new(),
            apply_deferred_flags: FixedBitSet::new(),
            apply_final_deferred: true,
            #[cfg(feature = "std")]
            parallel_waves: false,
            #[cfg(feature = "std")]
            waves: Vec::new(),
            #[cfg(feature = "std")]
            runnable_scratch: Vec::new(),
            #[cfg(feature = "std")]
            prof_us: Vec::new(),
            #[cfg(feature = "std")]
            prof_runs: 0,
        }
    }

    /// Creates a wave-parallel executor that groups non-conflicting `Send` systems into
    /// coarse parallel waves dispatched via `ComputeTaskPool::scope` with zero per-system
    /// task overhead.
    #[cfg(feature = "std")]
    pub const fn new_parallel_waves() -> Self {
        Self {
            evaluated_sets: FixedBitSet::new(),
            completed_systems: FixedBitSet::new(),
            unapplied_systems: FixedBitSet::new(),
            unapplied_list: alloc::vec::Vec::new(),
            set_cond_ranges: alloc::vec::Vec::new(),
            set_cond_flat: alloc::vec::Vec::new(),
            apply_deferred_flags: FixedBitSet::new(),
            apply_final_deferred: true,
            parallel_waves: true,
            waves: Vec::new(),
            runnable_scratch: Vec::new(),
            prof_us: Vec::new(),
            prof_runs: 0,
        }
    }

    #[cfg(feature = "std")]
    fn eval_conditions_for(
        &mut self,
        schedule: &mut SystemSchedule,
        world: &mut World,
        error_handler: ErrorHandler,
        system_index: usize,
    ) -> bool {
        let system = &schedule.systems[system_index].system;
        let mut should_run = !self.completed_systems.contains(system_index);
        for set_idx in schedule.sets_with_conditions_of_systems[system_index].ones() {
            if self.evaluated_sets.contains(set_idx) {
                continue;
            }
            let set_conditions_met = evaluate_and_fold_conditions(
                &mut schedule.set_conditions[set_idx],
                world,
                error_handler,
                system,
                true,
            );
            if !set_conditions_met {
                self.completed_systems
                    .union_with(&schedule.systems_in_sets_with_conditions[set_idx]);
            }
            should_run &= set_conditions_met;
            self.evaluated_sets.insert(set_idx);
        }
        let system_conditions_met = if schedule.system_conditions[system_index].is_empty() {
            true
        } else {
            evaluate_and_fold_conditions(
                &mut schedule.system_conditions[system_index],
                world,
                error_handler,
                system,
                false,
            )
        };
        should_run &= system_conditions_met;
        self.completed_systems.insert(system_index);
        should_run
    }

    fn apply_deferred_list(
        &mut self,
        schedule: &mut SystemSchedule,
        world: &mut World,
        error_handler: ErrorHandler,
    ) {
        if self.unapplied_list.is_empty() {
            return;
        }
        for &system_index in &self.unapplied_list {
            let system = &mut schedule.systems[system_index].system;
            #[cfg(any(not(feature = "std"), target_os = "horizon"))]
            {
                system.apply_deferred(world);
                let _ = error_handler;
            }

            #[cfg(all(feature = "std", not(target_os = "horizon")))]
            {
                handle_unwind(
                    |system| system.apply_deferred(world),
                    system,
                    error_handler,
                    "Encountered a panic while applying system buffers",
                );
            }
        }
        self.unapplied_list.clear();
    }

    fn apply_deferred(
        &mut self,
        schedule: &mut SystemSchedule,
        world: &mut World,
        error_handler: ErrorHandler,
    ) {
        for system_index in self.unapplied_systems.ones() {
            let system = &mut schedule.systems[system_index].system;
            #[cfg(any(not(feature = "std"), target_os = "horizon"))]
            {
                system.apply_deferred(world);
                let _ = error_handler;
            }

            #[cfg(all(feature = "std", not(target_os = "horizon")))]
            {
                handle_unwind(
                    |system| system.apply_deferred(world),
                    system,
                    error_handler,
                    "Encountered a panic while applying system buffers",
                );
            }
        }

        self.unapplied_systems.clear();
    }
}

#[cfg(feature = "std")]
#[inline]
fn run_single_system(
    system: &mut ScheduleSystem,
    world: &mut World,
    error_handler: ErrorHandler,
) {
    let f = |system: &mut _| {
        if let Err(RunSystemError::Failed(err)) =
            __rust_begin_short_backtrace::run_without_applying_deferred(system, world)
        {
            error_handler(
                err,
                ErrorContext::System {
                    name: system.name(),
                    last_run: system.get_last_run(),
                },
            );
        }
    };
    #[cfg(not(target_os = "horizon"))]
    {
        handle_unwind(f, system, error_handler, "System panicked");
    }
    #[cfg(target_os = "horizon")]
    {
        let mut f = f;
        (f)(system);
    }
}

fn evaluate_and_fold_conditions(
    conditions: &mut [ConditionWithAccess],
    world: &mut World,
    error_handler: ErrorHandler,
    for_system: &ScheduleSystem,
    on_set: bool,
) -> bool {
    #[cfg(feature = "hotpatching")]
    let hotpatch_tick = world
        .get_resource_ref::<HotPatchChanges>()
        .map(|r| r.last_changed())
        .unwrap_or_default();

    #[expect(
        clippy::unnecessary_fold,
        reason = "Short-circuiting here would prevent conditions from mutating their own state as needed."
    )]
    conditions
        .iter_mut()
        .map(|ConditionWithAccess { condition, .. }| {
            #[cfg(feature = "hotpatching")]
            if hotpatch_tick.is_newer_than(condition.get_last_run(), world.change_tick()) {
                condition.refresh_hotpatch();
            }
            let f = |condition: &mut BoxedCondition| {
                __rust_begin_short_backtrace::readonly_run(&mut **condition, world).unwrap_or_else(
                    |err| {
                        if let RunSystemError::Failed(err) = err {
                            error_handler(
                                err,
                                ErrorContext::RunCondition {
                                    name: condition.name(),
                                    last_run: condition.get_last_run(),
                                    system: for_system.name(),
                                    on_set,
                                },
                            );
                        };
                        false
                    },
                )
            };
            #[cfg(any(not(feature = "std"), target_os = "horizon"))]
            let result = {
                let mut f = f;
                f(condition)
            };
            #[cfg(all(feature = "std", not(target_os = "horizon")))]
            let result =
                handle_unwind_in_run_condition(f, condition, for_system, on_set, error_handler);
            result
        })
        .fold(true, |acc, res| acc && res)
}

/// Handle a potential panic by invoking the error handler
#[cfg(feature = "std")]
fn handle_unwind(
    f: impl FnOnce(&mut BoxedSystem),
    system: &mut BoxedSystem,
    error_handler: ErrorHandler,
    error_message: &str,
) {
    let potential_unwind = std::panic::catch_unwind(AssertUnwindSafe(|| f(system)));
    if let Err(payload) = potential_unwind {
        __rust_begin_short_backtrace::error_handler(
            error_handler,
            BevyError::panic(error_message, payload),
            ErrorContext::System {
                name: system.name(),
                last_run: system.get_last_run(),
            },
        );
    }
}

/// Handle a potential panic by invoking the error handler
#[cfg(feature = "std")]
fn handle_unwind_in_run_condition(
    f: impl FnOnce(&mut BoxedCondition) -> bool,
    condition: &mut BoxedCondition,
    for_system: &ScheduleSystem,
    on_set: bool,
    error_handler: ErrorHandler,
) -> bool {
    let potential_unwind = std::panic::catch_unwind(AssertUnwindSafe(|| f(condition)));
    match potential_unwind {
        Ok(r) => r,
        Err(payload) => {
            let err = BevyError::panic("Encountered panic", payload);
            __rust_begin_short_backtrace::error_handler(
                error_handler,
                err,
                ErrorContext::RunCondition {
                    name: condition.name(),
                    last_run: condition.get_last_run(),
                    system: for_system.name(),
                    on_set,
                },
            );
            false
        }
    }
}
