// SPDX-License-Identifier: GPL-2.0-or-later
//! M3 Steam: the `steam.*` broker methods and other user-session reads, Steam context for the
//! supervisor, the Steam restart rule, and the shim link (L2/L3 over CDP).
//!
//! **Owner: M3.** The [`SteamService`] trait is the contract (additive changes only during the
//! parallel phase); [`shim::ShimLink`] is M3's internal seam between the service and the CDP
//! transport, so the service can be tested against a fake link.
//!
//! What M3 implements:
//! - broker methods ([`crate::broker::route`] → [`SteamService::call`]): `steam.apps.*`
//!   (L0 files via bathys-steam; the running app from L2 game-session notifications when the
//!   shim is healthy; Home's shortcut never an app, §8.3), `steam.apps.launchOptions.*` (typed
//!   rewriting with `bathys_proto::launch_options`, write through the shim, read back within
//!   2 s, refused while the app runs), `steam.gamefiles.*` (`openat2` `RESOLVE_BENEATH |
//!   RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS`, prefix rules, PE versions), `steam.user.current`,
//!   `steam.artwork.*` (re-encoded with [`crate::broker::Media::reencode`]), `steam.call` and
//!   `steam.store.get` (plugin-callable allowlist and contract checks, `bathys_proto::callable`),
//!   `fs.home.*`, `fs.system.*`, `session.env.read`, `systemd.user.units`;
//! - context: the `{appid?}` focus ctx and app ctx (§5.2), running apps, Home's appid,
//!   `locale`/`steamLanguage`; bus events `app.started`, `app.stopped`, `gamePage.opened`,
//!   `steam.apps.running` ([`crate::events::Event::Plugin`]), `RunningApps`, `FocusChanged`,
//!   `SteamSuspended`;
//! - the shim (§4 "Shim", §7): debug flag (created only after the notice; recorded in the install
//!   manifest), the 8080 listener ownership and origin checks, target matching, injection with a
//!   per-injection binding name and nonce, `Runtime.callFunctionOn` pushes, drop accounting,
//!   re-injection, the crash breaker, L3 anchor packs and `l3.mounts`, shim-l3 as a renderer
//!   connection registered in [`crate::clients::ClientHub`] (its renderer ops go to
//!   [`crate::supervisor::Supervisor`]), `media.get`, `plugin.instructions`;
//! - L2/L3 health through [`crate::ctx::HostCtx::set_layer_health`]; `health` parts
//!   ([`SteamService::health`]);
//! - the Steam restart rule (§4) for the `steam.restart` op.
//!
//! Implementation: [`service::SteamSvc`] (dispatch, context, layers, crash breaker) over
//! [`apps`], [`files`], [`launchopts`], [`callable`], [`artwork`], [`session`], [`restart`],
//! [`flag`], [`l3`] and the CDP link [`cdp::CdpLink`].
//!
//! Tests: unit tests per file; `tests/steam_l0.rs` and `tests/steam_restart.rs` against copies of
//! `crates/bathys-steam/tests/fixtures` (the harness's `FakeSteam`), a fake `/proc` and a fake
//! user manager; `tests/steam_cdp.rs` against headless Chromium with a fake `SharedJSContext`
//! (the shim double in `tests/fixtures/steam/`, and the real `packages/shim` bundle when built).

pub mod apps;
pub mod artwork;
pub mod callable;
pub mod cdp;
pub mod context;
pub mod files;
pub mod flag;
pub mod l3;
pub mod launchopts;
pub mod listener;
pub mod movies;
pub mod pe;
pub mod registrations;
pub mod restart;
pub mod service;
pub mod session;
pub mod shim;
pub mod storage;
pub mod store;
pub mod texts;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use bathys_proto::api::{CdpBind, CdpHealth, DebugFlagHealth, FlagOwner, L3Health, RestartTracker, SteamHealth};
use bathys_proto::callable::{L2Contract, PluginCallable};
use bathys_proto::manifest::LaunchVarAllowlist;
use bathys_proto::paths::Paths;

use crate::ctx::HostCtx;
use crate::types::{AppCtx, AppId, CallCtx, ConnId, FocusCtx, Locale, PluginId, RpcResult};
use crate::Component;

/// The plugin-callable allowlist compiled into hostd (§7.2): `crates/bathys-steam/plugin-callable.json`,
/// the authority (the shim's embedded copy, `packages/shim/src/plugin-callable.json`, must equal it
/// byte for byte). It is empty for goal 1: no method or store member has had the maintainer
/// review §7.2 requires, so every `steam.call` and `steam.store.get` is refused with `EPERM`.
pub const PLUGIN_CALLABLE_JSON: &str = include_str!("../../../bathys-steam/plugin-callable.json");

/// compat-ci's L2 contract (`tools/compat-ci/contract.json`), compiled in: the methods and
/// arities `steam.call` is checked against (§7, §7.2). The shim's `hello` says which of them
/// the running build lacks or has with another arity; those are refused.
pub const L2_CONTRACT_JSON: &str = include_str!("../../../../tools/compat-ci/contract.json");

/// The short-session tracker SteamOS's session scripts keep (§4 restart rule).
pub const SHORT_SESSION_TRACKER: &str = "/tmp/steamos-short-session-tracker";

/// Process names that may own Steam's DevTools listener (§4: `steamwebhelper` of hostd's uid).
pub const STEAM_LISTENER_PROCESSES: &[&str] = &["steamwebhelper"];

/// Timing of M3's background work and limits (§4, §5.3, §7.1). Tests shorten them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamTiming {
    /// The CDP loop: listener check, `/json` poll, liveness probe (§4: every 2 s).
    pub cdp_poll: Duration,
    /// The L0 running-app scan (§5.2: app events within 2 s).
    pub apps_poll: Duration,
    /// `steam.call` / `steam.store.get` timeout (§5.3: 5 s).
    pub call_timeout: Duration,
    /// Timeout of host-internal shim requests (launch options) and of one DevTools exchange.
    pub internal_timeout: Duration,
    /// Launch options are read back within this long after a write (§5.3: 2 s).
    pub readback: Duration,
    /// Steam must have run this long before hostd restarts it (§4: 90 s).
    pub min_steam_uptime: Duration,
    /// A reload or Steam exit this soon after an injection counts towards the crash breaker (§4: 60 s) ...
    pub breaker_early: Duration,
    /// ... when Steam's main process had run this long at the injection, or was not found (§4: 2 minutes).
    pub breaker_steam_uptime: Duration,
    /// The crash breaker's window (§4: 10 minutes).
    pub breaker_window: Duration,
    /// How long the shim may take to say `hello` after an injection.
    pub hello_timeout: Duration,
    /// After a shim-l3 load timed out: how often hostd asks the shim whether shim-l3 took its
    /// port (§7.1: every 2 s) ...
    pub l3_poll: Duration,
    /// ... and for how long (30 s) before it loads shim-l3 once more.
    pub l3_poll_for: Duration,
    /// The timeout of that one retry (20 s).
    pub l3_retry_timeout: Duration,
}

impl Default for SteamTiming {
    fn default() -> Self {
        SteamTiming {
            cdp_poll: Duration::from_secs(2),
            apps_poll: Duration::from_secs(1),
            call_timeout: Duration::from_millis(bathys_proto::rpc::broker::limits::STEAM_CALL_TIMEOUT_MS),
            internal_timeout: Duration::from_secs(5),
            readback: Duration::from_millis(bathys_proto::rpc::broker::limits::LAUNCH_OPTIONS_READBACK_MS),
            min_steam_uptime: Duration::from_secs(90),
            breaker_early: Duration::from_secs(60),
            breaker_steam_uptime: Duration::from_secs(120),
            breaker_window: Duration::from_secs(600),
            hello_timeout: Duration::from_secs(10),
            l3_poll: Duration::from_secs(2),
            l3_poll_for: Duration::from_secs(30),
            l3_retry_timeout: Duration::from_secs(20),
        }
    }
}

/// How hostd decides who owns the DevTools listener (§4 "Shim").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenerPolicy {
    /// The proc filesystem holding `net/tcp*` and the process `fd` tables (`/proc`).
    pub proc_root: PathBuf,
    /// `comm` names accepted as the listener's owner ([`STEAM_LISTENER_PROCESSES`]; tests accept
    /// Chromium's).
    pub process_names: Vec<String>,
}

/// M3 configuration.
#[derive(Clone)]
pub struct SteamConfig {
    /// The L0 facade's paths and runners (home, state dir, `/proc`, system root, command runner).
    pub l0: bathys_steam::SteamConfig,
    /// Steam's DevTools port (§4: 8080); 0 turns the CDP link off.
    pub cdp_port: u16,
    /// The DevTools host (`127.0.0.1`).
    pub cdp_host: String,
    /// Who may own the DevTools listener.
    pub listener: ListenerPolicy,
    /// `shim.js`.
    pub shim_js: PathBuf,
    /// `shim-l3.js`.
    pub shim_l3_js: PathBuf,
    /// `shim-store.js` (§7.4).
    pub shim_store_js: PathBuf,
    /// Shipped L3 anchor packs (`$prefix/share/bathysphere/l3/`).
    pub l3_packs_dir: PathBuf,
    /// Developer L3 anchor packs (`data/l3/`, only while `developerMode` is on).
    pub developer_l3_dir: PathBuf,
    /// The plugin-callable allowlist ([`PLUGIN_CALLABLE_JSON`]).
    pub callable: Arc<PluginCallable>,
    /// The L2 contract ([`L2_CONTRACT_JSON`]); `None` refuses every `steam.call`.
    pub contract: Option<Arc<L2Contract>>,
    /// The host's launch-variable allowlist (§5.3).
    pub launch_vars: Arc<LaunchVarAllowlist>,
    /// The systemd user manager.
    pub session: Arc<dyn session::UserSession>,
    /// SteamOS's short-session tracker ([`SHORT_SESSION_TRACKER`]).
    pub tracker_file: PathBuf,
    /// Gamescope's focused app (the running-app fallback of `steam.apps.current`).
    pub focus_source: Arc<dyn context::FocusSource>,
    /// Timing.
    pub timing: SteamTiming,
    /// A shim link to use instead of the CDP link (tests).
    pub link_override: Option<Arc<dyn shim::ShimLink>>,
}

impl std::fmt::Debug for SteamConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamConfig")
            .field("l0", &self.l0)
            .field("cdp_port", &self.cdp_port)
            .field("cdp_host", &self.cdp_host)
            .field("listener", &self.listener)
            .field("shim_js", &self.shim_js)
            .field("shim_l3_js", &self.shim_l3_js)
            .field("l3_packs_dir", &self.l3_packs_dir)
            .field("developer_l3_dir", &self.developer_l3_dir)
            .field("session", &self.session)
            .field("tracker_file", &self.tracker_file)
            .field("focus_source", &self.focus_source)
            .field("timing", &self.timing)
            .field("link_override", &self.link_override.is_some())
            .finish_non_exhaustive()
    }
}

/// The compiled plugin-callable allowlist; an unreadable one is empty (fail closed).
pub fn compiled_callable() -> Arc<PluginCallable> {
    match PluginCallable::parse(PLUGIN_CALLABLE_JSON) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            tracing::error!(error = %e, "the compiled plugin-callable allowlist does not parse; steam.call is refused");
            Arc::new(
                PluginCallable::parse(r#"{"schema": "bathysphere.plugin-callable/1", "methods": {}, "stores": {}}"#)
                    .unwrap_or_else(|_| unreachable!("the empty allowlist parses")),
            )
        }
    }
}

/// The compiled L2 contract (`None` when it does not parse: `steam.call` is then refused).
pub fn compiled_contract() -> Option<Arc<L2Contract>> {
    match L2Contract::parse(L2_CONTRACT_JSON) {
        Ok(c) => Some(Arc::new(c)),
        Err(e) => {
            tracing::error!(error = %e, "the compiled L2 contract does not parse; steam.call is refused");
            None
        }
    }
}

impl SteamConfig {
    /// The real user session.
    pub fn production(paths: &Paths) -> SteamConfig {
        let home = paths.home.clone().unwrap_or_else(|| PathBuf::from("/nonexistent"));
        SteamConfig {
            l0: bathys_steam::SteamConfig::new(home, paths.state_dir.clone()),
            cdp_port: 8080,
            cdp_host: "127.0.0.1".into(),
            listener: ListenerPolicy {
                proc_root: PathBuf::from("/proc"),
                process_names: STEAM_LISTENER_PROCESSES.iter().map(|s| (*s).to_owned()).collect(),
            },
            shim_js: paths.shim_js(),
            shim_l3_js: paths.shim_l3_js(),
            shim_store_js: paths.shim_store_js(),
            l3_packs_dir: paths.l3_packs_dir(),
            developer_l3_dir: paths.developer_l3_dir(),
            callable: compiled_callable(),
            contract: compiled_contract(),
            launch_vars: Arc::new(LaunchVarAllowlist::builtin()),
            session: Arc::new(session::DbusUserSession::session_bus()),
            tracker_file: PathBuf::from(SHORT_SESSION_TRACKER),
            focus_source: Arc::new(context::GamescopeFocus),
            timing: SteamTiming::default(),
            link_override: None,
        }
    }

    /// Tests: home is `<BATHYS_HOME>/home` (the harness's `FakeSteam` puts a fake Steam root
    /// there), `/proc` is an empty `<BATHYS_HOME>/proc`, the system root is
    /// `<BATHYS_HOME>/system`, the restart tracker is `<BATHYS_HOME>/tmp/…`, no command is ever
    /// started, no D-Bus is used, and the DevTools port is 0 (nothing to connect to).
    pub fn fake(paths: &Paths) -> SteamConfig {
        let root = paths.data_dir.parent().map(PathBuf::from).unwrap_or_else(|| paths.data_dir.clone());
        let mut l0 = bathys_steam::SteamConfig::new(root.join("home"), paths.state_dir.clone());
        l0.proc_root = root.join("proc");
        l0.proc_uid = None;
        l0.system_root = root.join("system");
        l0.runner = Arc::new(bathys_steam::launch::RecordingRunner::new(&[]));
        SteamConfig {
            l0,
            cdp_port: 0,
            cdp_host: "127.0.0.1".into(),
            listener: ListenerPolicy {
                proc_root: root.join("proc"),
                process_names: STEAM_LISTENER_PROCESSES.iter().map(|s| (*s).to_owned()).collect(),
            },
            shim_js: paths.shim_js(),
            shim_l3_js: paths.shim_l3_js(),
            shim_store_js: paths.shim_store_js(),
            l3_packs_dir: paths.l3_packs_dir(),
            developer_l3_dir: paths.developer_l3_dir(),
            callable: compiled_callable(),
            contract: compiled_contract(),
            launch_vars: Arc::new(LaunchVarAllowlist::builtin()),
            session: Arc::new(session::FakeUserSession::default()),
            tracker_file: root.join("tmp/steamos-short-session-tracker"),
            focus_source: Arc::new(context::NoFocus),
            timing: SteamTiming::default(),
            link_override: None,
        }
    }
}

/// The Steam parts of the `health` result (§8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamHealthReport {
    /// `steam`.
    pub steam: SteamHealth,
    /// `debugFlag`.
    pub debug_flag: DebugFlagHealth,
    /// `cdp`.
    pub cdp: CdpHealth,
    /// `restartTracker`.
    pub restart_tracker: RestartTracker,
    /// `l3`.
    pub l3: L3Health,
}

impl SteamHealthReport {
    /// Nothing known yet: Steam not seen, no flag, CDP closed, no L3 pack.
    pub fn unknown() -> SteamHealthReport {
        SteamHealthReport {
            steam: SteamHealth { running: false, build: None, uptime_s: None },
            debug_flag: DebugFlagHealth { present: false, owner: FlagOwner::None },
            cdp: CdpHealth { bind: CdpBind::Unknown, origin_check: None, other_clients: Vec::new(), dropped: 0 },
            restart_tracker: RestartTracker { lines: 0 },
            l3: L3Health {
                data_pack: None,
                pack_source: None,
                bundler: None,
                points: Vec::new(),
                look_off: Vec::new(),
            },
        }
    }
}

/// The Steam service contract.
#[async_trait]
pub trait SteamService: Component {
    /// Serve a broker method routed to M3 (`p` normalized, permission and layer authorized by
    /// the broker). Errors per §5.3 for each method; `ENOTSUP` when Steam or the needed layer is
    /// absent or unhealthy.
    async fn call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value>;

    /// The `{appid?}` ctx for panels, Quick Access tabs and commands (§5.2): the game page on
    /// screen, else the running game (the one before Home while Home has focus), else absent.
    fn focus_ctx(&self) -> FocusCtx;

    /// The app ctx `{appid, name, isShortcut, installed}` for game-page sections and menus; a Steam app without a
    /// manifest on this device (in the library, never installed here) is not installed, and its name is Steam's (L2), or empty without it.
    /// Errors: `ENOENT` for a shortcut Steam does not know on this device, or Home's.
    async fn app_ctx(&self, appid: AppId) -> RpcResult<AppCtx>;

    /// The running Steam apps (Home excluded), sorted (`steam.apps.running` at sandbox start).
    fn running_apps(&self) -> Vec<AppId>;

    /// `init.locale` and `init.steamLanguage` (§5.2).
    fn locale(&self) -> Locale;

    /// Home reported its shortcut appid in `hello` (trusted Home only, §8.3).
    fn note_home_appid(&self, appid: AppId);

    /// `steam.restart` (§4 restart rule) requested on connection `conn`; a running game needs a
    /// host dialog on `conn` naming it. Errors: `EBUSY` naming the failed condition, `ENOTSUP`
    /// when neither `steam-launcher.service` nor a mode switch is possible.
    async fn restart_steam(&self, conn: ConnId) -> RpcResult<()>;

    /// The Steam parts of `health`.
    async fn health(&self) -> SteamHealthReport;

    /// The plugin's sandbox run `run` ended: its Steam registrations end (§7.2).
    fn run_ended(&self, plugin: &crate::types::PluginId, run: crate::types::RunId);

    /// A `shim.callback` of the current injection (the CDP link's, or a test link's): Steam called back the
    /// registrations `handles` with `args` (§7.2).
    async fn steam_callback(&self, cb: bathys_proto::shim::ShimCallback);

    /// Hand a `steam://` URL to Steam (L0) through bathys-steam's launcher, which starts the
    /// Steam client of the root in use (native or Flatpak). Used by the `ui.openUrl` sheet
    /// (`steam://openurl/<url>`, §5.3). Errors: `EINVAL` for anything but a `steam://` URL of
    /// printable ASCII, `ENOTSUP` when nothing can take it on this device.
    async fn open_steam_url(&self, url: &str) -> RpcResult<()> {
        let _ = url;
        Err(crate::types::not_supported("steam:// URLs"))
    }

    /// Is the plugin's route `id` mounted in Steam (in the latest `l3.mounts` push, §7.3), so that shim-l3 opens it?
    fn route_mounted(&self, plugin: &PluginId, id: &str) -> bool {
        let _ = (plugin, id);
        false
    }

    /// Is shim-l3's `elements` point healthy (§7.3), so that a plugin with the element look gets element trees?
    fn elements_ok(&self) -> bool {
        false
    }

    /// The L3 mount points a failed self-test pauses now (§7.1): their surfaces are paused, the others work.
    fn paused_points(&self) -> std::collections::HashSet<bathys_proto::shim::MountPoint> {
        Default::default()
    }

    /// Did the frame backstop turn the plugin's element look off (§6.8 rule 15), so that it gets §6 trees in Steam?
    fn look_off(&self, plugin: &PluginId) -> bool {
        let _ = plugin;
        false
    }

    /// Push the plugin's checked `ui.styles` set to shim-l3 as `styles` (§6.9), when the plugin is in the latest
    /// `l3.mounts`.
    fn push_styles(&self, plugin: &PluginId, sheets: Vec<String>) {
        let _ = (plugin, sheets);
    }
}

/// Build M3's Steam service.
pub fn build(ctx: &HostCtx, config: SteamConfig) -> Arc<dyn SteamService> {
    Arc::new(service::SteamSvc::new(ctx.clone(), config))
}
