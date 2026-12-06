use crate::cache::Cache;
use crate::{CacheTrust, Discovery, Manifest, Package, Plan, API_VERSION, MAX_COMPONENT_BYTES};
use anyhow::{bail, ensure, Context, Result};
use fnv_game::{
    functions::{
        codemod::{capability, Capability, Registry, SignatureId},
        Ctx,
    },
    game::Game,
};
use fnv_save::CodeModSaveState;
use fnv_script::vm::XVal;
use fnv_vfs::Vfs;
use rand_chacha::ChaCha8Rng;
use rand_core::{RngCore, SeedableRng};
use semver::Version;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};
use wasmtime::component::types::{ComponentItem, Type};
use wasmtime::component::{Component, HasSelf, Linker, TypedFunc};
use wasmtime::{Config, Engine, ResourceLimiter, Store, Strategy};

mod bridge;
mod epoch;
mod extensions;
mod gameplay;
mod persistence;
use bridge::{Bridge, GuestCall};
pub use bridge::{ErrorCode, GuestError};
pub use persistence::MAX_STORAGE_BYTES;
mod visual;
pub use visual::{
    BoneRotation, BoneTransform, NifDataHost, RaycastHit, VisualBonesHost, VisualHost,
    VisualSkeletonView, VisualVec3, WorldQueryHost,
};
mod visual_log;
mod wasi;

use epoch::{TickerLease, TICKERS};
use visual_log::{SharedLog, VisualLog};

wasmtime::component::bindgen!({
    path: "../../schemas/codemod/wit",
    world: "code-mod-host",
    imports: {
        "nvforever:api/forms": async | trappable,
        "nvforever:api/refs": async | trappable,
        "nvforever:api/actors": async | trappable,
        "nvforever:api/inventory": async | trappable,
        "nvforever:api/quests": async | trappable,
        "nvforever:api/globals": async | trappable,
        "nvforever:api/script": async | trappable,
        "nvforever:api/random": trappable,
        "nvforever:api/storage": trappable,
        "nvforever:api/ui": async | trappable,
        "nvforever:api/config": trappable,
        "nvforever:api/visual-bones": trappable,
        "nvforever:api/nif-data": trappable,
        "nvforever:api/world-query": trappable,
    },
    exports: { default: async },
});

use nvforever::api::{codemod, game_time, log, random, storage, types};

pub const INIT_FUEL: u64 = 200_000_000;
pub const CALL_FUEL: u64 = 10_000_000;
pub const FRAME_FUEL: u64 = 20_000_000;
/// Canonical-lift fuel per visual host call. Wasmtime 51 charges the encoded
/// byte length before validating or copying a guest string.
pub const VISUAL_HOSTCALL_FUEL: usize = 16 * 1024;
/// Per canonical transfer, with room for the full code-mod storage budget.
const GAMEPLAY_HOSTCALL_FUEL: usize = 2 * 1024 * 1024;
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
static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

fn next_instance_id() -> Result<u64> {
    NEXT_INSTANCE_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .ok()
        .context("code-mod instance IDs exhausted")
}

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
    visual_state: Option<visual::State>,
    bridge: Bridge,
    permissions: std::collections::BTreeSet<String>,
    prefix: String,
    mod_index: usize,
    instance_id: u64,
    init: bool,
    storage: BTreeMap<String, Vec<u8>>,
    extensions: extensions::State,
    in_hook: bool,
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
    fn next_u32(&mut self) -> wasmtime::Result<u32> {
        self.check_random_stage()?;
        Ok(self.rng.lock().unwrap().next_u32())
    }
    fn next_f32(&mut self) -> wasmtime::Result<f32> {
        Ok((random::Host::next_u32(self)? >> 8) as f32 / 16_777_216.0)
    }
}

impl Data {
    fn check_random_stage(&self) -> wasmtime::Result<()> {
        if self.in_hook {
            return Err(gameplay::trap(gameplay::error(
                ErrorCode::WrongStage,
                "random imports cannot run in a hook",
            )));
        }
        Ok(())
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
    registry: Registry,
    call_stack: Vec<usize>,
    saved: BTreeMap<String, CodeModSaveState>,
    visual_start: usize,
    ticker: Option<TickerLease<'static>>,
    visual_host: Option<Arc<dyn VisualHost>>,
}

/// Owns the host borrow while a store runs. The active frame always ends
/// before the caller handles a guest error or disposes of the store.
struct CallFrame<'a> {
    host: &'a mut Host,
}

impl<'a> CallFrame<'a> {
    fn new(host: &'a mut Host, index: usize) -> Self {
        host.call_stack.push(index);
        Self { host }
    }
}

impl Drop for CallFrame<'_> {
    fn drop(&mut self) {
        self.host.call_stack.pop();
    }
}

/// Owns the detached tier while its guest is running. A failed or unwound call
/// preserves persistent data and retires this store before its frame ends.
struct GameplayStore<'a> {
    frame: CallFrame<'a>,
    index: usize,
    tier: Option<Tier>,
}

impl Drop for GameplayStore<'_> {
    fn drop(&mut self) {
        if let Some(tier) = self.tier.take() {
            let host = &mut self.frame.host;
            let module = &host.mods[self.index];
            host.saved.insert(
                module.id.clone(),
                persistence::snapshot_tier(&module.version, &tier),
            );
            *module.visual.lock().unwrap_or_else(|e| e.into_inner()) = None;
            host.loaded
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&module.id);
            host.registry.remove_mod(self.index);
        }
    }
}

fn contain_host_panic<T>(call: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(call))
        .map_err(|_| anyhow::anyhow!("code-mod host operation panicked"))?
}

struct VmDispatch(Arc<Mutex<Host>>);

impl fnv_game::functions::codemod::Runtime for VmDispatch {
    fn gameplay_stage(&self, game: &mut Game<'_>, dt: Option<f32>) {
        if let Ok(mut host) = self.0.try_lock() {
            host.gameplay_stage(game, dt);
        }
    }

    fn hook(&self, game: &mut Game<'_>, hook: fnv_game::code_mod::Hook, value: f64) -> f64 {
        self.0
            .try_lock()
            .map_or(value, |mut host| host.apply_hook(game, hook, value))
    }

    fn call(
        &self,
        game: &mut Game<'_>,
        name: &str,
        ctx: &Ctx,
        args: Vec<XVal>,
    ) -> std::result::Result<XVal, String> {
        let mut host = match self.0.try_lock() {
            Ok(host) => host,
            Err(std::sync::TryLockError::Poisoned(error)) => {
                self.0.clear_poison();
                error.into_inner()
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err("code-mod VM re-entry denied".into());
            }
        };
        if !matches!(
            host.registry.by_name(&game.data.table, name),
            Some(fnv_game::functions::Kind::CodeMod { .. })
        ) {
            return Err(format!("unknown code-mod function {name}"));
        }
        host.call_function(game, name, ctx, args)
            .map_err(|e| e.to_string())
    }
}

impl Host {
    /// Connect name-only script VM calls to this host for the life of the game.
    pub fn attach_to_game(host: Arc<Mutex<Self>>, game: &mut Game<'_>) {
        game.set_code_mod_runtime(Some(Arc::new(VmDispatch(host))));
    }

    pub fn new(
        cache_trust: Option<CacheTrust<'_>>,
        save_seed: u64,
        start_time: Duration,
    ) -> Result<Self> {
        let engine = engine()?;
        let mut linker = Linker::new(engine);
        CodeModHost::add_to_linker::<_, HasSelf<_>>(&mut linker, |data| data)?;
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
            registry: Registry::default(),
            call_stack: Vec::new(),
            saved: BTreeMap::new(),
            visual_start: 0,
            ticker: None,
            visual_host: None,
        })
    }

    /// Install the render adapter before loading any guest instances.
    pub fn set_visual_host(&mut self, adapter: Arc<dyn VisualHost>) -> Result<()> {
        ensure!(
            self.mods.is_empty(),
            "attach the visual host before loading code mods"
        );
        self.visual_host = Some(adapter);
        Ok(())
    }

    fn prepare(
        &self,
        manifest: &Manifest,
        bytes: &[u8],
    ) -> Result<(CodeModHostPre<Data>, ComponentInfo)> {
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
        let mut legacy_remove = false;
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
                ComponentItem::ComponentInstance(instance) => {
                    if interface == "storage" {
                        legacy_remove |= instance.get_export(self.engine, "remove").is_some_and(
                            |export| matches!(export.ty, ComponentItem::ComponentFunc(func)
                                if func.results().next().is_none()),
                        );
                    }
                    instance
                        .exports(self.engine)
                        .filter_map(|(name, item)| match item.ty {
                            ComponentItem::ComponentFunc(_) => Some(Some(name.to_owned())),
                            _ => None,
                        })
                        .collect()
                }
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
            ensure!(
                matches!(
                    interface,
                    "forms"
                        | "refs"
                        | "actors"
                        | "inventory"
                        | "quests"
                        | "globals"
                        | "script"
                        | "storage"
                        | "events"
                        | "hooks"
                        | "config"
                        | "ui"
                        | "visual-bones"
                        | "nif-data"
                        | "world-query"
                ),
                "interface {interface} is unavailable in code-mod API {API_VERSION}"
            );
        }
        let mut exports = Vec::new();
        for (name, item) in ty.exports(self.engine) {
            if name == "on-visual-tick" {
                ensure!(
                    matches!(item.ty, ComponentItem::ComponentFunc(func)
                        if func.params().len() == 1
                            && matches!(func.params().next(), Some((_, Type::Float32)))
                            && func.results().len() == 0),
                    "invalid on-visual-tick export signature"
                );
            }
            exports.push(name.to_owned());
        }
        let pre = if legacy_remove {
            // M2a guests imported remove without a result. Keep that ABI for
            // those guests and enforce the same permission and stage checks.
            let mut linker = self.linker.clone();
            linker.allow_shadowing(true);
            linker.instance("nvforever:api/storage@0.1.0")?.func_wrap(
                "remove",
                |mut store: wasmtime::StoreContextMut<'_, Data>, (key,): (String,)| {
                    storage::Host::remove(store.data_mut(), key)?.map_err(gameplay::trap)
                },
            )?;
            linker.instantiate_pre(&component)
        } else {
            self.linker.instantiate_pre(&component)
        }
        .map_err(|e| e.context("link component imports"))?;
        // Check required lifecycle signatures without executing the component
        // or its core start functions during `fnvtool codemod check`.
        let pre = CodeModHostPre::new(pre)
            .map_err(|e| e.context("validate code-mod lifecycle exports"))?;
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
        self.load_plan_with_game(discovery, plan, vfs, None)
    }

    pub fn load_plan_in_game(
        &mut self,
        discovery: &Discovery,
        plan: &Plan,
        vfs: Option<&Vfs>,
        game: &mut Game<'_>,
    ) -> BTreeMap<String, String> {
        self.load_plan_with_game(discovery, plan, vfs, Some(game))
    }

    fn load_plan_with_game(
        &mut self,
        discovery: &Discovery,
        plan: &Plan,
        vfs: Option<&Vfs>,
        mut game: Option<&mut Game<'_>>,
    ) -> BTreeMap<String, String> {
        let mut failed = BTreeMap::new();
        let ini = discovery
            .home
            .as_deref()
            .map(crate::config::overrides)
            .unwrap_or_default();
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
                self.load_impl(
                    &package.manifest,
                    &package.read_bytes(vfs)?,
                    game.as_deref_mut(),
                    extensions::State::from_package(package, &ini)?,
                    |engine| TICKERS.acquire(engine),
                )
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

    pub fn load_in_game(
        &mut self,
        manifest: &Manifest,
        bytes: &[u8],
        game: &mut Game<'_>,
    ) -> Result<()> {
        self.load_impl(manifest, bytes, Some(game), Default::default(), |engine| {
            TICKERS.acquire(engine)
        })
    }

    fn load_with_ticker(
        &mut self,
        manifest: &Manifest,
        bytes: &[u8],
        acquire: impl FnOnce(&Engine) -> Result<TickerLease<'static>>,
    ) -> Result<()> {
        self.load_impl(manifest, bytes, None, Default::default(), acquire)
    }

    fn load_impl(
        &mut self,
        manifest: &Manifest,
        bytes: &[u8],
        mut game: Option<&mut Game<'_>>,
        extensions: extensions::State,
        acquire: impl FnOnce(&Engine) -> Result<TickerLease<'static>>,
    ) -> Result<()> {
        let id = &manifest.id;
        ensure!(
            !self.mods.iter().any(|m| m.id == *id),
            "code mod {id} already loaded this session"
        );
        ensure!(
            self.saved.len()
                + self
                    .mods
                    .iter()
                    .filter(|m| m.gameplay.is_some() && !self.saved.contains_key(&m.id))
                    .count()
                < fnv_save::MAX_CODE_MODS
                || self.saved.contains_key(id),
            "too many code-mod save records"
        );
        ensure!(
            manifest.version.to_string().len() <= fnv_save::MAX_CODE_MOD_VERSION_BYTES,
            "code-mod version exceeds the save length limit"
        );
        let (pre, info) = self.prepare(manifest, bytes)?;
        let instance_id = next_instance_id()?;
        let total = Arc::new(MemoryBudget {
            used: AtomicUsize::new(0),
            cap: manifest.limits.memory_bytes(),
        });
        let visual = Arc::new(VisualSlot::default());
        self.loaded
            .write()
            .unwrap()
            .insert(id.clone(), manifest.version.to_string());
        let gameplay = contain_host_panic(|| {
            self.instantiate(
                &pre,
                manifest,
                Limits {
                    used: 0,
                    total: Arc::clone(&total),
                    reclaim: Some(Arc::downgrade(&visual)),
                },
                game.as_deref_mut(),
                extensions,
                instance_id,
            )
        });
        let gameplay = match gameplay {
            Ok(gameplay) => gameplay,
            Err(e) => {
                self.loaded.write().unwrap().remove(id);
                self.registry.remove_mod(self.mods.len());
                if let Some(game) = game {
                    game.code_mod_purge_boxes(instance_id);
                }
                return Err(e).with_context(|| format!("codemod[{id}]: init failed"));
            }
        };
        if manifest.permissions.contains("visual.bones")
            && info.exports.iter().any(|name| name == "on-visual-tick")
        {
            let start = || -> Result<Tier> {
                if self.ticker.is_none() {
                    self.ticker = Some(acquire(self.engine)?);
                }
                self.instantiate(
                    &pre,
                    manifest,
                    Limits {
                        used: 0,
                        total,
                        reclaim: None,
                    },
                    None,
                    gameplay.store.data().extensions.visual_config(),
                    next_instance_id()?,
                )
            };
            match contain_host_panic(start) {
                Ok(tier) => *visual.lock().unwrap() = Some(tier),
                Err(e) => tracing::warn!("codemod[{id}]: visual init failed: {e:?}"),
            }
        }
        self.mods.push(RunningMod {
            id: id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.to_string(),
            gameplay: Some(gameplay),
            visual,
            frame_fuel: FRAME_FUEL,
        });
        Ok(())
    }

    fn instantiate(
        &mut self,
        pre: &CodeModHostPre<Data>,
        manifest: &Manifest,
        limits: Limits,
        mut game: Option<&mut Game<'_>>,
        extensions: extensions::State,
        instance_id: u64,
    ) -> Result<Tier> {
        let id = &manifest.id;
        let visual = limits.reclaim.is_none();
        let visual_log = visual.then(SharedLog::default);
        let rng = Arc::new(Mutex::new(rng(
            self.save_seed,
            id,
            if visual { b"visual" } else { b"gameplay" },
        )));
        let bridge = Bridge::default();
        // Derive the instance's fixed WASI seed from the fresh stream before
        // replacing its live RNG with the save's exact continuation.
        let wasi = wasi::State::new(id, self.start_time, Arc::clone(&rng), visual_log.clone());
        let saved = if visual { None } else { self.saved.get(id) };
        let storage = match saved {
            Some(saved) => {
                *rng.lock().unwrap() = persistence::restore_rng(&saved.rng)?;
                saved.storage.clone()
            }
            None => BTreeMap::new(),
        };
        let mut store = Store::new(
            self.engine,
            Data {
                id: id.clone(),
                time: self.time,
                wasi,
                visual_log,
                visual_state: visual
                    .then(|| visual::State::new(self.visual_host.clone(), id.clone())),
                rng,
                loaded: Arc::clone(&self.loaded),
                bridge: bridge.clone(),
                permissions: manifest.permissions.clone(),
                prefix: manifest.function_prefix.clone(),
                mod_index: self.mods.len(),
                instance_id,
                init: false,
                storage,
                extensions,
                in_hook: false,
                limits,
            },
        );
        store.limiter(|data| &mut data.limits);
        store.set_epoch_deadline(u64::MAX / 2);
        store.set_hostcall_fuel(if visual {
            VISUAL_HOSTCALL_FUEL
        } else {
            GAMEPLAY_HOSTCALL_FUEL
        });
        store.set_fuel(INIT_FUEL)?;
        let instance = bridge.drive(
            self,
            game.as_deref_mut(),
            pre.instance_pre().instantiate_async(&mut store),
        )?;
        let bindings = CodeModHost::new(&mut store, &instance)?;
        let call_function = instance
            .get_func(&mut store, "call-function")
            .map(|f| f.typed::<_, _>(&store))
            .transpose()?;
        let on_visual_tick = instance
            .get_func(&mut store, "on-visual-tick")
            .map(|f| f.typed(&store))
            .transpose()?;
        let on_event = instance
            .get_func(&mut store, "on-event")
            .map(|f| f.typed(&store))
            .transpose()?;
        let on_hook = instance
            .get_func(&mut store, "on-hook")
            .map(|f| f.typed(&store))
            .transpose()?;
        let on_config = instance
            .get_func(&mut store, "on-config-changed")
            .map(|f| f.typed(&store))
            .transpose()?;
        let mod_index = self.mods.len();
        store.data_mut().init = true;
        let outcome = {
            let frame = CallFrame::new(self, mod_index);
            bridge.drive(frame.host, game, bindings.call_init(&mut store))
        };
        store.data_mut().init = false;
        if let Some(state) = &mut store.data_mut().visual_state {
            state.end_call();
        }
        if let Err(message) = outcome? {
            bail!("guest init: {message}");
        }
        ensure!(
            call_function.is_some() || !self.registry.has_mod(mod_index),
            "guest registered functions without a call-function export"
        );
        ensure!(
            on_hook.is_some() || store.data().extensions.hooks == 0,
            "guest registered hooks without an on-hook export"
        );
        Ok(Tier {
            store,
            bindings,
            on_visual_tick,
            call_function,
            on_event,
            on_hook,
            on_config,
        })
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
        self.lifecycle_call(id, None, GuestCall::Config(key))
    }

    pub fn config_changed_in_game(
        &mut self,
        id: &str,
        key: &str,
        game: &mut Game<'_>,
    ) -> Result<Option<u64>> {
        self.lifecycle_call(id, Some(game), GuestCall::Config(key))
    }

    pub fn shutdown(&mut self) {
        self.shutdown_impl(None);
    }

    pub fn shutdown_in_game(&mut self, game: &mut Game<'_>) {
        self.shutdown_impl(Some(game));
    }

    fn shutdown_impl(&mut self, mut game: Option<&mut Game<'_>>) {
        for i in 0..self.mods.len() {
            let id = self.mods[i].id.clone();
            let _ = self.lifecycle_call(&id, game.as_deref_mut(), GuestCall::Shutdown);
        }
        self.saved = self.snapshot();
        self.mods.clear();
        self.registry = Registry::default();
        self.ticker = None;
        self.loaded.write().unwrap().clear();
    }

    fn lifecycle_call(
        &mut self,
        id: &str,
        game: Option<&mut Game<'_>>,
        call: GuestCall<'_>,
    ) -> Result<Option<u64>> {
        let Some(index) = self
            .mods
            .iter()
            .position(|m| m.id == id && m.gameplay.is_some())
        else {
            return Ok(None);
        };
        let (_, used) = self.run_gameplay(index, game, call)?;
        Ok(Some(used))
    }

    /// Invoke the game's named function registry using VM values.
    pub fn call_function(
        &mut self,
        game: &mut Game<'_>,
        name: &str,
        ctx: &Ctx,
        args: Vec<XVal>,
    ) -> std::result::Result<XVal, GuestError> {
        let kind = self.registry.by_name(&game.data.table, name);
        if !matches!(kind, Some(fnv_game::functions::Kind::CodeMod { .. }))
            && capability(&game.data.table, name) != Capability::Gameplay
        {
            return Err(GuestError::new(
                types::ErrorCode::Denied,
                format!("{name} is outside the gameplay capability"),
            ));
        }
        let Some(kind) = kind else {
            return match game.invoke_gameplay_extender(name, ctx, &args) {
                Some(result) => result.map_err(GuestError::from),
                None => Err(GuestError::new(
                    types::ErrorCode::NotFound,
                    format!("unknown gameplay function {name}"),
                )),
            };
        };
        game.invoke_named(name, kind, ctx, args, |game, index, id, sig, ctx, args| {
            self.call_mod_function(game, index, id, sig, ctx, args)
        })
    }

    fn call_mod_function(
        &mut self,
        game: &mut Game<'_>,
        index: usize,
        id: u32,
        sig: SignatureId,
        ctx: &Ctx,
        args: Vec<XVal>,
    ) -> std::result::Result<XVal, GuestError> {
        if self.call_stack.len() >= 8 || self.call_stack.contains(&index) {
            return Err(GuestError::new(
                types::ErrorCode::Denied,
                "code-mod function re-entry denied",
            ));
        }
        let signature = self
            .registry
            .signature(sig)
            .cloned()
            .ok_or_else(|| GuestError::from("function signature missing".to_string()))?;
        signature
            .check_args(&args)
            .map_err(|message| GuestError::new(types::ErrorCode::InvalidArg, message))?;
        let args = args
            .into_iter()
            .zip(&signature.params)
            .map(|(value, param)| bridge::to_wit(value, param.kind))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let context = nvforever::api::script::CallCtx {
            calling_ref: ctx.on.map(|r| r.0),
            self_ref: ctx.self_ref.map(|r| r.0),
            unit: ctx.unit.to_string(),
        };
        let (returned, _) = self
            .run_gameplay(
                index,
                Some(game),
                GuestCall::Function {
                    id,
                    args: &args,
                    context: &context,
                },
            )
            .map_err(|err| GuestError::from(err.to_string()))?;
        let bridge::GuestOutput::Function(value) = returned else {
            unreachable!("function result");
        };
        let value = bridge::from_wit(value.map_err(GuestError::from)?);
        if !signature.returns.accepts(&value) {
            return Err(GuestError::new(
                types::ErrorCode::WrongType,
                "code-mod return value does not match its signature",
            ));
        }
        Ok(value)
    }

    fn run_gameplay(
        &mut self,
        index: usize,
        mut game: Option<&mut Game<'_>>,
        call: GuestCall<'_>,
    ) -> Result<(bridge::GuestOutput, u64)> {
        let module = &mut self.mods[index];
        let mut tier = module
            .gameplay
            .take()
            .context("gameplay instance is unavailable")?;
        let budget = CALL_FUEL.min(module.frame_fuel);
        tier.set_time(self.time);
        let mut running = GameplayStore {
            frame: CallFrame::new(self, index),
            index,
            tier: Some(tier),
        };
        let tier = running.tier.as_mut().expect("running tier");
        let result = contain_host_panic(|| {
            tier.store.set_fuel(budget)?;
            ensure!(budget != 0, "gameplay frame fuel exhausted");
            let bridge = tier.store.data().bridge.clone();
            tier.store.data_mut().in_hook = matches!(call, GuestCall::Hook(..));
            let result = bridge.drive(running.frame.host, game.as_deref_mut(), call.run(tier));
            tier.store.data_mut().in_hook = false;
            Ok(result?)
        });
        let used = budget - tier.store.get_fuel()?;
        let module = &mut running.frame.host.mods[index];
        module.frame_fuel -= used;
        match result {
            Ok(value) => {
                module.gameplay = running.tier.take();
                Ok((value, used))
            }
            Err(e) => {
                tracing::error!(
                    "codemod[{}]: gameplay stopped after {used} fuel: {e:?}",
                    module.id
                );
                if let Some(game) = game {
                    game.code_mod_show_message(format!(
                        "Code mod {} stopped. See the log.",
                        module.name
                    ));
                }
                Err(e)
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
                contain_host_panic(|| Ok(tier.call_visual(dt, VISUAL_EPOCHS)?))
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
    bindings: CodeModHost,
    on_visual_tick: Option<TypedFunc<(f32,), ()>>,
    on_event: Option<TypedFunc<(nvforever::api::events::Event,), ()>>,
    on_hook: Option<extensions::HookFunc>,
    on_config: Option<TypedFunc<(String,), ()>>,
    call_function:
        Option<TypedFunc<bridge::FunctionArgs, (std::result::Result<types::Value, String>,)>>,
}

impl Tier {
    fn call_visual(&mut self, dt: f32, epochs: u64) -> wasmtime::Result<()> {
        if let Some(log) = &self.store.data().visual_log {
            *log.lock().unwrap() = VisualLog::default();
        }
        self.store.set_fuel(u64::MAX)?;
        self.store.set_epoch_deadline(epochs);
        let tick = self
            .on_visual_tick
            .as_ref()
            .expect("visual tier requires a tick export");
        if let Some(state) = &mut self.store.data_mut().visual_state {
            state.in_tick = true;
        }
        let result = Bridge::without_game(tick.call_async(&mut self.store, (dt,)));
        if let Some(state) = &mut self.store.data_mut().visual_state {
            state.end_call();
        }
        result
    }
    fn set_time(&mut self, time: GameTime) {
        self.store.data_mut().time = time;
    }
}

struct RunningMod {
    id: String,
    name: String,
    version: String,
    gameplay: Option<Tier>,
    visual: Arc<VisualSlot>,
    frame_fuel: u64,
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod gameplay_tests;

#[cfg(test)]
mod reentry_tests;

#[cfg(test)]
mod m3a_tests;

#[cfg(test)]
mod visual_tests;
