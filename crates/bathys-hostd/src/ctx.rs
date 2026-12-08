// SPDX-License-Identifier: GPL-2.0-or-later
//! `HostCtx`: what every module shares (architect-owned).
//!
//! One `HostCtx` exists per running host. It is a cheap `Arc` clone and holds:
//! - [`Paths`] (§2, `BATHYS_HOME` for tests) and hostd's uid;
//! - the `state.json` store ([`StateStore`]): host settings, the enabled set, grants, consent
//!   records, openUrl approvals, hardware confirms, plugin setting values;
//! - the event bus ([`EventBus`]) and the connection registry ([`ClientHub`]);
//! - the wall clock ([`Clock`]); monotonic time is `tokio::time` (see [`clock`]);
//! - per-layer health ([`HostCtx::layer_health`]), safe mode, the gamescope environment;
//! - the [`Services`] table, set once by [`crate::Host::start`] before any task runs;
//! - the shutdown signal.
//!
//! Settings and plugin settings change only through [`HostCtx::set_setting`] and
//! [`HostCtx::set_plugin_setting`], which validate, persist atomically and then emit
//! [`Event::SettingChanged`] / [`Event::PluginSettingChanged`].

pub mod clock;
pub mod state;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use serde_json::{Map, Value};
use tokio::sync::watch;

use bathys_proto::api::{HostSettings, LayerHealth, LayersHealth};
use bathys_proto::layers::LayerState;
use bathys_proto::paths::Paths;

pub use clock::{Clock, FakeClock, SystemClock};
pub use state::{HardwareConfirms, LoadOutcome, StateDoc, StateStore};

use crate::clients::ClientHub;
use crate::events::{Event, EventBus, HostUiSource, Subscription};
use crate::runs::SafeMode;
use crate::types::{rpc_err, ErrorCode, Layer, LayerFlags, LayerSet, Manifest, RpcResult};
use crate::Services;

/// Why hostd stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShutdownReason {
    /// SIGTERM, SIGINT, or [`crate::HostHandle::shutdown`].
    Requested,
    /// Restart in place (`safemode.set`, §4): `main` re-executes hostd after a clean shutdown.
    Restart,
    /// An unrecoverable error; `main` exits non-zero so systemd restarts it.
    Fatal(String),
}

/// What [`HostCtx::open`] needs.
#[derive(Debug, Clone)]
pub struct CtxOptions {
    /// Resolved paths.
    pub paths: Paths,
    /// hostd's uid (peer-credential checks, directory ownership).
    pub uid: u32,
    /// Wall clock.
    pub clock: Arc<dyn Clock>,
    /// Safe-mode decision for this run ([`crate::runs::record_start`]).
    pub safe_mode: SafeMode,
    /// `%t/gamescope-environment` (§2).
    pub gamescope_env_file: PathBuf,
}

struct Inner {
    paths: Paths,
    uid: u32,
    clock: Arc<dyn Clock>,
    state: StateStore,
    load_outcome: LoadOutcome,
    bus: EventBus,
    clients: ClientHub,
    layers: watch::Sender<LayersHealth>,
    safe_mode: SafeMode,
    gamescope_env_file: PathBuf,
    gamescope_env: RwLock<Vec<(&'static str, String)>>,
    host_ui: Mutex<BTreeSet<HostUiSource>>,
    /// Layers the crash breaker turned off in this run, until their setting is turned on (§4).
    tripped: Mutex<BTreeSet<Layer>>,
    services: OnceLock<Services>,
    shutdown: watch::Sender<Option<ShutdownReason>>,
}

/// The shared host context.
#[derive(Clone)]
pub struct HostCtx(Arc<Inner>);

impl std::fmt::Debug for HostCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostCtx")
            .field("state_dir", &self.0.paths.state_dir)
            .field("safe_mode", &self.0.safe_mode)
            .finish()
    }
}

fn layer(state: LayerState, reason: Option<&str>) -> LayerHealth {
    LayerHealth { state, reason: reason.map(str::to_owned) }
}

/// The L2/L3 health that follows from the settings alone: off (with why) or waiting for M3.
fn layer_from_settings(on: bool, safe: bool, tripped: bool) -> LayerHealth {
    if safe {
        layer(LayerState::Off, Some("safe mode"))
    } else if tripped {
        let why = "turned off by the crash breaker: Steam's UI reloaded twice soon after Bathysphere connected \
                   (hostd.log has the times)";
        layer(LayerState::Off, Some(why))
    } else if !on {
        layer(LayerState::Off, Some("turned off in settings"))
    } else {
        layer(LayerState::Unavailable, Some("connecting to Steam"))
    }
}

impl HostCtx {
    /// Create the data, state, cache and run directories (0700, owned by `uid`), load
    /// `state.json` and read the gamescope environment.
    pub fn open(opts: CtxOptions) -> std::io::Result<HostCtx> {
        let p = &opts.paths;
        for dir in [&p.data_dir, &p.state_dir, &p.cache_dir, &p.runtime_dir, &p.logs_dir()] {
            crate::util::fs::ensure_private_dir(dir, opts.uid)?;
        }
        let (state, load_outcome) = StateStore::load(&p.state_file(), opts.clock.now_ms())?;
        let settings = state.read(|d| d.file.settings.clone());
        let safe = opts.safe_mode.on();
        let health = LayersHealth {
            l0: layer(LayerState::Ok, None),
            l1: layer(LayerState::Ok, None),
            l2: layer_from_settings(settings.layers.l2, safe, false),
            l3: layer_from_settings(settings.layers.l3, safe, false),
        };
        let bus = EventBus::new();
        let ctx = HostCtx(Arc::new(Inner {
            paths: opts.paths.clone(),
            uid: opts.uid,
            clock: opts.clock,
            state,
            load_outcome,
            clients: ClientHub::new(bus.clone()),
            bus,
            layers: watch::channel(health).0,
            safe_mode: opts.safe_mode,
            gamescope_env_file: opts.gamescope_env_file,
            gamescope_env: RwLock::new(Vec::new()),
            host_ui: Mutex::new(BTreeSet::new()),
            tripped: Mutex::new(BTreeSet::new()),
            services: OnceLock::new(),
            shutdown: watch::channel(None).0,
        }));
        ctx.reload_gamescope_env();
        Ok(ctx)
    }

    /// Paths (§2).
    pub fn paths(&self) -> &Paths {
        &self.0.paths
    }

    /// hostd's uid.
    pub fn uid(&self) -> u32 {
        self.0.uid
    }

    /// The wall clock.
    pub fn clock(&self) -> &dyn Clock {
        &*self.0.clock
    }

    /// Unix time in ms from the wall clock.
    pub fn now_ms(&self) -> u64 {
        self.0.clock.now_ms()
    }

    /// The `state.json` store.
    pub fn state(&self) -> &StateStore {
        &self.0.state
    }

    /// How `state.json` was loaded at start (health shows a corrupt file).
    pub fn state_load_outcome(&self) -> &LoadOutcome {
        &self.0.load_outcome
    }

    /// The event bus.
    pub fn bus(&self) -> &EventBus {
        &self.0.bus
    }

    /// Publish an event.
    pub fn emit(&self, e: Event) {
        self.0.bus.emit(e);
    }

    /// `source` now shows (or no longer shows) host UI over the game. The context keeps one
    /// flag per [`HostUiSource`] and emits [`Event::HostUiShown`] only when the aggregate (any
    /// source showing) changes, under the lock, so the events of concurrent producers arrive in
    /// the order of the aggregate's changes.
    pub fn set_host_ui(&self, source: HostUiSource, shown: bool) {
        let mut set = self.0.host_ui.lock().unwrap_or_else(|p| p.into_inner());
        let before = !set.is_empty();
        if shown {
            set.insert(source);
        } else {
            set.remove(&source);
        }
        let after = !set.is_empty();
        if before != after {
            self.0.bus.emit(Event::HostUiShown { shown: after });
        }
    }

    /// Does any [`HostUiSource`] show host UI now?
    pub fn host_ui_shown(&self) -> bool {
        !self.0.host_ui.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
    }

    /// Subscribe to the bus.
    pub fn subscribe(&self, name: &'static str) -> Subscription {
        self.0.bus.subscribe(name)
    }

    /// The connection registry.
    pub fn clients(&self) -> &ClientHub {
        &self.0.clients
    }

    /// The service table. Panics only if called before [`crate::Host::start`] wired it, which
    /// cannot happen from a task or request handler (they start afterwards).
    pub fn svc(&self) -> &Services {
        self.0.services.get().expect("services are wired before any task starts")
    }

    /// Wire the services (once). Returns `false` if they were already set.
    pub fn set_services(&self, s: Services) -> bool {
        self.0.services.set(s).is_ok()
    }

    // --- safe mode and layers --------------------------------------------------------------

    /// Safe mode for this run (§4): no plugins start, L2/L3 count as off, no hardware writes.
    pub fn safe_mode(&self) -> SafeMode {
        self.0.safe_mode
    }

    /// Is `l` switched on (L0/L1 always; L2/L3 by setting, never in safe mode)?
    pub fn layer_switched_on(&self, l: Layer) -> bool {
        match l {
            Layer::L0 | Layer::L1 => true,
            Layer::L2 | Layer::L3 => {
                let s = self.settings();
                !self.0.safe_mode.on() && if l == Layer::L2 { s.layers.l2 } else { s.layers.l3 && s.layers.l2 }
            }
        }
    }

    /// Current per-layer health (`health.layers`).
    pub fn layer_health(&self) -> LayersHealth {
        self.0.layers.borrow().clone()
    }

    /// Watch per-layer health.
    pub fn watch_layers(&self) -> watch::Receiver<LayersHealth> {
        self.0.layers.subscribe()
    }

    /// Set one layer's health (M3 for L2/L3; hardware problems are `health.hardware.warnings`,
    /// not L0's health) and emit [`Event::HealthChanged`] when it changed. While a layer is
    /// switched off its health stays `off`, whatever is reported.
    pub fn set_layer_health(&self, l: Layer, h: LayerHealth) {
        let h = if self.layer_switched_on(l) {
            h
        } else {
            layer_from_settings(false, self.0.safe_mode.on(), self.tripped().contains(&l))
        };
        let changed = self.0.layers.send_if_modified(|all| {
            let slot = match l {
                Layer::L0 => &mut all.l0,
                Layer::L1 => &mut all.l1,
                Layer::L2 => &mut all.l2,
                Layer::L3 => &mut all.l3,
            };
            let changed = *slot != h;
            *slot = h;
            changed
        });
        if changed {
            self.emit(Event::HealthChanged);
        }
    }

    /// The `layers` flags for a plugin that declares `declared` (§5.2 `init`, §5.3
    /// `plugin.info`): declared, switched on and healthy (`ok` or `degraded`).
    pub fn layers_for(&self, declared: LayerSet) -> LayerFlags {
        let h = self.layer_health();
        let usable = |l: Layer, lh: &LayerHealth| {
            declared.contains(l)
                && self.layer_switched_on(l)
                && matches!(lh.state, LayerState::Ok | LayerState::Degraded)
        };
        LayerFlags {
            l0: usable(Layer::L0, &h.l0),
            l1: usable(Layer::L1, &h.l1),
            l2: usable(Layer::L2, &h.l2),
            l3: usable(Layer::L3, &h.l3),
        }
    }

    // --- host settings -------------------------------------------------------------------

    /// A copy of the host settings (§4). Use [`HostCtx::layer_switched_on`] for effective
    /// layer switches (safe mode turns L2/L3 off without changing the stored settings).
    pub fn settings(&self) -> HostSettings {
        self.0.state.read(|d| d.file.settings.clone())
    }

    /// `settings.set {key, value}` after the caller checked access (`api::check_access`):
    /// validate with `HostSettings::set`, persist, then emit one [`Event::SettingChanged`] per
    /// key whose value changed (turning `layers.l2` off also turns `layers.l3` off). Errors:
    /// `EINVAL` for an unknown key, a read-only key or a bad value; `EINTERNAL` if
    /// `state.json` cannot be written (nothing changes).
    pub fn set_setting(&self, key: &str, value: &Value) -> RpcResult<()> {
        let changed = self.0.state.update(|d| {
            let before = d.file.settings.clone();
            d.file.settings.set(key, value).map_err(|e| e.to_rpc())?;
            Ok(HostSettings::KEYS
                .iter()
                .filter(|k| before.get(k) != d.file.settings.get(k))
                .map(|k| (*k).to_owned())
                .collect::<Vec<_>>())
        })?;
        let s = self.settings();
        for key in changed {
            match key.as_str() {
                "layers.l2" => self.force_layer(Layer::L2, s.layers.l2),
                "layers.l3" => self.force_layer(Layer::L3, s.layers.l3),
                _ => {}
            }
            self.emit(Event::SettingChanged { key });
        }
        Ok(())
    }

    /// The crash breaker turns `l` off (§4), and L3 with L2; health says so for each layer it
    /// turned off until that setting is turned on again.
    pub fn breaker_off(&self, l: Layer) -> RpcResult<()> {
        let off: Vec<Layer> =
            [Layer::L2, Layer::L3].into_iter().filter(|&m| m >= l && self.layer_switched_on(m)).collect();
        self.tripped().extend(&off);
        let r = self.set_setting(if l == Layer::L2 { "layers.l2" } else { "layers.l3" }, &Value::Bool(false));
        if r.is_err() {
            self.tripped().retain(|m| !off.contains(m));
        }
        r
    }

    fn tripped(&self) -> std::sync::MutexGuard<'_, BTreeSet<Layer>> {
        self.0.tripped.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn force_layer(&self, l: Layer, on: bool) {
        if on {
            self.tripped().remove(&l);
        }
        let h = layer_from_settings(on, self.0.safe_mode.on(), self.tripped().contains(&l));
        let changed = self.0.layers.send_if_modified(|all| {
            let slot = if l == Layer::L2 { &mut all.l2 } else { &mut all.l3 };
            let changed = *slot != h;
            *slot = h;
            changed
        });
        if changed {
            self.emit(Event::HealthChanged);
        }
    }

    // --- plugin settings -----------------------------------------------------------------

    /// Every manifest setting's current value, defaults filled in (§5.3 `settings.get`,
    /// `plugin.settings.get`). A stored value the current manifest no longer accepts reads as
    /// the default.
    pub fn plugin_settings(&self, m: &Manifest) -> Map<String, Value> {
        let mut out = m.default_settings();
        self.0.state.read(|d| {
            if let Some(saved) = d.file.plugin_settings.get(&m.id) {
                for (k, v) in saved {
                    if let Some(Ok(v)) = m.setting(k).map(|def| def.check_value(v)) {
                        out.insert(k.clone(), v);
                    }
                }
            }
        });
        out
    }

    /// `plugin.settings.set` / `ui.setting`: check `value` against the manifest setting, persist,
    /// emit [`Event::PluginSettingChanged`], and return all settings. Errors: `EINVAL` (unknown
    /// key or wrong value), `EINTERNAL` (write failed).
    pub fn set_plugin_setting(&self, m: &Manifest, key: &str, value: &Value) -> RpcResult<Map<String, Value>> {
        let def = m.setting(key).ok_or_else(|| rpc_err(ErrorCode::Einval, format!("unknown setting `{key}`")))?;
        let v = def.check_value(value).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
        self.0.state.update(|d| {
            d.file.plugin_settings.entry(m.id.clone()).or_default().insert(key.to_owned(), v.clone());
            Ok(())
        })?;
        let settings = self.plugin_settings(m);
        self.emit(Event::PluginSettingChanged {
            plugin: m.id.clone(),
            key: key.to_owned(),
            value: v,
            settings: settings.clone(),
        });
        Ok(settings)
    }

    // --- gamescope environment (§2) --------------------------------------------------------

    /// The `DISPLAY`, `GAMESCOPE_WAYLAND_DISPLAY` and `XAUTHORITY` values from
    /// `%t/gamescope-environment` (empty in Desktop Mode or after CachyOS deleted the file).
    /// Only these reach children that need a display (the overlay); never put them in hostd's
    /// own environment.
    pub fn gamescope_env(&self) -> Vec<(&'static str, String)> {
        self.0.gamescope_env.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The gamescope-environment file this host reads.
    pub fn gamescope_env_file(&self) -> &Path {
        &self.0.gamescope_env_file
    }

    /// Re-read the gamescope environment; `true` (and [`Event::HealthChanged`]) when it changed.
    pub fn reload_gamescope_env(&self) -> bool {
        let parsed = crate::util::fs::read_limited(&self.0.gamescope_env_file, 64 * 1024)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .map(|t| bathys_proto::paths::parse_gamescope_environment(&t))
            .unwrap_or_default();
        let mut cur = self.0.gamescope_env.write().unwrap_or_else(|p| p.into_inner());
        if *cur == parsed {
            return false;
        }
        *cur = parsed;
        drop(cur);
        self.emit(Event::HealthChanged);
        true
    }

    // --- shutdown ----------------------------------------------------------------------------

    /// Ask hostd to stop (the first reason wins).
    pub fn request_shutdown(&self, reason: ShutdownReason) {
        self.0.shutdown.send_if_modified(|r| {
            if r.is_none() {
                *r = Some(reason);
                true
            } else {
                false
            }
        });
    }

    /// The shutdown reason once one was requested.
    pub fn shutdown_reason(&self) -> Option<ShutdownReason> {
        self.0.shutdown.borrow().clone()
    }

    /// Resolves once shutdown is requested. Long-running tasks `select!` on this.
    pub async fn shutdown_requested(&self) -> ShutdownReason {
        let mut rx = self.0.shutdown.subscribe();
        loop {
            if let Some(r) = rx.borrow_and_update().clone() {
                return r;
            }
            if rx.changed().await.is_err() {
                return ShutdownReason::Requested;
            }
        }
    }

    /// hostd's version string.
    pub fn host_version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Received;
    use crate::runs::SafeModeReason;

    pub(crate) fn test_ctx(root: &Path, safe: bool) -> HostCtx {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata(root).unwrap().uid();
        HostCtx::open(CtxOptions {
            paths: Paths::under(root),
            uid,
            clock: Arc::new(FakeClock::new(1_700_000_000_000)),
            safe_mode: SafeMode { reason: safe.then_some(SafeModeReason::Flag) },
            gamescope_env_file: root.join("gamescope-environment"),
        })
        .unwrap()
    }

    #[tokio::test]
    async fn settings_changes_persist_and_emit_per_key() {
        let d = tempfile::tempdir().unwrap();
        let ctx = test_ctx(d.path(), false);
        let mut sub = ctx.subscribe("t");
        ctx.set_setting("layers.l2", &Value::Bool(true)).unwrap();
        ctx.set_setting("layers.l3", &Value::Bool(true)).unwrap();
        let mut keys = Vec::new();
        while let Some(Received::Event(e)) = sub.try_recv() {
            if let Event::SettingChanged { key } = e {
                keys.push(key);
            }
        }
        assert_eq!(keys, ["layers.l2", "layers.l3"]);
        assert!(ctx.layer_switched_on(Layer::L3));
        ctx.set_setting("layers.l2", &Value::Bool(false)).unwrap();
        let mut keys = Vec::new();
        while let Some(Received::Event(e)) = sub.try_recv() {
            if let Event::SettingChanged { key } = e {
                keys.push(key);
            }
        }
        assert_eq!(keys, ["layers.l2", "layers.l3"], "l2 off turns l3 off");
        assert_eq!(ctx.layer_health().l2.state, LayerState::Off);
        assert!(ctx.set_setting("rollout.installSeed", &Value::String("00".into())).is_err());
        assert!(ctx.set_setting("layers.l3", &Value::Bool(true)).is_err(), "l3 needs l2");
        // Persisted.
        let reread = StateStore::load(&ctx.paths().state_file(), 0).unwrap().0;
        assert!(!reread.read(|d| d.file.settings.layers.l2));
    }

    #[tokio::test]
    async fn the_crash_breaker_is_named_only_for_the_layers_it_turned_off() {
        let d = tempfile::tempdir().unwrap();
        let ctx = test_ctx(d.path(), false);
        let on = |key| ctx.set_setting(key, &Value::Bool(true)).unwrap();
        let reasons = || {
            let h = ctx.layer_health();
            [h.l2.reason.unwrap_or_default(), h.l3.reason.unwrap_or_default()]
        };
        on("layers.l2");
        // L3 was already off: the breaker's first trip turns nothing off.
        ctx.breaker_off(Layer::L3).unwrap();
        ctx.set_layer_health(Layer::L3, LayerHealth { state: LayerState::Ok, reason: None });
        assert_eq!(ctx.layer_health().l3.reason.as_deref(), Some("turned off in settings"));
        // Turning L2 off turns L3 off with it.
        on("layers.l3");
        ctx.breaker_off(Layer::L2).unwrap();
        assert!(reasons().iter().all(|r| r.starts_with("turned off by the crash breaker")), "{:?}", reasons());
        // A trip whose setting cannot be written marks nothing: the next off is the user's.
        on("layers.l2");
        on("layers.l3");
        let file = ctx.paths().state_file();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(ctx.breaker_off(Layer::L2).is_err());
        std::fs::remove_dir(&file).unwrap();
        ctx.set_setting("layers.l2", &Value::Bool(false)).unwrap();
        assert_eq!(reasons(), ["turned off in settings"; 2]);
    }

    #[tokio::test]
    async fn safe_mode_keeps_l2_off() {
        let d = tempfile::tempdir().unwrap();
        let ctx = test_ctx(d.path(), true);
        ctx.set_setting("layers.l2", &Value::Bool(true)).unwrap();
        assert!(!ctx.layer_switched_on(Layer::L2));
        ctx.set_layer_health(Layer::L2, LayerHealth { state: LayerState::Ok, reason: None });
        assert_eq!(ctx.layer_health().l2.state, LayerState::Off);
        assert!(!ctx.layers_for(LayerSet::of(&[Layer::L1, Layer::L2])).l2);
    }

    #[tokio::test]
    async fn layers_for_needs_declared_on_and_healthy() {
        let d = tempfile::tempdir().unwrap();
        let ctx = test_ctx(d.path(), false);
        let declared = LayerSet::of(&[Layer::L1, Layer::L2]);
        assert_eq!(ctx.layers_for(declared), LayerFlags { l0: false, l1: true, l2: false, l3: false });
        ctx.set_setting("layers.l2", &Value::Bool(true)).unwrap();
        assert!(!ctx.layers_for(declared).l2, "on but not yet healthy");
        ctx.set_layer_health(Layer::L2, LayerHealth { state: LayerState::Degraded, reason: Some("x".into()) });
        assert!(ctx.layers_for(declared).l2);
    }

    #[tokio::test]
    async fn plugin_settings_defaults_and_validation() {
        let d = tempfile::tempdir().unwrap();
        let ctx = test_ctx(d.path(), false);
        let m = Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.ctx.s","name":"S","version":"1.0.0","description":"d","api":"^1.1",
                "settings":[{"key":"on","type":"toggle","label":"On","default":false},
                            {"key":"n","type":"slider","label":"N","min":0,"max":10,"step":1,"default":3}]}"#,
        )
        .unwrap();
        assert_eq!(ctx.plugin_settings(&m)["n"], serde_json::json!(3));
        let mut sub = ctx.subscribe("t");
        let all = ctx.set_plugin_setting(&m, "on", &Value::Bool(true)).unwrap();
        assert_eq!(all["on"], Value::Bool(true));
        assert!(matches!(sub.try_recv(), Some(Received::Event(Event::PluginSettingChanged { .. }))));
        assert_eq!(ctx.set_plugin_setting(&m, "n", &serde_json::json!(11)).unwrap_err().code, ErrorCode::Einval);
        assert_eq!(ctx.set_plugin_setting(&m, "zz", &Value::Bool(true)).unwrap_err().code, ErrorCode::Einval);
        assert_eq!(ctx.plugin_settings(&m)["on"], Value::Bool(true));
    }

    #[tokio::test]
    async fn gamescope_env_reload_takes_only_three_keys() {
        let d = tempfile::tempdir().unwrap();
        let ctx = test_ctx(d.path(), false);
        assert!(ctx.gamescope_env().is_empty());
        std::fs::write(d.path().join("gamescope-environment"), "DISPLAY=:1\nLD_PRELOAD=/evil.so\nXAUTHORITY=/x\n")
            .unwrap();
        assert!(ctx.reload_gamescope_env());
        assert_eq!(ctx.gamescope_env(), vec![("DISPLAY", ":1".to_owned()), ("XAUTHORITY", "/x".to_owned())]);
        assert!(!ctx.reload_gamescope_env());
    }

    #[tokio::test]
    async fn host_ui_is_the_aggregate_of_its_sources() {
        let d = tempfile::tempdir().unwrap();
        let ctx = test_ctx(d.path(), false);
        let mut sub = ctx.subscribe("t");
        let mut shown = Vec::new();
        let mut drain = |sub: &mut Subscription| {
            while let Some(Received::Event(e)) = sub.try_recv() {
                if let Event::HostUiShown { shown: s } = e {
                    shown.push(s);
                }
            }
        };
        ctx.set_host_ui(HostUiSource::Dialog, true);
        ctx.set_host_ui(HostUiSource::Consent, true);
        // A repeat and one source going away while another still shows: no event.
        ctx.set_host_ui(HostUiSource::Consent, true);
        ctx.set_host_ui(HostUiSource::Dialog, false);
        assert!(ctx.host_ui_shown());
        drain(&mut sub);
        ctx.set_host_ui(HostUiSource::Consent, false);
        ctx.set_host_ui(HostUiSource::Overlay, false);
        drain(&mut sub);
        assert!(!ctx.host_ui_shown());
        assert_eq!(shown, vec![true, false]);
    }

    #[tokio::test]
    async fn shutdown_first_reason_wins() {
        let d = tempfile::tempdir().unwrap();
        let ctx = test_ctx(d.path(), false);
        ctx.request_shutdown(ShutdownReason::Restart);
        ctx.request_shutdown(ShutdownReason::Requested);
        assert_eq!(ctx.shutdown_requested().await, ShutdownReason::Restart);
    }
}
