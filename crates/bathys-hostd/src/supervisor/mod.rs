// SPDX-License-Identifier: GPL-2.0-or-later
//! M1 supervisor: plugin lifecycle, sandboxes and the §5.2 runtime protocol driver.
//!
//! **Owner: M1.** This file is the contract other modules build against: change the
//! [`Supervisor`] trait only additively during the parallel phase (new methods with a default,
//! or agreed with the integrator). The implementation lives in [`basic`] and any new files in
//! `src/supervisor/`.
//!
//! What M1 implements (SPEC §4 "Registry & lifecycle", §5.2, §6):
//! - with manifest `backend`, its Python backend in a native sandbox beside the runtime
//!   ([`backend`], §5.5), started first and stopped with it;
//! - one sandbox per active plugin through [`crate::launcher::RuntimeLauncher`]; `init`
//!   (manifest, api, locale and `steamLanguage` from [`crate::steam::SteamService::locale`],
//!   layers from [`crate::ctx::HostCtx::layers_for`], settings from
//!   [`crate::ctx::HostCtx::plugin_settings`], plus `memoryLimitMb`), `ready`, `activate`;
//! - the protocol: strict line decoding (`bathys_proto::rpc::decode_runtime_line`), every
//!   violation kills the sandbox and counts as a crash; `call` → [`crate::broker::Broker::call`]
//!   (answered in order of completion, ids unique while pending); `invoke` with the §5.2
//!   timeouts (paused while a dialog or modal of the plugin is open:
//!   [`crate::broker::Dialogs::has_open`] and its own modal state); late replies counted;
//!   `timer.set`/`timer.clear` (≤ 1,000 active, timers do not keep a sandbox alive); `log`
//!   (50 lines/s, 4 KiB per line, per-plugin log file ≤ 1 MiB with one rotation, `plugin.logs`);
//!   `tree` (validated with `bathys_proto::ui::validate_tree_with`, delivered, ≤ 10/s per
//!   instance to Home/overlay/web and ≤ 4/s to shim-l3, latest wins);
//! - lazy start (surface opened incl. L3 mounts, command or menu, a manifest event,
//!   `background: true` at session start); idle stop after 60 s with no open surface, modal or
//!   dialog and nothing pending; crash backoff 1 s, 5 s, 30 s, and suspension after 5 crashes in
//!   10 minutes (persisted in `StateFile::suspended`, emitted as
//!   [`crate::events::Event::PluginDeactivated`] with `CrashSuspended`);
//! - surface instances (one per (plugin, surface, id[, appid])), `inst` numbering, `render` on
//!   first open and on `{appid?}` ctx change (250 ms debounce), `surface.closed` after the last
//!   connection closed it, the newest and previous delivered tree per instance (handler, setting
//!   and link checks), modals (`m:<n>`, one per plugin), the dialog target connection;
//! - delivered trees (§6.2, §6.4, §7.1): `date`/`number` formatted in the init locale,
//!   `data:` URLs replaced by `data-sha256:` references, `richText` sanitised into `doc`, secret
//!   `textField` values removed for shim-l3, an error card for an invalid tree; the set of media
//!   references currently delivered ([`Supervisor::delivered_media`]);
//! - element trees and plugin CSS in Steam (§6.8, §6.9, [`elements`]): `format: "elements"` for shim-l3's
//!   instances of a plugin with the element look, each tree checked off the async runtime within a per-plugin
//!   budget and counted with the plugin's trees in its document and its CSS, `ui.styles`, `ui.ref` and `layout`;
//! - event delivery: [`crate::events::Event::Plugin`] from the bus to every plugin whose
//!   effective set (manifest `events` ∪ runtime subscription) has the name and whose permission
//!   is granted; `steam.apps.running` on entering the set and at sandbox start.
//!
//! Files: [`lifecycle`] (slots, lifecycle, crashes, events, the bus listener), [`run`] (one sandbox
//! run: the §5.2 protocol driver), [`surfaces`] (instances, modals, rate-limited tree pushes,
//! renderer ops), [`deliver`] (plugin trees → delivered trees), [`format`](mod@format) (`date`/`number`,
//! ICU4X), [`richtext`] (the §6.4 sanitiser), [`logs`] (per-plugin logs), [`basic`] (the
//! [`Supervisor`] implementation).
//!
//! Tests: unit tests in each file, and integration tests through `tests/harness` with the
//! native runtime and the real sandbox (`HarnessBuilder::native_runtime`,
//! `HarnessBuilder::sandbox`) in `tests/supervisor_*.rs`.

pub mod backend;
pub mod basic;
pub mod deliver;
pub mod elements;
pub mod format;
pub mod lifecycle;
pub mod logs;
pub mod richtext;
pub mod run;
pub mod surfaces;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use bathys_proto::api::{
    CommandRunParams, IsolationReport, KernelHealth, LinkOpenParams, LogEntry, MenuRunParams, SurfaceCloseParams,
    SurfaceOpenParams, SurfaceOpenResult, UiEventParams, UiSettingParams,
};
use bathys_proto::paths::Paths;
use bathys_proto::rpc::broker::Opened;
use bathys_proto::rpc::HostEvent;

use crate::ctx::HostCtx;
use crate::launcher::{production_launcher, RefusingLauncher, RuntimeLauncher};
use crate::types::{ConnId, DeactivateReason, PluginCtx, PluginId, RpcResult, RuntimeStatus, SurfaceRef};
use crate::Component;

/// M1 configuration.
#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    /// Starts runtimes.
    pub launcher: Arc<dyn RuntimeLauncher>,
    /// Wasm linear-memory cap per plugin in MiB (§5.1 default 64).
    pub memory_limit_mb: u32,
    /// Lifecycle timing (§4, §5.2). Production uses [`Timing::default`]; tests shorten it.
    pub timing: Timing,
    /// The time zone delivered `date`s are shown in (`None`: the device's, §6.2).
    pub time_zone: Option<jiff::tz::TimeZone>,
    /// The user Python backends run as (`USER` inside, §5.5) …
    pub user: String,
    /// … and their home, which `homeRead` paths are below.
    pub home: std::path::PathBuf,
}

/// Lifecycle timing. The defaults are the spec's values; tests shorten them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timing {
    /// Idle stop after this long with nothing open or pending (§4: 60 s).
    pub idle_stop: Duration,
    /// How often a run checks whether it is idle.
    pub idle_check: Duration,
    /// Restart backoff after the 1st, 2nd and later crashes (§4: 1 s, 5 s, 30 s).
    pub backoff: [Duration; 3],
    /// Crashes are counted over this window (§4: 10 minutes) …
    pub crash_window: Duration,
    /// … and this many suspend the plugin (§4: 5).
    pub crash_limit: usize,
    /// `ready` must arrive within this after `init`.
    pub ready_timeout: Duration,
    /// After `shutdown`, the process is killed if it has not exited within this.
    pub exit_grace: Duration,
    /// `render` (§5.2: 5 s).
    pub render_timeout: Duration,
    /// `activate` (§5.2: 5 s).
    pub activate_timeout: Duration,
    /// `deactivate` (§5.2: 2 s).
    pub deactivate_timeout: Duration,
    /// `ui.event`, `surface.closed`, `command`, `menu`, `event`, `settings.changed` (§5.2: 30 s,
    /// paused while a host dialog or modal of the plugin is open).
    pub handler_timeout: Duration,
    /// A user request waits for a crash backoff at most this long (else `EBUSY`).
    pub interactive_backoff_wait: Duration,
    /// A sandbox running without a cgroup scope has its CPU time sampled this often …
    pub cpu_check: Duration,
    /// … and is ended once it used more than the scope's `CPUQuota` share over this window
    /// (§5.1, D-NO-CGROUP-CPU).
    pub cpu_window: Duration,
    /// A backend's Decky folders are summed this often (§5.5: 10 s).
    pub quota_check: Duration,
    /// The device's time zone is looked up again this often (§5.2: a minute), unless `time_zone` fixes it.
    pub zone_check: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        use bathys_proto::rpc::{invoke_methods as m, invoke_timeout};
        Timing {
            idle_stop: Duration::from_secs(60),
            idle_check: Duration::from_secs(1),
            backoff: [Duration::from_secs(1), Duration::from_secs(5), Duration::from_secs(30)],
            crash_window: Duration::from_secs(600),
            crash_limit: 5,
            ready_timeout: Duration::from_secs(10),
            exit_grace: Duration::from_secs(2),
            render_timeout: invoke_timeout(m::RENDER),
            activate_timeout: invoke_timeout(m::ACTIVATE),
            deactivate_timeout: invoke_timeout(m::DEACTIVATE),
            handler_timeout: invoke_timeout(m::UI_EVENT),
            interactive_backoff_wait: Duration::from_secs(5),
            cpu_check: bathys_sandbox::cpu::CPU_CHECK_INTERVAL,
            cpu_window: bathys_sandbox::cpu::CPU_WINDOW,
            quota_check: Duration::from_secs(10),
            zone_check: Duration::from_secs(60),
        }
    }
}

impl SupervisorConfig {
    /// The installed sandbox (§5.1).
    pub fn production(paths: &Paths) -> SupervisorConfig {
        SupervisorConfig {
            launcher: production_launcher(paths),
            memory_limit_mb: bathys_sandbox::DEFAULT_MEMORY_LIMIT_MB,
            timing: Timing::default(),
            time_zone: None,
            // Without either, backends do not start (their spec is refused).
            user: std::env::var("USER").unwrap_or_default(),
            home: paths.home.clone().unwrap_or_default(),
        }
    }

    /// Tests: refuse every launch until the test chooses a launcher (the harness's
    /// `with_native_runtime` / `with_sandbox`).
    pub fn fake(paths: &Paths) -> SupervisorConfig {
        SupervisorConfig {
            launcher: Arc::new(RefusingLauncher::new("no runtime launcher configured for this test")),
            memory_limit_mb: bathys_sandbox::DEFAULT_MEMORY_LIMIT_MB,
            timing: Timing::default(),
            time_zone: Some(jiff::tz::TimeZone::UTC),
            user: "deck".into(),
            // The fake Steam root's home (`steam::SteamConfig::fake`).
            home: paths.data_dir.with_file_name("home"),
        }
    }
}

/// Which renderer connections may receive a host dialog (§5.3 "Host dialogs").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogTarget {
    /// Any renderer showing a surface of the plugin (ui.confirm, ui.details, openUrl).
    AnyRenderer,
    /// Only Home or the overlay (hardware confirms, §4).
    HomeOrOverlay,
}

/// The supervisor contract.
#[async_trait]
pub trait Supervisor: Component {
    // --- renderer ops (§8.2). `conn` is the requesting connection (an API client or a shim
    //     injection); params are already decoded and access-checked by the caller. ------------

    /// `surface.open`: build the full §5.2 ctx (game-page sections: the app ctx from
    /// [`crate::steam::SteamService::app_ctx`]; others: `{appid?}` from
    /// [`crate::steam::SteamService::focus_ctx`]), start the sandbox if needed, open or join the
    /// instance, `render` (5 s), validate and deliver the tree; record `conn` as the most recent
    /// interacting connection. Errors: `ENOENT` (plugin or contribution unknown), `EPERM`
    /// (plugin disabled, suspended or revoked; safe mode), `ENOTSUP` (no sandbox available),
    /// `ETIMEDOUT` (render timed out), `EPLUGIN` (render threw). An invalid tree is not an
    /// error: the result carries the error card.
    async fn open_surface(&self, conn: ConnId, p: &SurfaceOpenParams) -> RpcResult<SurfaceOpenResult>;

    /// `surface.close` (also `surface: "modal"`): `conn` stops showing the instance; after the
    /// last connection, send `surface.closed` (§5.2). Errors: `EPERM` when `conn` does not have
    /// it open (§8.2 connection-bound ops).
    async fn close_surface(&self, conn: ConnId, p: &SurfaceCloseParams) -> RpcResult<()>;

    /// `ui.event`: `handler` must be in the newest or previous delivered tree of the instance
    /// (`EINVAL`), `conn` must have it open (`EPERM`). Records a user activation with
    /// [`crate::broker::Broker::record_activation`] (node type and prop of the handler), then
    /// invokes `ui.event` (30 s, paused under dialogs). Never logs `textField {secret: true}`
    /// values (§4).
    async fn ui_event(&self, conn: ConnId, p: &UiEventParams) -> RpcResult<()>;

    /// `ui.setting`: `key` must be in a `setting` node of the instance's delivered tree and the
    /// value of its type (`EINVAL`); from shim-l3 a `when` toggle is `EPERM`. Applies it with
    /// [`crate::ctx::HostCtx::set_plugin_setting`].
    async fn ui_setting(&self, conn: ConnId, p: &UiSettingParams) -> RpcResult<()>;

    /// `link.open`: `href` must be a link of a `doc` delivered for the instance (`EINVAL`);
    /// then [`crate::broker::Broker::open_link`] with this op as the user activation.
    async fn link_open(&self, conn: ConnId, p: &LinkOpenParams) -> RpcResult<Opened>;

    /// `command.run`: start the sandbox if needed and invoke `command {id, ctx}` (30 s). Counts
    /// as a user activation for `steam.apps.launch`. Errors as [`Supervisor::open_surface`].
    async fn run_command(&self, conn: ConnId, p: &CommandRunParams) -> RpcResult<()>;

    /// `menu.run`: as [`Supervisor::run_command`] with the full app ctx; from the shim only for
    /// an entry of the latest `l3.mounts` push (M3 checks that before calling).
    async fn run_menu(&self, conn: ConnId, p: &MenuRunParams) -> RpcResult<()>;

    // --- events -------------------------------------------------------------------------------

    /// Deliver a §5.2 event to every plugin that may receive it, starting stopped sandboxes for
    /// manifest `events` (never for runtime subscriptions). M1's bus listener calls this for
    /// each [`crate::events::Event::Plugin`]; tests may call it directly.
    async fn deliver_event(&self, ev: &HostEvent);

    // --- queries and commands used by the broker (M2) ------------------------------------------

    /// Is this surface instance (or modal) of the plugin open on some connection now?
    fn is_open(&self, s: &SurfaceRef) -> bool;

    /// Has the plugin any open surface (any renderer)? (`system.*.set` needs one, §3.3.)
    fn has_open_surface(&self, plugin: &PluginId) -> bool;

    /// Has the plugin a surface open in Home or the overlay? (Hardware confirms, §4.)
    fn has_home_or_overlay_surface(&self, plugin: &PluginId) -> bool;

    /// The connection a host dialog of the plugin goes to (§5.3): the renderer connection that
    /// most recently sent a `ui.event`, command or `surface.open` for the plugin and still shows
    /// one of its surfaces; a dialog over a modal goes to the modal's connection. `None` when
    /// there is none (the caller answers `EINVAL`, or `EBUSY` for hardware confirms).
    fn dialog_target(&self, plugin: &PluginId, which: DialogTarget) -> Option<ConnId>;

    /// Where the plugin's route `id` opens for `ui.navigate` (§5.6): the renderer it was last used on
    /// ([`Supervisor::dialog_target`]) when that is Home, the overlay, or Steam with the route mounted there; else
    /// every Home and overlay connection (the web UI draws no pages). Errors: `EINVAL` (no renderer shows the
    /// plugin), `EBUSY` (no window can show the page).
    fn route_targets(&self, plugin: &PluginId, id: &str) -> RpcResult<Vec<ConnId>> {
        let _ = (plugin, id);
        Err(crate::types::rpc_err(crate::types::ErrorCode::Einval, "no renderer shows the plugin"))
    }

    /// The plugin's open route pages (§5.6): each connection showing one, with the route id.
    fn route_pages(&self, plugin: &PluginId) -> Vec<(ConnId, String)> {
        let _ = plugin;
        Vec::new()
    }

    /// `ui.navigate` opened the plugin's route `id` with `params`: they become the ctx `params` of its instance, which
    /// renders again when they change (§5.2).
    fn set_route_params(&self, plugin: &PluginId, id: &str, params: std::collections::BTreeMap<String, String>) {
        let _ = (plugin, id, params);
    }

    /// `ui.refresh`: the instance must be open (`EINVAL`); render again and push. The 4/s per
    /// instance limit is the broker's (`ERATE`).
    async fn refresh(&self, s: &SurfaceRef) -> RpcResult<()>;

    /// `ui.modal.open`: `parent` names an open, non-modal instance of the plugin (`EINVAL`);
    /// a second modal is `EBUSY`, and after the user dismissed its modal or host dialog, until its next user
    /// activation, `EPERM` (§5.3). Validates and delivers `tree` (root `panel`, or `elements` when the parent is an
    /// element-tree instance) to the parent's
    /// most recent connection (`modal.open` push) and returns the new modal id `m:<n>`.
    async fn open_modal(&self, parent: &SurfaceRef, tree: Value) -> RpcResult<String>;

    /// `ui.styles` (§5.3, §6.9) from sandbox run `run`: check the plugin's document stylesheets and push them to
    /// shim-l3 when they changed. `EQUOTA` over §6.9's limits, `EPERM` without the element look or once `run` ended.
    async fn set_styles(
        &self,
        plugin: &Arc<PluginCtx>,
        run: crate::types::RunId,
        sheets: Vec<String>,
    ) -> RpcResult<()> {
        let _ = (plugin, run, sheets);
        Err(crate::types::not_supported("stylesheets"))
    }

    /// The plugin's checked `ui.styles` set (§6.9), pushed again after each `l3.mounts`.
    fn styles(&self, plugin: &PluginId) -> Vec<String> {
        let _ = plugin;
        Vec::new()
    }

    /// `ui.ref` (§5.3): the connection that shows the open element tree `p` names, and whether its node `key` is a
    /// `video` with sound. `EINVAL` when there is none.
    fn ref_target(&self, plugin: &PluginId, p: &bathys_proto::rpc::broker::RefParams) -> RpcResult<(ConnId, bool)> {
        let _ = (plugin, p);
        Err(crate::types::rpc_err(crate::types::ErrorCode::Einval, "no element tree is open"))
    }

    /// The element-tree instances `conn` shows (§5.2), to close when shim-l3's `elements` point stops being healthy.
    fn element_instances(&self, conn: ConnId) -> Vec<bathys_proto::api::SurfaceCloseParams> {
        let _ = conn;
        Vec::new()
    }

    /// shim-l3's `ui.layout` (§7.1) from `conn`: forwarded to the plugin as `layout` (§5.2). `EPERM` when `conn` does
    /// not show that target, `EINVAL` when it is not an element tree.
    fn layout(&self, conn: ConnId, plugin: &PluginId, l: bathys_proto::rpc::LayoutParams) -> RpcResult<()> {
        let _ = (conn, plugin, l);
        Err(crate::types::rpc_err(crate::types::ErrorCode::Eperm, "this connection does not have that surface open"))
    }

    /// shim-l3's `ui.paint` (§6.8 rule 15): log what the paint budget turned off and, with `slow_ms`, that the frame
    /// backstop turned the plugin's element look off.
    fn paint(&self, conn: ConnId, p: &bathys_proto::shim::UiPaint, slow_ms: Option<u32>) -> RpcResult<()> {
        let _ = (conn, p, slow_ms);
        Err(crate::types::rpc_err(crate::types::ErrorCode::Eperm, "this connection does not have that surface open"))
    }

    /// `ui.modal.close`: close it (`modal.closed` push, then `surface.closed {surface: "modal"}`);
    /// an id never issued → `EINVAL`, an already closed one → `Ok`.
    async fn close_modal(&self, plugin: &PluginId, modal_id: &str) -> RpcResult<()>;

    /// `events.subscribe` after the broker's `caps::check_subscribe`: replace the runtime
    /// subscription set of the plugin's current sandbox run.
    fn set_subscriptions(&self, plugin: &PluginId, names: Vec<String>) -> RpcResult<()>;

    // --- status --------------------------------------------------------------------------------

    /// `plugins.list` `state` and `lateReplies` for the plugin.
    fn status(&self, plugin: &PluginId) -> RuntimeStatus;

    /// `plugin.logs {id, lines?}`: the most recent lines of the plugin's log, oldest first.
    /// Errors: `ENOENT` for an unknown plugin.
    fn logs(&self, plugin: &PluginId, lines: Option<u32>) -> RpcResult<Vec<LogEntry>>;

    /// Delete the plugin's log, on disk and in memory (`plugin.uninstall` with `purge`).
    fn remove_logs(&self, plugin: &PluginId) -> std::io::Result<()> {
        let _ = plugin;
        Ok(())
    }

    /// `health.isolation`: the last sandbox's report (`None` before the first).
    fn last_isolation(&self) -> Option<IsolationReport>;

    /// `health.kernel` (from the launcher's probes).
    fn kernel(&self) -> KernelHealth;

    /// Is `reference` (a remote URL, `asset:<path>` or `data-sha256:<hex>`) in a tree of the
    /// plugin currently delivered to some renderer? (§6.4: media is served only then.)
    fn delivered_media(&self, plugin: &PluginId, reference: &str) -> bool;

    /// The data URL behind a delivered `data-sha256:<hex>` reference of the plugin.
    fn delivered_data_url(&self, plugin: &PluginId, sha256_hex: &str) -> Option<String>;

    // --- lifecycle commands (M4 registry) ------------------------------------------------------

    /// Stop the plugin's sandbox now (`deactivate` 2 s, `shutdown`, kill) and close its surfaces
    /// and modals; dialogs resolve as cancelled. Used on disable, uninstall, revocation, update.
    async fn stop_plugin(&self, plugin: &PluginId, reason: DeactivateReason);

    /// The user enabled a suspended plugin again: clear the crash history and the suspension.
    async fn clear_suspension(&self, plugin: &PluginId);

    /// Send `steam.callback` (§7.2) to the plugin's run `run` when it is ready (else the callback is dropped: it
    /// never starts or keeps a sandbox, §4). `false` when `run` is not the plugin's run any more.
    fn steam_callback(
        &self,
        plugin: &PluginId,
        run: crate::types::RunId,
        p: bathys_proto::rpc::SteamCallbackParams,
    ) -> bool {
        let _ = (plugin, run, p);
        false
    }
}

/// Build M1's supervisor.
pub fn build(ctx: &HostCtx, config: SupervisorConfig) -> Arc<dyn Supervisor> {
    Arc::new(basic::BasicSupervisor::new(ctx.clone(), config))
}
