use crate::cache::Cache;
use crate::{CacheTrust, Discovery, Manifest, Package, Plan, API_VERSION, MAX_COMPONENT_BYTES};
use anyhow::{bail, ensure, Context, Result};
use fnv_vfs::Vfs;
use rand_chacha::ChaCha8Rng;
use rand_core::{RngCore, SeedableRng};
use semver::Version;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, ResourceLimiter, Store, Strategy};

mod epoch;
mod visual_log;
mod wasi;

use epoch::{TickerLease, TICKERS};
use visual_log::{SharedLog, VisualLog};

wasmtime::component::bindgen!({
    path: "../../schemas/codemod/wit",
    world: "code-mod",
});

use nvforever::api::{codemod, game_time, log, random, types};

pub const INIT_FUEL: u64 = 200_000_000;
pub const CALL_FUEL: u64 = 10_000_000;
pub const FRAME_FUEL: u64 = 20_000_000;
/// Canonical-lift fuel per visual host call. Wasmtime 51 charges the encoded
/// byte length before validating or copying a guest string.
pub const VISUAL_HOSTCALL_FUEL: usize = 16 * 1024;
pub const EPOCH_PERIOD: Duration = Duration::from_micros(500);
const VISUAL_EPOCHS: u64 = 2;

#[derive(Clone, Copy, Debug, Default)]
pub struct GameTime {
    pub frame: u64,
    pub game_days_passed: f64,
    pub game_hour: f32,
    pub time_scale: f32,
    pub in_menu_mode: bool,
}

pub type RandomState = ChaCha8Rng;
type SharedRng = Arc<Mutex<RandomState>>;
type Loaded = Arc<RwLock<BTreeMap<String, String>>>;

fn rng(seed: u64, id: &str, tier: &[u8]) -> RandomState {
    let mut hash = Sha256::new();
    hash.update(tier);
    hash.update(seed.to_le_bytes());
    hash.update(id.as_bytes());
    ChaCha8Rng::from_seed(hash.finalize().into())
}

type VisualSlot = Mutex<Option<Tier>>;

struct MemoryBudget {
    used: AtomicUsize,
    cap: usize,
}

impl MemoryBudget {
    fn reserve(&self, bytes: usize) -> bool {
        self.used
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|&total| total <= self.cap)
            })
            .is_ok()
    }
}

struct Limits {
    used: usize,
    total: Arc<MemoryBudget>,
    // Gameplay can reclaim the visual store. The visual limiter never evicts.
    reclaim: Option<Weak<VisualSlot>>,
}

impl Drop for Limits {
    fn drop(&mut self) {
        self.total.used.fetch_sub(self.used, Ordering::Relaxed);
    }
}

impl ResourceLimiter for Limits {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        max: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let growth = desired.saturating_sub(current);
        let exhausted = || {
            wasmtime::Error::msg(format!(
                "linear memory limit exceeded ({} bytes)",
                self.total.cap
            ))
        };
        if self.used.saturating_add(growth) > self.total.cap || max.is_some_and(|max| desired > max)
        {
            return Err(exhausted());
        }
        if !self.total.reserve(growth) {
            if let Some(visual) = self.reclaim.as_ref().and_then(Weak::upgrade) {
                let displaced = visual.lock().unwrap().take();
                drop(displaced);
            }
            if !self.total.reserve(growth) {
                return Err(exhausted());
            }
        }
        self.used += growth;
        Ok(true)
    }

    fn memory_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        Err(error.context("linear memory growth failed"))
    }

    fn table_growing(
        &mut self,
        _: usize,
        desired: usize,
        _: Option<usize>,
    ) -> wasmtime::Result<bool> {
        if desired > 100_000 {
            return Err(wasmtime::Error::msg("table element limit exceeded"));
        }
        Ok(true)
    }

    fn instances(&self) -> usize {
        64
    }
    fn memories(&self) -> usize {
        64
    }
    fn tables(&self) -> usize {
        64
    }
}

struct Data {
    id: String,
    time: GameTime,
    rng: SharedRng,
    loaded: Loaded,
    limits: Limits,
    wasi: wasi::State,
    visual_log: Option<SharedLog>,
}

impl types::Host for Data {}
impl log::Host for Data {
    fn write(&mut self, level: log::Level, msg: String) {
        if let Some(budget) = &self.visual_log {
            if !budget.lock().unwrap().allow(msg.len()) {
                return;
            }
        }
        let id = &self.id;
        match level {
            log::Level::Trace => tracing::trace!("codemod[{id}]: {msg}"),
            log::Level::Debug => tracing::debug!("codemod[{id}]: {msg}"),
            log::Level::Info => tracing::info!("codemod[{id}]: {msg}"),
            log::Level::Warn => tracing::warn!("codemod[{id}]: {msg}"),
            log::Level::Error => tracing::error!("codemod[{id}]: {msg}"),
        }
    }
}

impl game_time::Host for Data {
    fn frame(&mut self) -> u64 {
        self.time.frame
    }
    fn game_days_passed(&mut self) -> f64 {
        self.time.game_days_passed
    }
    fn game_hour(&mut self) -> f32 {
        self.time.game_hour
    }
    fn time_scale(&mut self) -> f32 {
        self.time.time_scale
    }
    fn in_menu_mode(&mut self) -> bool {
        self.time.in_menu_mode
    }
}

impl random::Host for Data {
    fn next_u32(&mut self) -> u32 {
        self.rng.lock().unwrap().next_u32()
    }
    fn next_f32(&mut self) -> f32 {
        (random::Host::next_u32(self) >> 8) as f32 / 16_777_216.0
    }
}

impl codemod::Host for Data {
    fn self_id(&mut self) -> String {
        self.id.clone()
    }
    fn is_loaded(&mut self, id: String) -> Option<String> {
        self.loaded.read().unwrap().get(&id).cloned()
    }
    fn api_version(&mut self) -> String {
        API_VERSION.into()
    }
}

fn engine_config(fuel: bool) -> Config {
    let mut config = Config::new();
    config
        .strategy(Strategy::Cranelift)
        .wasm_component_model(true)
        .cranelift_nan_canonicalization(true)
        .wasm_simd(true)
        .wasm_relaxed_simd(false)
        // The Cargo features for either threads proposal are disabled, so neither
        // shared linear memories nor shared-everything threads can be validated.
        .consume_fuel(fuel)
        .epoch_interruption(true);
    config
}

fn engine() -> Result<&'static Engine> {
    static ENGINE: OnceLock<Result<Engine, wasmtime::Error>> = OnceLock::new();
    ENGINE
        .get_or_init(|| Engine::new(&engine_config(true)))
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e:#}"))
}

fn permission(interface: &str, function: Option<&str>) -> Option<&'static str> {
    match interface {
        "forms" => Some("game.read"),
        "refs" | "actors" | "inventory" | "quests" | "globals" => match function {
            Some(
                "move-to" | "set-position" | "enable" | "disable" | "place-at" | "set-av"
                | "mod-av" | "damage-av" | "restore-av" | "equip" | "unequip" | "kill"
                | "start-combat" | "add" | "remove" | "set-stage" | "set-variable" | "start"
                | "stop" | "set",
            ) => Some("game.write"),
            _ => Some("game.read"),
        },
        "script" => Some(if function == Some("call") {
            "game.write"
        } else {
            "script.functions"
        }),
        "events" => Some("events"),
        "hooks" => Some("hooks"),
        "storage" => Some("save"),
        "config" => Some("config"),
        "ui" => Some("ui"),
        "visual-bones" | "visual-tick" => Some("visual.bones"),
        "nif-data" => Some("visual.nif-data"),
        "world-query" => Some("visual.world"),
        _ => None,
    }
}

#[derive(Debug)]
pub struct ComponentInfo {
    pub imports: Vec<String>,
    pub exports: Vec<String>,
    pub cache_hit: bool,
}

pub struct Host {
    engine: &'static Engine,
    linker: Linker<Data>,
    cache: Option<Cache>,
    loaded: Loaded,
    save_seed: u64,
    start_time: Duration,
    time: GameTime,
    mods: Vec<RunningMod>,
    visual_start: usize,
    ticker: Option<TickerLease<'static>>,
}

impl Host {
    pub fn new(
        cache_trust: Option<CacheTrust<'_>>,
        save_seed: u64,
        start_time: Duration,
    ) -> Result<Self> {
        let engine = engine()?;
        let mut linker = Linker::new(engine);
        CodeMod::add_to_linker::<_, HasSelf<_>>(&mut linker, |data| data)?;
        wasi::link(&mut linker)?;
        let cache = cache_trust.and_then(|trust| match Cache::open(trust) {
            Ok(cache) => Some(cache),
            Err(e) => {
                tracing::warn!("code-mod cache unavailable: {e:#}");
                None
            }
        });
        Ok(Self {
            engine,
            linker,
            cache,
            save_seed,
            start_time,
            loaded: Loaded::default(),
            time: GameTime::default(),
            mods: Vec::new(),
            visual_start: 0,
            ticker: None,
        })
    }

    fn prepare(
        &self,
        manifest: &Manifest,
        bytes: &[u8],
    ) -> Result<(CodeModPre<Data>, ComponentInfo)> {
        ensure!(
            bytes.len() <= MAX_COMPONENT_BYTES,
            "component exceeds {MAX_COMPONENT_BYTES} bytes"
        );
        let (component, cache_hit) = match &self.cache {
            Some(cache) => cache.compile(self.engine, bytes)?,
            None => (Component::new(self.engine, bytes)?, false),
        };
        let ty = component.component_type();
        let mut imports = Vec::new();
        for (name, item) in ty.imports(self.engine) {
            imports.push(name.to_owned());
            let Some(name) = name.strip_prefix("nvforever:api/") else {
                continue;
            };
            let (interface, version) = name
                .split_once('@')
                .context("NVForever import has no API version")?;
            let version = Version::parse(version)?;
            ensure!(
                (version.major, version.minor) == (0, 1) && version.pre.is_empty(),
                "{name} is incompatible with code-mod API {API_VERSION}"
            );
            if matches!(
                interface,
                "types" | "log" | "game-time" | "random" | "codemod"
            ) {
                continue;
            }
            let functions: Vec<_> = match item.ty {
                wasmtime::component::types::ComponentItem::ComponentInstance(instance) => instance
                    .exports(self.engine)
                    .map(|(name, _)| Some(name.to_owned()))
                    .collect(),
                _ => Vec::new(),
            };
            for function in functions
                .iter()
                .map(|f| f.as_deref())
                .chain(functions.is_empty().then_some(None))
            {
                if let Some(permission) = permission(interface, function) {
                    ensure!(
                        manifest.permissions.contains(permission),
                        "interface {interface} requires permission {permission}"
                    );
                }
            }
            bail!("interface {interface} is unavailable in code-mod API M1");
        }
        let exports = ty
            .exports(self.engine)
            .map(|(name, _)| name.to_owned())
            .collect();
        let pre = self
            .linker
            .instantiate_pre(&component)
            .map_err(|e| e.context("link component imports"))?;
        // Bindgen checks all declared lifecycle export signatures without executing
        // the component or its core start functions during `fnvtool codemod check`.
        let pre =
            CodeModPre::new(pre).map_err(|e| e.context("validate code-mod lifecycle exports"))?;
        Ok((
            pre,
            ComponentInfo {
                imports,
                exports,
                cache_hit,
            },
        ))
    }

    pub fn check(&self, package: &Package) -> Result<ComponentInfo> {
        let bytes = package.bytes()?;
        Ok(self.prepare(&package.manifest, &bytes)?.1)
    }

    pub fn load_plan(
        &mut self,
        discovery: &Discovery,
        plan: &Plan,
        vfs: Option<&Vfs>,
    ) -> BTreeMap<String, String> {
        let mut failed = BTreeMap::new();
        for (id, reason) in &plan.disabled {
            tracing::info!("codemod[{id}]: {reason}");
        }
        for warning in &plan.warnings {
            tracing::warn!("{warning}");
        }
        for id in &plan.order {
            let result = (|| {
                let package = discovery
                    .packages
                    .get(id)
                    .context("package missing from discovery")?;
                for r in &package.manifest.load.requires {
                    let loaded = self.loaded.read().unwrap();
                    let valid = loaded
                        .get(&r.id)
                        .and_then(|s| Version::parse(s).ok())
                        .is_some_and(|v| r.version.matches(&v));
                    ensure!(valid, "requirement {} {} did not load", r.id, r.version);
                }
                self.load(&package.manifest, &package.read_bytes(vfs)?)
            })();
            if let Err(e) = result {
                tracing::warn!("codemod[{id}]: {e:?}");
                failed.insert(id.clone(), format!("{e:?}"));
            }
        }
        failed
    }

    pub fn load(&mut self, manifest: &Manifest, bytes: &[u8]) -> Result<()> {
        self.load_with_ticker(manifest, bytes, |engine| TICKERS.acquire(engine))
    }

    fn load_with_ticker(
        &mut self,
        manifest: &Manifest,
        bytes: &[u8],
        acquire: impl FnOnce(&Engine) -> Result<TickerLease<'static>>,
    ) -> Result<()> {
        let id = &manifest.id;
        ensure!(
            !self.mods.iter().any(|m| m.id == *id),
            "code mod {id} already loaded this session"
        );
        let (pre, _) = self.prepare(manifest, bytes)?;
        let total = Arc::new(MemoryBudget {
            used: AtomicUsize::new(0),
            cap: manifest.limits.memory_bytes(),
        });
        let visual = Arc::new(VisualSlot::default());
        self.loaded
            .write()
            .unwrap()
            .insert(id.clone(), manifest.version.to_string());
        let gameplay = self.instantiate(
            &pre,
            manifest,
            Arc::clone(&total),
            Some(Arc::downgrade(&visual)),
        );
        let gameplay = match gameplay {
            Ok(gameplay) => gameplay,
            Err(e) => {
                self.loaded.write().unwrap().remove(id);
                return Err(e).with_context(|| format!("codemod[{id}]: init failed"));
            }
        };
        if manifest.permissions.contains("visual.bones") {
            let start = || -> Result<Tier> {
                if self.ticker.is_none() {
                    self.ticker = Some(acquire(self.engine)?);
                }
                self.instantiate(&pre, manifest, total, None)
            };
            match start() {
                Ok(tier) => *visual.lock().unwrap() = Some(tier),
                Err(e) => tracing::warn!("codemod[{id}]: visual init failed: {e:?}"),
            }
        }
        self.mods.push(RunningMod {
            id: id.clone(),
            gameplay: Some(gameplay),
            visual,
            frame_fuel: FRAME_FUEL,
        });
        Ok(())
    }

    fn instantiate(
        &self,
        pre: &CodeModPre<Data>,
        manifest: &Manifest,
        total: Arc<MemoryBudget>,
        reclaim: Option<Weak<VisualSlot>>,
    ) -> Result<Tier> {
        let id = &manifest.id;
        let visual = reclaim.is_none();
        let visual_log = visual.then(SharedLog::default);
        let rng = Arc::new(Mutex::new(rng(
            self.save_seed,
            id,
            if visual { b"visual" } else { b"gameplay" },
        )));
        let mut store = Store::new(
            self.engine,
            Data {
                id: id.clone(),
                time: self.time,
                wasi: wasi::State::new(id, self.start_time, Arc::clone(&rng), visual_log.clone()),
                visual_log,
                rng,
                loaded: Arc::clone(&self.loaded),
                limits: Limits {
                    used: 0,
                    total,
                    reclaim,
                },
            },
        );
        store.limiter(|data| &mut data.limits);
        store.set_epoch_deadline(u64::MAX / 2);
        if visual {
            store.set_hostcall_fuel(VISUAL_HOSTCALL_FUEL);
        }
        store.set_fuel(INIT_FUEL)?;
        let bindings = pre.instantiate(&mut store)?;
        if let Err(message) = bindings.call_init(&mut store)? {
            bail!("guest init: {message}");
        }
        Ok(Tier { store, bindings })
    }

    pub fn begin_frame(&mut self, time: GameTime) {
        if time.frame != self.time.frame {
            for module in &mut self.mods {
                module.frame_fuel = FRAME_FUEL;
            }
        }
        self.time = time;
    }

    pub fn gameplay_active(&self, id: &str) -> bool {
        self.loaded.read().unwrap().contains_key(id)
    }

    pub fn visual_active(&self, id: &str) -> bool {
        self.mods
            .iter()
            .any(|m| m.id == id && m.visual.lock().unwrap().is_some())
    }

    pub fn random_state(&self, id: &str) -> Option<RandomState> {
        let store = &self
            .mods
            .iter()
            .find(|m| m.id == id)?
            .gameplay
            .as_ref()?
            .store;
        Some(store.data().rng.lock().unwrap().clone())
    }

    pub fn restore_random(&mut self, id: &str, state: RandomState) -> bool {
        let Some(store) = self
            .mods
            .iter_mut()
            .find(|m| m.id == id)
            .and_then(|m| m.gameplay.as_mut())
            .map(|tier| &mut tier.store)
        else {
            return false;
        };
        *store.data().rng.lock().unwrap() = state;
        true
    }

    pub fn config_changed(&mut self, id: &str, key: &str) -> Result<Option<u64>> {
        self.gameplay_call(id, |bindings, store| {
            bindings.call_on_config_changed(store, key)
        })
    }

    pub fn shutdown(&mut self) {
        for i in 0..self.mods.len() {
            let id = self.mods[i].id.clone();
            let _ = self.gameplay_call(&id, |bindings, store| bindings.call_on_shutdown(store));
        }
        self.mods.clear();
        self.ticker = None;
        self.loaded.write().unwrap().clear();
    }

    fn gameplay_call(
        &mut self,
        id: &str,
        f: impl FnOnce(&CodeMod, &mut Store<Data>) -> wasmtime::Result<()>,
    ) -> Result<Option<u64>> {
        let Some(module) = self.mods.iter_mut().find(|m| m.id == id) else {
            return Ok(None);
        };
        let Some(tier) = module.gameplay.as_mut() else {
            return Ok(None);
        };
        tier.set_time(self.time);
        let budget = CALL_FUEL.min(module.frame_fuel);
        let result = tier.store.set_fuel(budget).and_then(|()| {
            if budget == 0 {
                return Err(wasmtime::Error::msg("gameplay frame fuel exhausted"));
            }
            f(&tier.bindings, &mut tier.store)
        });
        let used = budget - tier.store.get_fuel()?;
        module.frame_fuel -= used;
        match result {
            Ok(()) => Ok(Some(used)),
            Err(e) => {
                tracing::error!("codemod[{id}]: gameplay stopped after {used} fuel: {e:?}");
                module.gameplay = None;
                *module.visual.lock().unwrap() = None;
                self.loaded.write().unwrap().remove(id);
                Err(e.into())
            }
        }
    }

    pub fn visual_frame(&mut self, dt: f32, budget: Duration) -> Result<()> {
        let start = Instant::now();
        self.visual_frame_with_clock(dt, budget, || start.elapsed());
        Ok(())
    }

    fn visual_frame_with_clock(
        &mut self,
        dt: f32,
        budget: Duration,
        mut elapsed: impl FnMut() -> Duration,
    ) {
        let Some(ticker) = &self.ticker else { return };
        let count = self.mods.len();
        if count == 0 {
            return;
        }
        let first = self.visual_start;
        self.visual_start = (first + 1) % count;
        for offset in 0..count {
            let module = &self.mods[(first + offset) % count];
            let mut visual = module.visual.lock().unwrap();
            let Some(tier) = visual.as_mut() else {
                continue;
            };
            if budget.saturating_sub(elapsed()) < EPOCH_PERIOD * VISUAL_EPOCHS as u32 {
                break;
            }
            tier.set_time(self.time);
            let result = {
                let _epoch = ticker.enter();
                tier.call_visual(dt, VISUAL_EPOCHS)
            };
            if let Err(e) = result {
                tracing::error!("codemod[{}]: visual tier stopped: {e:?}", module.id);
                *visual = None;
            }
        }
    }
}

struct Tier {
    store: Store<Data>,
    bindings: CodeMod,
}

impl Tier {
    fn call_visual(&mut self, dt: f32, epochs: u64) -> wasmtime::Result<()> {
        if let Some(log) = &self.store.data().visual_log {
            *log.lock().unwrap() = VisualLog::default();
        }
        self.store.set_fuel(u64::MAX)?;
        self.store.set_epoch_deadline(epochs);
        self.bindings.call_on_visual_tick(&mut self.store, dt)
    }
    fn set_time(&mut self, time: GameTime) {
        self.store.data_mut().time = time;
    }
}

struct RunningMod {
    id: String,
    gameplay: Option<Tier>,
    visual: Arc<VisualSlot>,
    frame_fuel: u64,
}

#[cfg(test)]
mod tests;
