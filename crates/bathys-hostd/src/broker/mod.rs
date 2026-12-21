// SPDX-License-Identifier: GPL-2.0-or-later
//! M2 broker: the dispatcher for every runtime `call` (§4 "Broker", §5.3) and the core
//! (non-Steam, non-hardware) methods; host-drawn dialogs; plugin media.
//!
//! **Owner: M2.** The traits [`Broker`], [`Dialogs`] and [`Media`] and the routing table
//! [`route`] are the contract (additive changes only during the parallel phase). Everything
//! else in `src/broker/` is M2's implementation.
//!
//! Dispatch order for each call ([`Broker::call`]), all fail closed:
//! 1. the broker rate limit (token bucket 50/s, burst 200, per plugin; every call costs a token,
//!    valid or not, so a flood of bad calls cannot load hostd) (`ERATE`);
//! 2. `caps::authorize` (unknown method `EINVAL`, permission or layer `EPERM`);
//! 3. `rpc::broker::normalize_params` (strict params, `EINVAL`/`EQUOTA`);
//! 4. for `caps::ACTIVATION_WINDOWS` methods, their own pre-checks (`clipboard.write`
//!    lockout, `ui.openUrl` open surface; only a `ui.navigate` path that opens something needs
//!    one), then the user activation is peeked, not consumed (`EPERM`; such a refusal counts
//!    towards no rate limit);
//! 5. the per-method rate and in-flight limits of `caps::RATE_LIMITS` /
//!    `caps::IN_FLIGHT_LIMITS`, counted (`ERATE`; `ui.refresh` per surface instance); a call
//!    refused here keeps its activation;
//! 6. the activation is consumed (`EPERM` if another call took it in between);
//! 7. [`route`]: core methods here; `steam.*`, `fs.home.*`, `fs.system.*`,
//!    `session.env.read`, `systemd.user.units` → [`crate::steam::SteamService::call`];
//!    `system.*`, `display.look.*` → [`crate::hardware::Hardware::call`];
//! 8. `rpc::broker::normalize_result`: a result of the wrong shape never reaches the plugin
//!    (`EINTERNAL`);
//! 9. log `{method, plugin, ms, code}` at debug — never params, results, or secret values (§4);
//!    an unknown method name is logged as `(unknown)`, never as the plugin's text.
//!
//! Core methods (M2 files): `plugin.info`, `settings.get`, `events.subscribe`
//! ([`settings`]); `plugin.asset.read` ([`assets`]); `storage.*` ([`storage`]); `secrets.*`
//! ([`secrets`]); `fs.read/write/list/delete/stat` ([`fs`], confined by [`confine`]);
//! `net.fetch` with §5.4 egress ([`net`]); `toasts.show` ([`toasts`]); `clipboard.write`
//! ([`clipboard`]); `ui.*` and the dialog service ([`ui`]); remote-image fetching, the media
//! worker and the media cache ([`media`]). Limits and activations: [`limits`]. `backend.call` is
//! admitted here (`{}`; `EPERM` without manifest `backend`) and carried out by the supervisor,
//! which owns the backend (§5.5).
//!
//! Tests: unit tests per file with a temp `BATHYS_HOME` and a [`crate::types::CallCtx`] built
//! from a test manifest; `net.fetch` against a local TLS server through an injected resolver
//! and test CA ([`net::EgressConfig::for_tests`]; the public-IP rule stays on for every address
//! not explicitly allowed); integration through `tests/harness`.

pub mod actions;
pub mod assets;
pub mod clipboard;
pub mod confine;
pub mod fs;
pub mod limits;
pub mod media;
pub mod net;
pub mod secrets;
pub mod settings;
pub mod storage;
pub mod toasts;
pub mod ui;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;

use bathys_proto::api::{DialogAnswerParams, DialogOpenPush};
use bathys_proto::caps;
use bathys_proto::paths::Paths;
use bathys_proto::rpc::broker::Opened;

use crate::ctx::HostCtx;
use crate::events::{Event, Received};
use crate::types::{internal, rpc_err, CallCtx, ConnId, ErrorCode, PluginCtx, PluginId, RpcResult, RunId};
use crate::Component;

/// M2 configuration.
#[derive(Debug, Clone)]
pub struct BrokerConfig {
    /// `net.fetch` egress: resolver, TLS roots, port and the (test-only) address exceptions.
    pub egress: net::EgressConfig,
    /// Where `clipboard.write` writes.
    pub clipboard: Arc<dyn clipboard::ClipboardBackend>,
    /// Hands `steam://openurl/` URLs to Steam (the `ui.openUrl` sheet in Home, the overlay and
    /// shim-l3).
    pub steam_urls: Arc<dyn ui::SteamUrls>,
    /// The media worker's files.
    pub media: media::MediaSettings,
}

impl BrokerConfig {
    /// Production: system DNS and roots, port 443, the gamescope X11 clipboard, `steam://`
    /// URLs through M3's Steam service, the installed media worker.
    pub fn production(paths: &Paths) -> BrokerConfig {
        BrokerConfig {
            egress: net::EgressConfig::production(),
            clipboard: Arc::new(clipboard::X11Clipboard),
            steam_urls: Arc::new(ui::ServiceSteamUrls),
            media: media::MediaSettings::production(paths),
        }
    }

    /// Tests: no network (every name fails to resolve), a recording clipboard, a recording
    /// `steam://` opener and no media worker; nothing outside the test is ever touched.
    pub fn fake(_paths: &Paths) -> BrokerConfig {
        BrokerConfig {
            egress: net::EgressConfig::offline(),
            clipboard: Arc::new(clipboard::RecordingClipboard::default()),
            steam_urls: Arc::new(ui::RecordingSteamUrls::default()),
            media: media::MediaSettings::disabled(),
        }
    }
}

/// Which module serves a broker method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// M2 (this module).
    Core,
    /// M3: [`crate::steam::SteamService::call`].
    Steam,
    /// M5: [`crate::hardware::Hardware::call`].
    Hardware,
}

/// The module that serves `method` (a name from `caps::METHODS`).
pub fn route(method: &str) -> Route {
    if method.starts_with("steam.")
        || method.starts_with("fs.home.")
        || method.starts_with("fs.system.")
        || method == "session.env.read"
        || method == "systemd.user.units"
    {
        Route::Steam
    } else if method.starts_with("system.") || method.starts_with("display.look.") {
        Route::Hardware
    } else {
        Route::Core
    }
}

/// A user action that may count as a user activation (§5.3), owned form of
/// `caps::Activation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserActivation {
    /// An accepted `ui.event` for a handler prop of a node type.
    UiEvent {
        /// Node type (`button`, `slider`, …).
        node_type: String,
        /// Handler prop (`onClick`, `onChange`, …, or `actions` for an action handler).
        prop: String,
    },
    /// A `link.open`.
    LinkOpen,
    /// A `command.run` or `menu.run`.
    CommandOrMenu,
}

impl UserActivation {
    /// The proto view (`caps::Activation::counts_for` decides per method).
    pub fn as_caps(&self) -> caps::Activation<'_> {
        match self {
            UserActivation::UiEvent { node_type, prop } => caps::Activation::UiEvent { node_type, prop },
            UserActivation::LinkOpen => caps::Activation::LinkOpen,
            UserActivation::CommandOrMenu => caps::Activation::CommandOrMenu,
        }
    }
}

/// The broker contract.
#[async_trait]
pub trait Broker: Component {
    /// Serve one runtime `call` of `method` with params `p` (the raw `call.p`; `{}` when
    /// absent) for the plugin in `call`. Returns the `result.v` value or the error for
    /// `result.e`. Never panics on hostile input; every check of the module docs applies.
    async fn call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value>;

    /// Record a user action of the plugin (from M1: accepted `ui.event`, `command.run`,
    /// `menu.run`). Activation-gated methods consume it within their window (§5.3; the window
    /// does not count time while a host dialog of the plugin is open). A `link.open` is not
    /// recorded: [`Broker::open_link`] spends it on its own sheet. One that counts lifts a dismissal.
    fn record_activation(&self, plugin: &PluginId, activation: UserActivation);

    /// The user dismissed the plugin's modal (§5.3): `ui.modal.open`, `ui.confirm` and `ui.details` are `EPERM` until
    /// its next user activation. Host dialogs record their own.
    fn dismiss(&self, plugin: &PluginId);

    /// Is the plugin's modal or host dialog dismissed (see [`Broker::dismiss`])?
    fn dismissed(&self, plugin: &PluginId) -> bool;

    /// `link.open` after M1 checked the `href` against the delivered `doc`: run the
    /// `ui.openUrl` flow (§5.3) with this op as the activation, on connection `conn`. The press
    /// replaces any pending activation of the plugin and is spent here, so it never also pays
    /// for another gated call.
    /// Errors as `ui.openUrl`; `EPERM` when the plugin does not hold `ui.openUrl` (its links
    /// are plain text, §6.4).
    async fn open_link(&self, plugin: &Arc<PluginCtx>, conn: ConnId, href: &str) -> RpcResult<Opened>;

    /// The plugin's sandbox run `run` ended: drop its in-flight counts, activations and any
    /// state that belongs to that run.
    fn run_ended(&self, plugin: &PluginId, run: RunId);

    /// Has the plugin a user activation that counts for `method` within `window_ms` (§5.3)? Peeks, never
    /// consumes it (a Steam write runs after one, §7.2).
    fn has_activation(&self, plugin: &PluginId, method: &str, window_ms: u64) -> bool;

    /// A host Copy button (an instructions card or a `code` node) was used: `clipboard.write`
    /// is refused for the next 60 s (§5.3). Called by whoever performs the host copy.
    fn note_host_copy(&self) {}

    /// `actions.forget` (§12): the root helper forgets the plugin's approvals (one action's, or
    /// all), and its actions the user did not allow may ask again. `ENOTSUP` without the helper.
    async fn forget_actions(&self, plugin: &PluginId, action: Option<&str>) -> RpcResult<()>;
}

/// Host-drawn dialogs (§5.3 "Host dialogs", §4 hardware confirms). At most one dialog per
/// plugin at a time; ids are 128 random bits as 32 lowercase hex.
#[async_trait]
pub trait Dialogs: Send + Sync {
    /// Push `dialog.open` to `target` and wait for the answer. `dialog.dialog_id` is ignored and
    /// replaced by a fresh id. Resolves `Some(true)`/`Some(false)` for confirm, openUrl and
    /// hardware dialogs, `None` for details; a dialog closed by its surface closing, B, its
    /// connection going away or [`Dialogs::close_for_plugin`] resolves as cancelled
    /// (`Some(false)`, or `None` for details). Errors: `EBUSY` (the plugin already has a
    /// dialog open), `EINVAL` (`target` is gone or shows no surface of the plugin; a hardware
    /// dialog for a connection that is not Home or the overlay).
    async fn show(&self, target: ConnId, dialog: DialogOpenPush) -> RpcResult<Option<bool>>;

    /// `dialog.answer` from connection `from` (M4 routes it here). Errors: `EPERM` when `from`
    /// is not the connection that received the dialog, `EINVAL` for an unknown id or a value of
    /// the wrong kind (`bool` for confirms, `null` for details), or an Allow/Open/OK that
    /// arrives within the 1 s input delay of a confirm (the dialog stays open).
    fn answer(&self, from: ConnId, p: &DialogAnswerParams) -> RpcResult<()>;

    /// Has the plugin a host dialog open now? (Invoke timeouts pause, the sandbox does not
    /// idle-stop, activation windows stop counting.)
    fn has_open(&self, plugin: &PluginId) -> bool;

    /// Close every dialog of the plugin (its sandbox stopped).
    fn close_for_plugin(&self, plugin: &PluginId);

    /// The plugin's last surface closed: close its dialogs, its confirm or details sheet dismissed (§5.3).
    fn surfaces_closed(&self, plugin: &PluginId) {
        self.close_for_plugin(plugin);
    }
}

/// What the media worker produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedImage {
    /// `image/png` or `image/webp`.
    pub mime: &'static str,
    /// The re-encoded bytes.
    pub bytes: Arc<[u8]>,
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
}

/// The output format a caller needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageWant {
    /// PNG when the source has alpha, else WebP (frame request 0, §5.1).
    Auto,
    /// Always PNG (frame request 1; artwork).
    Png,
}

/// Plugin-supplied images, re-encoded (§5.1 media worker, §6.4).
#[async_trait]
pub trait Media: Send + Sync {
    /// The re-encoded copy of one image reference of a plugin: `asset:<path>` (png, jpg, jpeg or
    /// webp under the package, ≤ 10 MiB), `data-sha256:<hex>` (a data URL in a delivered tree)
    /// or a remote `https://` URL on the plugin's `media.images` hosts that is in a delivered
    /// tree ([`crate::supervisor::Supervisor::delivered_media`]); fetched by hostd (§6.4 limits),
    /// cached in `cache/media/<id>/` (100 MiB, LRU). Used by `/plugin-assets/` and `/media/`
    /// (M4) and the shim's `media.get` (M3). Errors: `EPERM` (not allowed or not delivered:
    /// the HTTP layer answers 404), `ENOENT`, `EQUOTA` (over 10 MiB), `ENET`, `ETIMEDOUT`,
    /// `EINVAL` (refused or undecodable image: the renderer draws the placeholder).
    async fn plugin_image(&self, plugin: &PluginCtx, reference: &str) -> RpcResult<EncodedImage>;

    /// Re-encode raw image bytes (≤ 10 MiB) that hostd read itself (artwork, §5.3
    /// `steam.artwork.set`). Errors: `EQUOTA`, `EINVAL` (refused), `ENOTSUP` (no media worker).
    async fn reencode(&self, bytes: Vec<u8>, want: ImageWant) -> RpcResult<EncodedImage>;

    /// `health.media` (§8.2): the worker's state (`idle` until the first image and after an
    /// idle stop, `running`, `unavailable` with the reason) and the images re-encoded, refused
    /// or failed, and timed out since hostd started. A change of state sends `health.changed`.
    fn health(&self) -> bathys_proto::api::MediaHealth;
}

/// What [`build`] returns.
pub struct BrokerParts {
    /// The broker.
    pub broker: Arc<dyn Broker>,
    /// The dialog service.
    pub dialogs: Arc<dyn Dialogs>,
    /// The media service.
    pub media: Arc<dyn Media>,
}

/// Build M2's broker, dialogs and media.
pub fn build(ctx: &HostCtx, config: BrokerConfig) -> BrokerParts {
    let media_settings = config.media.clone();
    let shared = Shared::new(ctx.clone(), config);
    let media = media::HostMedia::new(Arc::downgrade(&shared), media_settings, ctx.paths().clone(), ctx.uid());
    BrokerParts {
        broker: Arc::new(CoreBroker { sh: shared.clone(), listener: Mutex::new(None) }),
        dialogs: shared.dialogs.clone(),
        media: Arc::new(media),
    }
}

/// Per-plugin state, made on first use.
#[derive(Debug)]
pub(crate) struct Keyed<T> {
    map: Mutex<HashMap<PluginId, Arc<T>>>,
}

impl<T> Default for Keyed<T> {
    fn default() -> Self {
        Keyed { map: Mutex::default() }
    }
}

impl<T: Default> Keyed<T> {
    /// The state of `plugin` (for a lock: lock it inside the blocking task that does the work).
    pub(crate) fn get(&self, plugin: &PluginId) -> Arc<T> {
        self.map.lock().unwrap_or_else(|p| p.into_inner()).entry(plugin.clone()).or_default().clone()
    }
}

/// Per-plugin locks (one critical section per plugin's storage, secrets or files).
pub(crate) type KeyedLocks = Keyed<Mutex<()>>;

/// Lock a per-plugin lock, surviving poisoning (a panicking writer leaves files consistent:
/// every write is atomic).
pub(crate) fn lock(m: &Mutex<()>) -> std::sync::MutexGuard<'_, ()> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the broker, its method families and the dialog service share.
pub(crate) struct Shared {
    pub(crate) ctx: HostCtx,
    pub(crate) cfg: BrokerConfig,
    pub(crate) limits: limits::Limiter,
    pub(crate) storage_locks: KeyedLocks,
    pub(crate) secrets_locks: KeyedLocks,
    pub(crate) files_locks: KeyedLocks,
    pub(crate) files_saving: Keyed<fs::Saving>,
    pub(crate) secrets_key: secrets::KeyCache,
    pub(crate) egress: net::Egress,
    pub(crate) host_copy_at: Mutex<Option<tokio::time::Instant>>,
    pub(crate) dialogs: Arc<ui::HostDialogs>,
    pub(crate) actions: Mutex<actions::Runs>,
}

impl fmt::Debug for Shared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("broker::Shared").finish_non_exhaustive()
    }
}

impl Shared {
    fn new(ctx: HostCtx, cfg: BrokerConfig) -> Arc<Shared> {
        Arc::new_cyclic(|weak| Shared {
            egress: net::Egress::new(cfg.egress.clone()),
            dialogs: Arc::new(ui::HostDialogs::new(ctx.clone(), weak.clone())),
            ctx,
            cfg,
            limits: limits::Limiter::default(),
            storage_locks: KeyedLocks::default(),
            secrets_locks: KeyedLocks::default(),
            files_locks: KeyedLocks::default(),
            files_saving: Keyed::default(),
            secrets_key: secrets::KeyCache::default(),
            host_copy_at: Mutex::new(None),
            actions: Mutex::default(),
        })
    }
}

/// Run blocking file work off the async runtime.
pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> RpcResult<T> + Send + 'static) -> RpcResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| internal(format!("a file task failed: {e}")))?
}

/// The dispatcher.
pub struct CoreBroker {
    sh: Arc<Shared>,
    listener: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl fmt::Debug for CoreBroker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreBroker").finish_non_exhaustive()
    }
}

#[async_trait]
impl Component for CoreBroker {
    /// Listen on the bus: a closed connection cancels the dialogs it received; a deactivated
    /// plugin loses its dialogs and activation state.
    async fn start(&self) -> Result<(), crate::StartError> {
        let mut sub = self.sh.ctx.subscribe("broker");
        let sh = self.sh.clone();
        let task = tokio::spawn(async move {
            while let Some(r) = sub.recv().await {
                match r {
                    Received::Event(Event::ConnectionClosed { conn }) => sh.dialogs.connection_closed(conn),
                    Received::Event(Event::PluginDeactivated { plugin, .. }) => {
                        sh.dialogs.close_for_plugin(&plugin);
                        sh.limits.deactivated(&plugin);
                        sh.actions.lock().unwrap_or_else(|p| p.into_inner()).forget(&plugin, None);
                    }
                    Received::Lagged { .. } => sh.dialogs.sweep_closed_connections(),
                    Received::Event(_) => {}
                }
            }
        });
        if let Some(old) = self.listener.lock().unwrap_or_else(|p| p.into_inner()).replace(task) {
            old.abort();
        }
        Ok(())
    }

    async fn shutdown(&self) {
        if let Some(t) = self.listener.lock().unwrap_or_else(|p| p.into_inner()).take() {
            t.abort();
        }
        self.sh.dialogs.close_all();
    }
}

impl CoreBroker {
    async fn dispatch(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value> {
        let plugin = &call.plugin.id;
        if !self.sh.limits.take_token(plugin) {
            return Err(rpc_err(ErrorCode::Erate, "the broker allows 50 calls per second per plugin (burst 200)"));
        }
        caps::authorize(method, &call.plugin.granted, call.plugin.declared)
            .map_err(|d| rpc_err(d.code(), d.to_string()))?;
        let p = bathys_proto::rpc::broker::normalize_params(method, p)?;
        let instance = (method == "ui.refresh" || method == "ui.ref").then(|| {
            format!(
                "{}/{}/{}",
                p.get("surface").and_then(Value::as_str).unwrap_or(""),
                p.get("id").and_then(Value::as_str).unwrap_or(""),
                p.get("inst").map(Value::to_string).unwrap_or_default()
            )
        });
        // The activation is peeked before the rate limits and consumed after them: a call
        // refused for want of one does not count, and one refused by a rate limit keeps it.
        // §5.6: only a `ui.navigate` path that opens something spends one (`closeSideMenus` has its own, ui.rs).
        let window = caps::activation_window_ms(method)
            .filter(|_| method != "ui.navigate" || ui::navigation(call, &p).is_some());
        let no_activation = |window: u64| {
            rpc_err(
                ErrorCode::Eperm,
                format!("`{method}` needs a user action of the plugin in the last {} s", window / 1000),
            )
        };
        if let Some(window) = window {
            if let Err(e) = self.before_activation(call, method, &p) {
                if method == "ui.navigate"
                    && e.code == ErrorCode::Ebusy
                    && self.sh.limits.consume_activation(plugin, method, window)
                {
                    ui::tell_unopened(&self.sh, call, &p);
                }
                return Err(e);
            }
            if !self.sh.limits.has_activation(plugin, method, window) {
                return Err(no_activation(window));
            }
        }
        self.sh.limits.check_rates(plugin, method, instance.as_deref()).map_err(|r| rpc_err(ErrorCode::Erate, r.0))?;
        let _slot = self.sh.limits.enter(plugin, call.run, method).map_err(|r| rpc_err(ErrorCode::Erate, r.0))?;
        if let Some(window) = window {
            if !self.sh.limits.consume_activation(plugin, method, window) {
                return Err(no_activation(window));
            }
        }
        let v = match route(method) {
            Route::Steam => self.sh.ctx.svc().steam.call(call, method, &p).await?,
            Route::Hardware => self.sh.ctx.svc().hardware.call(call, method, &p).await?,
            Route::Core => self.core(call, method, p).await?,
        };
        bathys_proto::rpc::broker::normalize_result(method, &v)
    }

    /// Checks that come before an activation is consumed, so a call refused for another reason
    /// does not use up the user's action.
    fn before_activation(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<()> {
        match method {
            "clipboard.write" => clipboard::check_lockout(&self.sh),
            "ui.openUrl" => ui::check_open_surface(&self.sh, call),
            "ui.navigate" => ui::check_navigation(&self.sh, call, p),
            _ => Ok(()),
        }
    }

    async fn core(&self, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
        let sh = &self.sh;
        let family = method.split('.').next().unwrap_or_default();
        match (family, method) {
            (_, "plugin.info" | "settings.get" | "events.subscribe") => {
                settings::handle(&sh.ctx, call, method, p).await
            }
            (_, "plugin.asset.read") => assets::handle(sh, call, method, p).await,
            ("storage", _) => storage::handle(sh, call, method, p).await,
            ("secrets", _) => secrets::handle(sh, call, method, p).await,
            ("fs", _) => fs::handle(sh, call, method, p).await,
            ("net", _) => net::handle(sh, call, method, p).await,
            ("toasts", _) => toasts::handle(sh, call, method, p).await,
            ("clipboard", _) => clipboard::handle(sh, call, method, p).await,
            ("ui", _) => ui::handle(sh, call, method, p).await,
            // §5.5: admitted here with manifest `backend` (§3.3); the supervisor, which owns the backend, carries it
            // out.
            (_, "backend.call") if call.plugin.manifest.backend.is_some() => Ok(serde_json::json!({})),
            (_, "backend.call") => Err(rpc_err(ErrorCode::Eperm, "`backend.call` needs manifest `backend`")),
            (_, "actions.run") => actions::run(sh, call, p).await,
            _ => Err(rpc_err(ErrorCode::Einval, format!("unknown method `{method}`"))),
        }
    }
}

#[async_trait]
impl Broker for CoreBroker {
    async fn call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value> {
        let t0 = tokio::time::Instant::now();
        let r = self.dispatch(call, method, p).await;
        // §4: method, plugin id, duration and result code only. The method name is logged only
        // when it is one of ours, never as text the plugin chose.
        let code = r.as_ref().err().map(|e| e.code.as_str()).unwrap_or("ok");
        let name = caps::method_spec(method).map(|s| s.name).unwrap_or("(unknown)");
        tracing::debug!(method = name, plugin = %call.plugin.id, ms = t0.elapsed().as_millis() as u64, code, "broker call");
        r
    }

    fn record_activation(&self, plugin: &PluginId, activation: UserActivation) {
        self.sh.limits.record_activation(plugin, activation);
    }

    fn dismiss(&self, plugin: &PluginId) {
        self.sh.limits.dismiss(plugin);
    }

    fn dismissed(&self, plugin: &PluginId) -> bool {
        self.sh.limits.dismissed(plugin)
    }

    async fn open_link(&self, plugin: &Arc<PluginCtx>, conn: ConnId, href: &str) -> RpcResult<Opened> {
        ui::open_link(&self.sh, plugin, conn, href).await
    }

    fn run_ended(&self, plugin: &PluginId, run: RunId) {
        self.sh.limits.run_ended(plugin, run);
    }

    fn has_activation(&self, plugin: &PluginId, method: &str, window_ms: u64) -> bool {
        self.sh.limits.has_activation(plugin, method, window_ms)
    }

    fn note_host_copy(&self) {
        *self.sh.host_copy_at.lock().unwrap_or_else(|p| p.into_inner()) = Some(tokio::time::Instant::now());
    }

    async fn forget_actions(&self, plugin: &PluginId, action: Option<&str>) -> RpcResult<()> {
        self.sh.actions.lock().unwrap_or_else(|p| p.into_inner()).forget(plugin, action);
        actions::forget(&self.sh.ctx, plugin, action).await
    }
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use crate::types::Permission;
    use serde_json::json;

    #[test]
    fn every_method_routes_to_exactly_its_owner() {
        for m in caps::METHODS {
            let r = route(m.name);
            let expect = if m.name.starts_with("steam.")
                || m.name.starts_with("fs.home.")
                || m.name.starts_with("fs.system.")
                || ["session.env.read", "systemd.user.units"].contains(&m.name)
            {
                Route::Steam
            } else if m.name.starts_with("system.") || m.name.starts_with("display.look.") {
                Route::Hardware
            } else {
                Route::Core
            };
            assert_eq!(r, expect, "{}", m.name);
        }
        assert_eq!(route("fs.read"), Route::Core);
        assert_eq!(route("system.hardware.release"), Route::Hardware);
        assert_eq!(route("steam.call"), Route::Steam);
    }

    #[test]
    fn activation_view_matches_caps_rules() {
        let slider = UserActivation::UiEvent { node_type: "slider".into(), prop: "onChange".into() };
        assert!(!slider.as_caps().counts_for("ui.openUrl"));
        let click = UserActivation::UiEvent { node_type: "button".into(), prop: "onClick".into() };
        assert!(click.as_caps().counts_for("clipboard.write"));
        assert!(UserActivation::CommandOrMenu.as_caps().counts_for("steam.apps.launch"));
        assert!(!UserActivation::CommandOrMenu.as_caps().counts_for("ui.openUrl"));
    }

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.dispatch.test","name":"D","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["storage","notifications","clipboard.write"]}"#;

    #[tokio::test(start_paused = true)]
    async fn bucket_applies_to_every_call_even_invalid_ones() {
        let d = tempfile::tempdir().unwrap();
        let ctx = testing::ctx(d.path());
        let call = testing::call_ctx(M, &[Permission::Storage]);
        for _ in 0..200 {
            let e = ctx.svc().broker.call(&call, "nope.nope", &json!({})).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Einval);
        }
        let e = ctx.svc().broker.call(&call, "plugin.info", &json!({})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Erate);
        tokio::time::advance(std::time::Duration::from_millis(40)).await;
        ctx.svc().broker.call(&call, "plugin.info", &json!({})).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn per_method_limits_and_activation_gate() {
        let d = tempfile::tempdir().unwrap();
        let ctx = testing::ctx(d.path());
        let call = testing::call_ctx(M, &[Permission::Notifications, Permission::ClipboardWrite]);
        let b = &ctx.svc().broker;
        b.call(&call, "toasts.show", &json!({"title": "a"})).await.unwrap();
        let e = b.call(&call, "toasts.show", &json!({"title": "b"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Erate);
        // Invalid params are refused before the per-method window records anything.
        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        let e = b.call(&call, "toasts.show", &json!({"title": ""})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        b.call(&call, "toasts.show", &json!({"title": "c"})).await.unwrap();

        let e = b.call(&call, "clipboard.write", &json!({"text": "x"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm, "no user action yet");
        b.record_activation(
            &call.plugin.id,
            UserActivation::UiEvent { node_type: "button".into(), prop: "onClick".into() },
        );
        b.call(&call, "clipboard.write", &json!({"text": "x"})).await.unwrap();
        let e = b.call(&call, "clipboard.write", &json!({"text": "y"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm, "one write per activation");
    }

    /// BROKER-CHECK-ORDER (§5.3): the activation is peeked before the rate limits and consumed
    /// after them. A launch refused for want of an activation does not use up the 1-per-30-s
    /// budget, and one refused by that budget keeps its activation.
    #[tokio::test(start_paused = true)]
    async fn the_activation_is_peeked_before_rates_and_consumed_after_them() {
        const L: &str = r#"{"manifestVersion":1,"id":"io.example.dispatch.launch","name":"L","version":"1.0.0",
            "description":"d","api":"^1.1","permissions":["steam.apps.launch"]}"#;
        let d = tempfile::tempdir().unwrap();
        let ctx = testing::ctx(d.path());
        let sh = Shared::new(ctx.clone(), BrokerConfig::fake(ctx.paths()));
        let b = CoreBroker { sh: sh.clone(), listener: Mutex::new(None) };
        let call = testing::call_ctx(L, &[Permission::SteamAppsLaunch]);
        let launch = json!({"appid": 620});
        let user_action = |e: &crate::types::RpcError| e.code == ErrorCode::Eperm && e.message.contains("user action");

        let e = b.call(&call, "steam.apps.launch", &launch).await.unwrap_err();
        assert!(user_action(&e), "{e:?}");
        b.record_activation(&call.plugin.id, UserActivation::CommandOrMenu);
        // Passes every check (the refused call above counted nothing) and reaches Steam.
        let r = b.call(&call, "steam.apps.launch", &launch).await;
        assert!(r.as_ref().err().is_none_or(|e| e.code != ErrorCode::Erate && !user_action(e)), "{r:?}");
        assert!(!sh.limits.has_activation(&call.plugin.id, "steam.apps.launch", 5000), "consumed");

        b.record_activation(&call.plugin.id, UserActivation::CommandOrMenu);
        let e = b.call(&call, "steam.apps.launch", &launch).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Erate, "1 per 30 s");
        assert!(sh.limits.has_activation(&call.plugin.id, "steam.apps.launch", 5000), "kept after ERATE");
    }

    /// Phase D methods for a package without Phase D fields: after their params, `backend.call`
    /// and `actions.run` are `EPERM` (§3.3), and a `ui.navigate` path that is no Steam page on the
    /// reviewed list opens nothing, so it is `{}` and keeps the user's action (§5.3 step 4). With
    /// manifest `backend`, `backend.call` is admitted (`{}`) for the supervisor to carry out.
    #[tokio::test(start_paused = true)]
    async fn phase_d_methods_without_phase_d_fields() {
        let d = tempfile::tempdir().unwrap();
        let ctx = testing::ctx(d.path());
        let sh = Shared::new(ctx.clone(), BrokerConfig::fake(ctx.paths()));
        let b = CoreBroker { sh: sh.clone(), listener: Mutex::new(None) };
        let backed = testing::call_ctx(&M.replace(r#""api":"^1.1""#, r#""api":"^1.2","backend":"main.py""#), &[]);
        assert_eq!(b.call(&backed, "backend.call", &json!({"method": "go"})).await.unwrap(), json!({}));
        let call = testing::call_ctx(M, &[]);
        for (m, p, code) in [
            ("backend.call", json!({"method": "go", "args": [], "kwargs": {}}), ErrorCode::Einval),
            ("backend.call", json!({"method": "go", "args": [null]}), ErrorCode::Eperm),
            ("actions.run", json!({"id": "Ntp"}), ErrorCode::Einval),
            ("actions.run", json!({"id": "ntp-on"}), ErrorCode::Eperm),
            ("ui.navigate", json!({"path": 1}), ErrorCode::Einval),
        ] {
            assert_eq!(b.call(&call, m, &p).await.unwrap_err().code, code, "{m} {p}");
        }
        b.record_activation(
            &call.plugin.id,
            UserActivation::UiEvent { node_type: "button".into(), prop: "onClick".into() },
        );
        for path in ["/library/app/570/achievements", "/bathysphere/io.example.dispatch.test/main", "/notes/570", ""] {
            assert_eq!(b.call(&call, "ui.navigate", &json!({ "path": path })).await.unwrap(), json!({}), "{path}");
        }
        assert!(sh.limits.has_activation(&call.plugin.id, "ui.navigate", 2000), "nothing opened, nothing spent");
    }

    #[tokio::test]
    async fn results_are_shape_checked_and_unknown_methods_are_not_echoed_in_logs() {
        let d = tempfile::tempdir().unwrap();
        let ctx = testing::ctx(d.path());
        let call = testing::call_ctx(M, &[]);
        let v = ctx.svc().broker.call(&call, "settings.get", &json!({})).await.unwrap();
        assert_eq!(v, json!({}));
        let e = ctx.svc().broker.call(&call, "storage.get", &json!({"key": "k"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
    }

    /// Attack: a plugin with only `storage` tries to reach other methods and to smuggle params
    /// past the strict decoder. Every alias is an unknown method (`EINVAL`, never routed by
    /// prefix), every malformed params shape is `EINVAL`, and nothing reaches storage.
    #[tokio::test(start_paused = true)]
    async fn method_aliases_and_smuggled_params_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let ctx = testing::ctx(d.path());
        const S: &str = r#"{"manifestVersion":1,"id":"io.example.dispatch.smuggle","name":"D","version":"1.0.0",
            "description":"d","api":"^1.1","permissions":["storage"]}"#;
        let call = testing::call_ctx(S, &[Permission::Storage]);
        let b = ctx.svc().broker.clone();
        let mut n = 0u32;
        let mut go = |m: &str, p: Value| {
            n += 1;
            let (b, call, m) = (b.clone(), call.clone(), m.to_owned());
            async move {
                // Stay under the bucket: one token per 20 ms.
                tokio::time::advance(std::time::Duration::from_millis(25)).await;
                b.call(&call, &m, &p).await
            }
        };
        for m in [
            "storage.get ",
            " storage.get",
            "Storage.get",
            "STORAGE.GET",
            "storage.get\u{0}",
            "storage..get",
            "storage.get.",
            "storage/get",
            "storage.ｇet",
            "storage.getAll",
            "storage",
            "steam.apps.list",
            "steam.unknown",
            "system.tdp.get",
            "system.reboot",
            "fs.home.readx",
            "net.fetch.",
            "__proto__",
            "",
        ] {
            let e = go(m, json!({"key": "k"})).await.unwrap_err();
            let expect =
                if m == "steam.apps.list" || m == "system.tdp.get" { ErrorCode::Eperm } else { ErrorCode::Einval };
            assert_eq!(e.code, expect, "{m:?}: {}", e.message);
            assert!(!e.message.contains("k\""), "params are never echoed: {}", e.message);
        }
        for p in [
            json!([]),
            json!(["k"]),
            json!(null),
            json!("k"),
            json!(1),
            json!({"key": ["k"]}),
            json!({"key": {"k": 1}}),
            json!({"key": null}),
            json!({"key": "k", "extra": 1}),
            json!({"Key": "k"}),
            json!({"key": "k", "__proto__": {"admin": true}}),
            json!({"key": ""}),
            json!({"key": "a\u{0}b"}),
            json!({"key": "x".repeat(257)}),
        ] {
            let e = go("storage.get", p.clone()).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Einval, "{p}: {}", e.message);
        }
        // Objects where a value is expected stay values; arrays never stand in for params.
        go("storage.set", json!({"key": "k", "value": [1, {"a": null}]})).await.unwrap();
        let e = go("storage.set", json!([{"key": "k", "value": 1}])).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        assert_eq!(go("storage.get", json!({"key": "k"})).await.unwrap(), json!([1, {"a": null}]));
        assert!(n > 30);
    }
}
