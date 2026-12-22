// SPDX-License-Identifier: GPL-2.0-or-later
//! [`SteamSvc`]: M3's [`SteamService`].
//!
//! It answers the routed broker methods (L2 first where the spec says so, L0 otherwise, same
//! result shapes), keeps the Steam context (running apps, focus, Home's shortcut, locale),
//! drives the shim link and L3, and applies the §4 rules that belong to the shim: the debug flag
//! follows `layers.l2`, the crash breaker turns `layers.l3`, then `layers.l2` off after early
//! reloads or exits and suspends the plugin whose `steam.call` was last in flight, and L2/L3 health is
//! reported through [`HostCtx::set_layer_health`].
//!
//! Background work (started in [`Component::start`], stopped in [`Component::shutdown`]): the
//! L0 running-app scan, a bus listener (settings, plugin changes), and the CDP link's poll loop.
//! No lock is held across an `.await`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Value};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use bathys_proto::api::{
    DialogAnswerParams, L3Health, L3Point, LayerHealth, LinkOpenParams, LookOff, MenuRunParams, PointHealth,
    RestartTracker, SteamHealth, SurfaceCloseParams, SurfaceOpenParams, UiEventParams, UiSettingParams,
};
use bathys_proto::callable::{scrub_result, ArgType, Kind, L2Contract};
use bathys_proto::layers::LayerState;
use bathys_proto::rpc::broker::{self as b, limits, methods, CurrentApp, GamefilesRoot};
use bathys_proto::rpc::{HostEvent, SteamCallbackParams};
use bathys_proto::shim::{
    op_names, push_names, HelloParams, InternalOp, L3HealthParams, L3Mount, L3Mounts, MountPoint, ShimEventParams,
    UiPaint,
};
use bathys_steam::Steam;

use crate::ctx::HostCtx;
use crate::events::{Event, HostUiSource, Received};
use crate::steam::apps::{self, HomeIds, Known};
use crate::steam::cdp::{
    CdpLink, CdpLinkConfig, InjectionInfo, L3Start, LinkEvents, LinkKind, LinkStatus, LostReason, PackTaken,
};
use crate::steam::context::{Change, Source, Tracker};
use crate::steam::files::{self, FindQuery, RangeRead, ReadRule};
use crate::steam::shim::{ShimLink, ShimRequest};
use crate::steam::store::StorePage;
use crate::steam::{
    artwork, callable, flag, l3, launchopts, registrations, restart, session, SteamConfig, SteamHealthReport,
    SteamService,
};
use crate::steam::{movies, storage, texts};
use crate::supervisor::DialogTarget;
use crate::types::PluginCtx;
use crate::types::{
    internal, rpc_err, AppCtx, AppId, CallCtx, ConnId, ErrorCode, FocusCtx, Layer, Locale, Permission, PluginId,
    RpcResult, RpcResultExt, SurfaceKind,
};
use crate::Component;
use bathys_proto::api::{DialogKind, DialogOpenPush};
use bathys_proto::manifest::MediaGroups;

/// The L3 runtime state.
#[derive(Debug, Default)]
struct L3State {
    /// The anchor pack shim-l3 takes from the packs it was given at load (kept for the
    /// injection; `None` until a load, or when the packs name more than one id).
    pack: Option<l3::AnchorPack>,
    /// The injection shim-l3 was loaded into.
    loaded_for: Option<u64>,
    /// The injection shim-l3 is being loaded into (its self-tests may report before the
    /// evaluation returns).
    loading: Option<u64>,
    /// Why L3 cannot run now.
    blocked: Option<String>,
    /// Point self-tests of the current shim-l3 load.
    points: HashMap<L3Point, PointHealth>,
    /// The last `l3.mounts` pushed (`None`: none since the injection).
    pushed: Option<Vec<L3Mount>>,
    /// Instances the current injection opened: (plugin, kind, id, inst).
    opened: HashSet<(PluginId, SurfaceKind, String, u64)>,
    /// `copy.done` of the current injection in the last second (§8.2: at most
    /// [`bathys_proto::api::COPY_DONE_PER_SECOND`]).
    copies: VecDeque<Instant>,
}

impl L3State {
    /// Is the `elements` point healthy (§7.3), so that a plugin with the element look gets element trees?
    fn elements_ok(&self) -> bool {
        let ok = |p| self.points.get(&p).map(|h: &PointHealth| h.ok);
        ok(L3Point::Elements) == Some(true) && ok(L3Point::Resolver) != Some(false)
    }
}

#[derive(Debug)]
struct State {
    tracker: Tracker,
    home: HomeIds,
    own_shortcuts: BTreeSet<u32>,
    noted_home: Option<u32>,
    locale: Locale,
    build: Option<String>,
    hello: Option<HelloParams>,
    contract: Option<Arc<L2Contract>>,
    inj: Option<InjectionInfo>,
    injected_at: Option<Instant>,
    breaker: VecDeque<Instant>,
    in_flight: HashMap<u64, (PluginId, Instant)>,
    last_call: Option<(PluginId, Instant)>,
    call_seq: u64,
    l3: L3State,
    /// Plugins whose element look the frame backstop turned off, with that frame in ms (§6.8 rule 15): until
    /// hostd restarts, whatever injection comes.
    look_off: BTreeMap<PluginId, u32>,
    regs: registrations::Registrations,
    /// The home suggestion (`steam.home.suggest`): the plugin, the game and its line; the last one set wins.
    home_pick: Option<(PluginId, AppId, String)>,
}

/// The Steam service.
pub struct SteamSvc {
    inner: Arc<Svc>,
}

impl std::fmt::Debug for SteamSvc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamSvc").finish_non_exhaustive()
    }
}

struct Svc {
    ctx: HostCtx,
    cfg: SteamConfig,
    steam: Steam,
    link: Arc<dyn ShimLink>,
    cdp: Option<CdpLink>,
    /// The store-page point (§7.4).
    store: Option<StorePage>,
    st: Mutex<State>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// One launch-options write at a time.
    lo_lock: tokio::sync::Mutex<()>,
    /// Host media groups (`media.get` refuses `@steam-media`, which shim-l3 loads itself).
    media_groups: MediaGroups,
    /// This service (the L3 load runs as its own task).
    me: Weak<Svc>,
}

fn lock(m: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn layer(state: LayerState, reason: Option<String>) -> LayerHealth {
    LayerHealth { state, reason }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> RpcResult<T> + Send + 'static) -> RpcResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| internal(format!("a Steam file task failed: {e}")))?
}

fn to_value<T: serde::Serialize>(v: &T) -> RpcResult<Value> {
    serde_json::to_value(v).map_err(|e| internal(e.to_string()))
}

/// The media group shim-l3 loads directly inside Steam.
const STEAM_MEDIA_GROUP: &str = "@steam-media";
/// How long hostd waits for Steam's name of a game, or to be told of its new artwork.
const APP_NAME_TIMEOUT: Duration = Duration::from_secs(1);

/// `media-groups.json`, else the built-in groups.
fn load_media_groups(paths: &bathys_proto::paths::Paths) -> MediaGroups {
    let parsed = crate::util::fs::read_limited(&paths.media_groups_file(), 256 * 1024)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .map(|t| MediaGroups::parse(&t));
    match parsed {
        Some(Ok(g)) => g,
        Some(Err(_)) => {
            tracing::error!("media-groups.json is invalid; using the built-in groups");
            MediaGroups::builtin()
        }
        None => MediaGroups::builtin(),
    }
}

/// Does `v` hold one of `home`'s app ids anywhere, as a number or a decimal string (a 64-bit game id by its upper
/// half)? Steam's callbacks then tell of Home (§8.3).
fn names_home(v: &Value, home: &HomeIds) -> bool {
    let id = |n: u64| home.is_home(u32::try_from(n).unwrap_or((n >> 32) as u32));
    match v {
        Value::Number(n) => n.as_u64().is_some_and(id),
        Value::String(s) => s.parse().is_ok_and(id),
        Value::Array(a) => a.iter().any(|v| names_home(v, home)),
        Value::Object(o) => o.values().any(|v| names_home(v, home)),
        _ => false,
    }
}

/// The service's link for one plugin's `steam.call` / `steam.store.get`: records the request
/// as in flight (and as the plugin's last shim request) while it is with the shim.
struct BlameLink<'a> {
    svc: &'a Svc,
    plugin: &'a PluginId,
}

/// Removes an in-flight entry when the request ends (or its future is dropped).
struct InFlight<'a> {
    svc: &'a Svc,
    seq: u64,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        lock(&self.svc.st).in_flight.remove(&self.seq);
    }
}

#[async_trait]
impl ShimLink for BlameLink<'_> {
    fn connected(&self) -> bool {
        self.svc.link.connected()
    }

    fn contract(&self) -> Option<bathys_proto::shim::ShimContract> {
        self.svc.link.contract()
    }

    async fn request(&self, req: crate::steam::shim::ShimRequest, timeout: Duration) -> RpcResult<Value> {
        let seq = {
            let mut st = lock(&self.svc.st);
            st.call_seq += 1;
            let seq = st.call_seq;
            let now = Instant::now();
            st.in_flight.insert(seq, (self.plugin.clone(), now));
            st.last_call = Some((self.plugin.clone(), now));
            seq
        };
        let _guard = InFlight { svc: self.svc, seq };
        self.svc.link.request(req, timeout).await
    }

    fn push(&self, push: &bathys_proto::api::Push) -> bool {
        self.svc.link.push(push)
    }

    fn cdp_health(&self) -> bathys_proto::api::CdpHealth {
        self.svc.link.cdp_health()
    }
}

impl SteamSvc {
    /// A service over `ctx`.
    pub fn new(ctx: HostCtx, cfg: SteamConfig) -> SteamSvc {
        let steam = Steam::new(cfg.l0.clone());
        let link_cfg = CdpLinkConfig {
            kind: LinkKind::SteamUi,
            host: cfg.cdp_host.clone(),
            port: cfg.cdp_port,
            listener: cfg.listener.clone(),
            shim_js: cfg.shim_js.clone(),
            poll: cfg.timing.cdp_poll,
            request_timeout: cfg.timing.internal_timeout,
            hello_timeout: cfg.timing.hello_timeout,
            early: cfg.timing.breaker_early,
            steam_age: cfg.timing.breaker_steam_uptime,
            steam: steam.clone(),
        };
        let cdp = cfg.link_override.is_none().then(|| CdpLink::new(ctx.clone(), link_cfg.clone()));
        let store = cfg.link_override.is_none().then(|| {
            let store_cfg = CdpLinkConfig { kind: LinkKind::StorePage, shim_js: cfg.shim_store_js.clone(), ..link_cfg };
            StorePage::new(ctx.clone(), store_cfg)
        });
        let link: Arc<dyn ShimLink> = match (&cfg.link_override, &cdp) {
            (Some(l), _) => l.clone(),
            (None, Some(c)) => Arc::new(c.clone()),
            (None, None) => unreachable!("a link is built when there is no override"),
        };
        let ctx_paths = ctx.paths().clone();
        let inner = Arc::new_cyclic(|me| Svc {
            st: Mutex::new(State {
                tracker: Tracker::default(),
                home: HomeIds::default(),
                own_shortcuts: BTreeSet::new(),
                noted_home: None,
                locale: Locale::default(),
                build: None,
                hello: None,
                contract: None,
                inj: None,
                injected_at: None,
                breaker: VecDeque::new(),
                in_flight: HashMap::new(),
                last_call: None,
                call_seq: 0,
                l3: L3State::default(),
                look_off: BTreeMap::new(),
                regs: registrations::Registrations::default(),
                home_pick: None,
            }),
            ctx,
            cfg,
            steam,
            link,
            cdp,
            store,
            tasks: Mutex::new(Vec::new()),
            lo_lock: tokio::sync::Mutex::new(()),
            media_groups: load_media_groups(&ctx_paths),
            me: me.clone(),
        });
        if let Some(c) = &inner.cdp {
            let as_events: Arc<dyn LinkEvents> = inner.clone();
            c.set_events(Arc::downgrade(&as_events));
        }
        SteamSvc { inner }
    }

    /// The CDP link (tests).
    pub fn cdp(&self) -> Option<&CdpLink> {
        self.inner.cdp.as_ref()
    }
}

impl Svc {
    // --- context --------------------------------------------------------------------------

    fn home(&self) -> HomeIds {
        lock(&self.st).home.clone()
    }

    fn recompute_home(&self) {
        let recorded = self.ctx.state().read(|d| d.home_appid());
        let mut st = lock(&self.st);
        let mut ids: BTreeSet<u32> = st.own_shortcuts.clone();
        ids.extend(recorded.map(|a| a.0));
        ids.extend(st.noted_home);
        let home = HomeIds(ids);
        if home != st.home {
            st.home = home.clone();
            let before = st.tracker.running();
            st.tracker.forget_home(&home);
            let after = st.tracker.running();
            drop(st);
            if before != after {
                self.emit_running(after);
            }
        }
    }

    /// The running games (never Home) with their names, for the restart rule's dialog.
    async fn running_named(&self) -> Vec<(AppId, String)> {
        let home = self.home();
        let ids = if lock(&self.st).tracker.source() == Source::L2 {
            lock(&self.st).tracker.running()
        } else {
            self.scan().await.into_iter().map(|(a, _)| a).filter(|a| *a != 0 && !home.is_home(*a)).map(AppId).collect()
        };
        let mut running = Vec::new();
        for a in ids {
            let name = apps::lookup(&self.steam, a, &home).await.map(|k| k.name().to_owned()).unwrap_or_default();
            running.push((a, name));
        }
        running
    }

    async fn scan(&self) -> Vec<(u32, u64)> {
        let steam = self.steam.clone();
        tokio::task::spawn_blocking(move || {
            steam.proc().running_games().into_iter().map(|g| (g.appid, g.start_time)).collect()
        })
        .await
        .unwrap_or_default()
    }

    fn emit_running(&self, appids: Vec<AppId>) {
        self.ctx.emit(Event::Plugin(HostEvent::AppsRunning { appids: appids.clone() }));
        self.ctx.emit(Event::RunningApps { appids });
    }

    /// Emit the events for `changes` (and the running set and focus when they changed).
    fn emit_changes(&self, changes: Vec<Change>, focus_before: FocusCtx) {
        for c in &changes {
            let ev = match c {
                Change::Started(a) => HostEvent::AppStarted { appid: *a },
                Change::Stopped(a) => HostEvent::AppStopped { appid: *a },
            };
            self.ctx.emit(Event::Plugin(ev));
        }
        let (running, focus) = {
            let st = lock(&self.st);
            (st.tracker.running(), st.tracker.focus())
        };
        if !changes.is_empty() {
            self.emit_running(running);
        }
        if focus != focus_before {
            self.ctx.emit(Event::FocusChanged { ctx: focus });
        }
    }

    async fn poll_apps(&self) {
        if lock(&self.st).tracker.source() == Source::L2 {
            return;
        }
        let scan = self.scan().await;
        let (changes, before) = {
            let mut st = lock(&self.st);
            let before = st.tracker.focus();
            let home = st.home.clone();
            (st.tracker.apply_scan(&scan, &home), before)
        };
        if changes.iter().any(|c| matches!(c, Change::Started(a) if bathys_steam::shortcuts::is_shortcut_appid(a.0))) {
            self.refresh_own_shortcuts().await;
        }
        self.emit_changes(changes, before);
    }

    /// Home's shortcut is gamescope's focused app: host UI covers the game (§5.3 looks are
    /// suspended while Home has focus). Without a gamescope `DISPLAY` nothing is focused.
    async fn poll_home_focus(&self) {
        let display = self.ctx.gamescope_env().into_iter().find(|(k, _)| *k == "DISPLAY").map(|(_, v)| v);
        let focused = self.cfg.focus_source.focused_app(display).await;
        let home = self.home();
        self.ctx.set_host_ui(HostUiSource::Home, focused.is_some_and(|a| home.is_home(a)));
    }

    async fn refresh_own_shortcuts(&self) {
        let own = apps::own_shortcut_ids(&self.steam).await;
        lock(&self.st).own_shortcuts = own;
        self.recompute_home();
    }

    async fn refresh_locale_and_build(&self) {
        let steam = self.steam.clone();
        let (locale, build) = tokio::task::spawn_blocking(move || {
            let root = steam.root().ok();
            let lang = root.as_ref().and_then(|r| apps::steam_language(steam.home(), r));
            let bcp47 = lang
                .as_deref()
                .and_then(apps::bcp47_for_steam)
                .map(str::to_owned)
                .or_else(|| {
                    ["LC_ALL", "LC_MESSAGES", "LANG"]
                        .iter()
                        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
                        .and_then(|v| apps::bcp47_from_posix(&v))
                })
                .unwrap_or_else(|| "en".into());
            (Locale { bcp47, steam_language: lang }, root.as_ref().and_then(apps::clstamp))
        })
        .await
        .unwrap_or_default();
        let mut st = lock(&self.st);
        st.locale = locale;
        st.build = build;
    }

    async fn is_running(&self, appid: AppId) -> bool {
        if lock(&self.st).tracker.source() == Source::L2 {
            return lock(&self.st).tracker.is_running(appid.0);
        }
        self.scan().await.iter().any(|(a, _)| *a == appid.0)
    }

    // --- layers ---------------------------------------------------------------------------

    /// The §5.2 app ctx, with Steam's name for a game never installed here.
    async fn app_ctx(&self, appid: AppId) -> RpcResult<AppCtx> {
        let mut ctx = apps::app_ctx(&self.steam, appid, &self.home()).await?;
        // Only Steam knows the name of a game never installed here; without its answer the name stays empty.
        if ctx.name.is_empty() && self.l2_healthy() {
            let req = ShimRequest::Internal { op: InternalOp::AppName, appid, text: None };
            match self.link.request(req, self.cfg.timing.internal_timeout.min(APP_NAME_TIMEOUT)).await {
                Ok(v) => {
                    ctx.name =
                        v["name"].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(256).collect()
                }
                Err(e) => tracing::debug!(appid = appid.0, error = ?e, "Steam gave no app name"),
            }
        }
        Ok(ctx)
    }

    /// `steam.apps.library` (§5.3): a page of the user's games as Steam's client holds them, after `after`.
    async fn library(&self, after: Option<AppId>, home: &HomeIds) -> RpcResult<b::LibraryPage> {
        if !self.l2_healthy() {
            return Err(rpc_err(
                ErrorCode::Enotsup,
                "the library is read in Steam, which Bathysphere cannot reach now",
            ));
        }
        let Some(from) = after.map_or(Some(1), |a| a.0.checked_add(1)) else { return Ok(b::LibraryPage::default()) };
        let req = ShimRequest::Internal { op: InternalOp::LibraryRead, appid: AppId(from), text: None };
        let v = self.link.request(req, self.cfg.timing.internal_timeout).await?;
        let bad = |e: String| rpc_err(ErrorCode::Einternal, format!("Steam's library: {e}"));
        let mut page: b::LibraryPage = serde_json::from_value(v).map_err(|e| bad(e.to_string()))?;
        b::Validate::validate(&page).map_err(|e| bad(e.message))?;
        // A next page only after a full one, from its last game: no answer can make a reader go round.
        let full = page.games.len() == b::LIBRARY_PAGE_GAMES;
        if page.games.first().is_some_and(|g| g.appid.0 < from)
            || page.next != page.games.last().map(|g| g.appid).filter(|_| full)
        {
            return Err(bad("a page other than the one asked for".into()));
        }
        page.games.retain(|g| !home.is_home(g.appid.0) && !bathys_steam::shortcuts::is_shortcut_appid(g.appid.0));
        Ok(page)
    }

    /// May the plugin set artwork for `appid` (§5.3)? A game installed here or, for one that may see the library, any
    /// Steam knows; else `ENOENT`, also for Home.
    async fn known(&self, plugin: &crate::types::PluginCtx, appid: AppId) -> RpcResult<()> {
        let ctx = self.app_ctx(appid).await?;
        match ctx.installed || (plugin.has(Permission::SteamAppsRead) && !ctx.name.is_empty()) {
            true => Ok(()),
            false => Err(rpc_err(ErrorCode::Enoent, format!("app {appid} is not known on this device"))),
        }
    }

    /// The `kind` folders of every library.
    async fn storage_dirs(&self, kind: b::StorageKind) -> RpcResult<Vec<std::path::PathBuf>> {
        let root = self.steam.root().rpc()?;
        let libs = blocking(move || {
            let folders = bathys_steam::library::library_folders(&root).map_err(|e| internal(e.to_string()))?;
            Ok(folders.into_iter().filter(|f| f.available).map(|f| f.path).collect::<Vec<_>>())
        })
        .await?;
        Ok(storage::dirs(&libs, kind))
    }

    /// `steam.storage.clear` (§5.3): the apps' folders, after the user confirmed in a host dialog.
    async fn storage_clear(&self, plugin: &PluginCtx, sp: b::StorageClearParams) -> RpcResult<b::StorageCleared> {
        let running = || async { self.running_named().await.into_iter().map(|(a, _)| a).collect::<Vec<_>>() };
        let busy = |now: Vec<AppId>| sp.appids.iter().find(|a| now.contains(a)).copied();
        if let Some(a) = busy(running().await) {
            return Err(rpc_err(ErrorCode::Ebusy, format!("app {a} is running")));
        }
        let dirs = self.storage_dirs(sp.kind).await?;
        let home = self.home();
        let all = {
            let d = dirs.clone();
            blocking(move || storage::usage(&d, |a| home.is_home(a))).await?
        };
        let mut lines = Vec::new();
        let mut bytes = 0;
        for a in &sp.appids {
            let s = all
                .iter()
                .find(|s| s.appid == *a)
                .ok_or_else(|| rpc_err(ErrorCode::Enoent, format!("app {a} has no folder there")))?;
            let name = self.app_ctx(*a).await.map(|c| c.name).unwrap_or_default();
            let name = if name.is_empty() { format!("App {a}") } else { name };
            if lines.len() < 20 {
                lines.push(format!("{name}: {}", storage::human(s.bytes)));
            }
            bytes += s.bytes;
        }
        if sp.appids.len() > 20 {
            lines.push(format!("and {} more", sp.appids.len() - 20));
        }
        let (title, what, warning) = match sp.kind {
            b::StorageKind::ShaderCache => {
                ("Delete shader cache?", "shader cache", " Steam builds it again when they run.")
            }
            b::StorageKind::CompatData => (
                "Delete game data?",
                "Proton data",
                " Games may keep saves and settings here that are not in Steam Cloud.",
            ),
        };
        let games = if sp.appids.len() == 1 { "1 game".to_owned() } else { format!("{} games", sp.appids.len()) };
        let dialog = DialogOpenPush {
            dialog_id: String::new(),
            plugin: plugin.id.clone(),
            plugin_name: plugin.manifest.name.clone(),
            kind: DialogKind::Confirm,
            over: None,
            title: title.into(),
            body: Some(format!(
                "{} will delete the {what} of {games}, {}.{warning}",
                plugin.manifest.name,
                storage::human(bytes)
            )),
            lines: Some(lines),
            ok: Some("Delete".into()),
            cancel: None,
            destructive: Some(true),
            url: None,
            domain: None,
            knob: None,
            confirm: Some(true),
            prompt: None,
        };
        let svc = self.ctx.svc();
        let conn = svc
            .supervisor
            .dialog_target(&plugin.id, DialogTarget::AnyRenderer)
            .ok_or_else(|| rpc_err(ErrorCode::Einval, "the plugin is not shown anywhere to ask"))?;
        if svc.dialogs.show(conn, dialog).await? != Some(true) {
            return Ok(b::StorageCleared { appids: Vec::new(), bytes: 0 });
        }
        // The dialog may have been open a while: a game started since is not touched.
        if let Some(a) = busy(running().await) {
            return Err(rpc_err(ErrorCode::Ebusy, format!("app {a} started while the dialog was open")));
        }
        let ids: Vec<u32> = sp.appids.iter().map(|a| a.0).collect();
        blocking(move || storage::clear(&dirs, &ids)).await?;
        Ok(b::StorageCleared { appids: sp.appids, bytes })
    }

    /// Steam shows changed artwork at once when the shim says so, else from its next start.
    async fn artwork_changed(&self, appid: AppId) {
        // An unreadable logo position is left alone.
        let logo = artwork::logo_position(&self.steam, appid.0).await;
        if let (true, Ok(text)) = (self.l2_healthy(), logo) {
            let req = ShimRequest::Internal { op: InternalOp::AppArtworkChanged, appid, text };
            if let Err(e) = self.link.request(req, self.cfg.timing.internal_timeout.min(APP_NAME_TIMEOUT)).await {
                tracing::debug!(appid = appid.0, error = ?e, "Steam was not told of new artwork");
            }
        }
    }

    fn l2_healthy(&self) -> bool {
        self.ctx.layer_switched_on(Layer::L2)
            && self.link.connected()
            && matches!(self.ctx.layer_health().l2.state, LayerState::Ok | LayerState::Degraded)
    }

    fn refresh_l2_health(&self) {
        if !self.ctx.layer_switched_on(Layer::L2) {
            self.ctx.set_layer_health(Layer::L2, layer(LayerState::Off, None));
            return;
        }
        let contract_line = |c: Option<bathys_proto::shim::ShimContract>| match c {
            Some(c) => match contract_reason(&c) {
                None => layer(LayerState::Ok, None),
                Some(r) => layer(LayerState::Degraded, Some(r)),
            },
            None => layer(LayerState::Unavailable, Some("the shim has not said hello".into())),
        };
        let h = match &self.cdp {
            None => {
                if self.link.connected() {
                    contract_line(self.link.contract())
                } else {
                    layer(LayerState::Unavailable, Some("the shim is not connected".into()))
                }
            }
            Some(c) => {
                let flag_present = flag::health(&self.steam.debug_flag(), false).present;
                match c.status() {
                    LinkStatus::Ready => contract_line(self.link.contract()),
                    LinkStatus::Disabled if self.cfg.cdp_port == 0 => {
                        layer(LayerState::Unavailable, Some("no DevTools port".into()))
                    }
                    LinkStatus::Disabled => layer(LayerState::Unavailable, Some("connecting to Steam".into())),
                    LinkStatus::NoBundle => {
                        layer(LayerState::Unavailable, Some("the shim bundle is not installed".into()))
                    }
                    LinkStatus::Closed if !flag_present => layer(
                        LayerState::Unavailable,
                        Some("Steam's debug port is off; the debug flag is missing".into()),
                    ),
                    LinkStatus::Closed => layer(
                        LayerState::Unavailable,
                        Some("Steam's debug port is closed: restart Steam to turn it on".into()),
                    ),
                    LinkStatus::Foreign => layer(
                        LayerState::Unavailable,
                        Some("the DevTools port belongs to another program; not connecting".into()),
                    ),
                    LinkStatus::Unreachable => {
                        layer(LayerState::Unavailable, Some("Steam's DevTools endpoint does not answer".into()))
                    }
                    LinkStatus::NoTarget { .. } => {
                        layer(LayerState::Unavailable, Some("cdp: no unique SharedJSContext target".into()))
                    }
                    LinkStatus::WaitingHello => layer(LayerState::Unavailable, Some("waiting for the shim".into())),
                    LinkStatus::Failed(why) => layer(LayerState::Unavailable, Some(format!("injection failed: {why}"))),
                }
            }
        };
        self.ctx.set_layer_health(Layer::L2, h);
    }

    fn refresh_l3_health(&self) {
        if !self.ctx.layer_switched_on(Layer::L3) {
            self.ctx.set_layer_health(Layer::L3, layer(LayerState::Off, None));
            return;
        }
        let st = lock(&self.st);
        let h = if st.inj.is_none() || !self.link.connected() {
            layer(LayerState::Unavailable, Some("needs L2 (the shim)".into()))
        } else if let Some(why) = &st.l3.blocked {
            layer(LayerState::Unavailable, Some(why.clone()))
        } else if st.l3.loaded_for != st.inj.map(|i| i.n) {
            layer(LayerState::Unavailable, Some("loading shim-l3".into()))
        } else {
            match l3::points_state(&st.l3.points) {
                None => layer(LayerState::Unavailable, Some("waiting for the L3 self-tests".into())),
                Some((false, why)) => layer(LayerState::Unavailable, why),
                Some((true, None)) => layer(LayerState::Ok, None),
                Some((true, why)) => layer(LayerState::Degraded, why),
            }
        };
        drop(st);
        self.ctx.set_layer_health(Layer::L3, h);
    }

    /// Load shim-l3 when L3 is on and possible; push `l3.mounts`; update L3 health.
    async fn refresh_l3(&self) {
        let inj = lock(&self.st).inj.filter(|_| self.link.connected());
        let Some(inj) = inj.filter(|_| self.ctx.layer_switched_on(Layer::L3)) else {
            self.push_mounts(Vec::new());
            {
                let mut st = lock(&self.st);
                st.l3.blocked = None;
                st.l3.points.clear();
            }
            self.refresh_l3_health();
            return;
        };
        // shim-l3 is loaded once per injection, in its own task: a slow load (polls and a retry
        // can take most of a minute) must not hold up the bus or the link.
        let (hello, build, start) = {
            let mut st = lock(&self.st);
            let busy = st.l3.loaded_for == Some(inj.n) || st.l3.loading == Some(inj.n);
            if !busy {
                st.l3.loading = Some(inj.n);
            }
            (st.hello.clone(), st.build.clone(), !busy)
        };
        if start {
            if let Some(me) = self.me.upgrade() {
                tokio::spawn(async move { me.load_l3(inj, hello, build).await });
            }
        }
        self.recompute_mounts();
        self.refresh_l3_health();
    }

    /// One L3 load for injection `inj` (started by [`Svc::refresh_l3`]).
    async fn load_l3(&self, inj: InjectionInfo, hello: Option<HelloParams>, build: Option<String>) {
        let r = self.try_load_l3(inj, hello, build).await;
        {
            let mut st = lock(&self.st);
            // The injection may have ended meanwhile (its L3 state is then reset).
            if st.l3.loading == Some(inj.n) {
                st.l3.loading = None;
                match r {
                    Ok(pack) => {
                        st.l3.pack = pack;
                        st.l3.loaded_for = Some(inj.n);
                        st.l3.blocked = None;
                    }
                    Err(why) => {
                        st.l3.blocked = Some(why);
                        st.l3.points.clear();
                    }
                }
            }
        }
        self.recompute_mounts();
        self.refresh_l3_health();
    }

    async fn try_load_l3(
        &self,
        inj: InjectionInfo,
        hello: Option<HelloParams>,
        build: Option<String>,
    ) -> Result<Option<l3::AnchorPack>, String> {
        let hello = hello.ok_or("the shim has not said hello")?;
        let build = build.ok_or("Steam's build (steamui/changelist.txt) is unknown")?;
        if hello.steam_build != build {
            return Err("build mismatch".into());
        }
        let developer = self.ctx.settings().developer_mode.then(|| self.cfg.developer_l3_dir.clone());
        let release = self.cfg.l3_packs_dir.clone();
        let (b2, bundler) = (build.clone(), hello.bundler);
        let packs = tokio::task::spawn_blocking(move || l3::select_packs(&release, developer.as_deref(), bundler, &b2))
            .await
            .unwrap_or_default();
        if packs.is_empty() {
            return Err(l3::no_pack_reason(bundler, &build));
        }
        let Some(cdp) = &self.cdp else { return Err("no CDP link".into()) };
        let path = self.cfg.shim_l3_js.clone();
        let bundle = tokio::task::spawn_blocking(move || crate::util::fs::read_limited(&path, 16 * 1024 * 1024))
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or("the shim-l3 bundle is not installed")?;
        let list: Vec<Value> = packs.iter().map(|p| p.json.clone()).collect();
        let boot = json!({"clstamp": build, "bundler": bundler, "pack": list});
        let t = &self.cfg.timing;
        // shim-l3 installs at most once per injection (the shim hands its port out once), so a
        // load that timed out is only retried while the shim says no port went out.
        let chosen = match cdp.load_l3(inj.n, &bundle, &boot, t.internal_timeout).await {
            Ok(start) => self.l3_started(cdp, inj, &start, &packs).await?,
            Err(e) if e.code == ErrorCode::Etimedout => {
                let until = Instant::now() + t.l3_poll_for;
                let mut attached = false;
                while Instant::now() < until && !attached {
                    tokio::time::sleep(t.l3_poll).await;
                    match cdp.l3_state(inj.n).await.as_deref() {
                        Ok("attached") => attached = true,
                        Ok("none") | Err(_) => {}
                        Ok(_) => return Err("the shim stopped".into()),
                    }
                }
                if attached {
                    // The start that timed out ran: it did not say which pack it took.
                    l3::chosen(&packs).cloned()
                } else {
                    tracing::warn!(injection = inj.n, "shim-l3 did not answer; loading it once more");
                    match cdp.load_l3(inj.n, &bundle, &boot, t.l3_retry_timeout).await {
                        Ok(start) => self.l3_started(cdp, inj, &start, &packs).await?,
                        Err(_) => return Err("shim-l3 did not load".into()),
                    }
                }
            }
            Err(e) => return Err(format!("shim-l3 did not load: {}", e.message)),
        };
        tracing::info!(injection = inj.n, pack = ?chosen.as_ref().map(l3::AnchorPack::label), "shim-l3 loaded");
        Ok(chosen)
    }

    /// shim-l3 answered `start`: started, or inert because the port already went out (an
    /// earlier start that timed out ran after all). Returns the pack it runs on, as it said
    /// (health names that one; a developer pack that shim-l3 refused is not it), or as
    /// [`l3::chosen`] guesses from the envelopes when it did not say.
    async fn l3_started(
        &self,
        cdp: &CdpLink,
        inj: InjectionInfo,
        start: &L3Start,
        packs: &[l3::AnchorPack],
    ) -> Result<Option<l3::AnchorPack>, String> {
        let status = start.status.as_str();
        if status == "inert: no port" && cdp.l3_state(inj.n).await.as_deref() == Ok("attached") {
            return Ok(l3::chosen(packs).cloned());
        }
        if status.starts_with("inert") {
            return Err(format!("shim-l3 did not start ({status})"));
        }
        Ok(match start.pack {
            PackTaken::Index(i) => packs.get(i).cloned(),
            PackTaken::None => None,
            PackTaken::Unknown => l3::chosen(packs).cloned(),
        })
    }

    /// The mounts of enabled, runnable plugins, minus paused points; pushed when changed.
    fn recompute_mounts(&self) {
        let active = {
            let st = lock(&self.st);
            st.l3.loaded_for.is_some() && st.l3.loaded_for == st.inj.map(|i| i.n) && st.l3.blocked.is_none()
        };
        if !active || !self.ctx.layer_switched_on(Layer::L3) {
            self.push_mounts(Vec::new());
            return;
        }
        let paused = l3::paused_points(&lock(&self.st).l3.points);
        let reg = self.ctx.svc().registry.clone();
        let mut points = Vec::new();
        let pick = lock(&self.st).home_pick.clone();
        for r in reg.list() {
            if r.enabled && r.revoked.is_none() && reg.runnable(&r.ctx.id).is_ok() {
                points.extend(l3::plugin_mounts(&r.ctx.manifest, &paused));
                if let Some((_, appid, text)) = pick.as_ref().filter(|(p, ..)| {
                    *p == r.ctx.id && r.ctx.has(Permission::SteamHome) && !paused.contains(&MountPoint::HomeSuggestion)
                }) {
                    let (plugin, plugin_name) = (r.ctx.id.clone(), r.ctx.manifest.name.clone());
                    points.push(L3Mount {
                        plugin,
                        plugin_name,
                        point: MountPoint::HomeSuggestion,
                        id: appid.to_string(),
                        title: text.clone(),
                        icon: None,
                    });
                }
            }
        }
        self.push_mounts(points);
    }

    fn push_mounts(&self, points: Vec<L3Mount>) {
        let changed = {
            let mut st = lock(&self.st);
            let prev = st.l3.pushed.as_ref();
            if prev == Some(&points) || (prev.is_none() && points.is_empty()) {
                false
            } else {
                st.l3.pushed = Some(points.clone());
                true
            }
        };
        if changed {
            let push = bathys_proto::api::Push::new(push_names::L3_MOUNTS, &L3Mounts { points: points.clone() });
            if !self.link.push(&push) {
                // Not connected: forget it, the next injection gets a fresh push.
                lock(&self.st).l3.pushed = None;
                return;
            }
            self.push_all_styles(false);
        }
    }

    /// §6.9 rule 5: each mounted plugin's checked CSS after each `l3.mounts` (a set that is not empty), and when the
    /// `elements` point becomes healthy (`all`: every set, an empty one too, since none was pushed while it was not).
    fn push_all_styles(&self, all: bool) {
        let mut plugins: Vec<PluginId> = lock(&self.st).l3.pushed.iter().flatten().map(|m| m.plugin.clone()).collect();
        plugins.dedup();
        for p in plugins {
            let sheets = self.ctx.svc().supervisor.styles(&p);
            if all || !sheets.is_empty() {
                self.push_styles(&p, sheets);
            }
        }
    }

    /// `styles {plugin, sheets}` (§6.9) to shim-l3, for a plugin of the latest `l3.mounts`, while the `elements` point
    /// is healthy.
    fn push_styles(&self, plugin: &PluginId, sheets: Vec<String>) {
        if let Some(store) = &self.store {
            store.push_styles(plugin, &sheets);
        }
        if self.plugin_mounted(plugin) && lock(&self.st).l3.elements_ok() {
            let p = bathys_proto::shim::StylesPush { plugin: plugin.clone(), sheets };
            self.link.push(&bathys_proto::api::Push::new(push_names::STYLES, &p));
        }
    }

    fn mounted(&self, plugin: &PluginId, point: MountPoint, id: &str) -> bool {
        lock(&self.st)
            .l3
            .pushed
            .as_ref()
            .is_some_and(|m| m.iter().any(|x| &x.plugin == plugin && x.point == point && x.id == id))
    }

    fn plugin_mounted(&self, plugin: &PluginId) -> bool {
        lock(&self.st).l3.pushed.as_ref().is_some_and(|m| m.iter().any(|x| &x.plugin == plugin))
    }

    // --- crash breaker --------------------------------------------------------------------

    async fn breaker(&self, lost_at_injection: Option<Instant>) {
        let (trip, plugin) = {
            let mut st = lock(&self.st);
            let now = Instant::now();
            st.breaker.push_back(now);
            let window = self.cfg.timing.breaker_window;
            while st.breaker.front().is_some_and(|t| now.duration_since(*t) > window) {
                st.breaker.pop_front();
            }
            let n = st.breaker.len();
            let trip = match n {
                0 | 1 => None,
                2 => Some(Layer::L3),
                _ => {
                    st.breaker.clear();
                    Some(Layer::L2)
                }
            };
            let since = lost_at_injection.unwrap_or(now);
            let plugin = st
                .in_flight
                .values()
                .max_by_key(|(_, t)| *t)
                .map(|(p, _)| p.clone())
                .or_else(|| st.last_call.as_ref().filter(|(_, t)| *t >= since).map(|(p, _)| p.clone()));
            (trip, plugin)
        };
        let Some(layer) = trip else { return };
        let key = if layer == Layer::L3 { "layers.l3" } else { "layers.l2" };
        tracing::warn!(
            layer = key,
            "crash breaker: Steam's UI reloaded shortly after injection; turning the layer off"
        );
        if let Err(e) = self.ctx.breaker_off(layer) {
            tracing::error!(code = e.code.as_str(), "crash breaker could not turn the layer off");
        }
        if let Some(p) = plugin {
            // §4: its Steam registrations end with its calls, so no new injection registers them again.
            let gone: Vec<u64> = {
                let mut st = lock(&self.st);
                let mine: Vec<u64> = st.regs.all().into_iter().filter(|(_, r)| r.plugin == p).map(|(h, _)| h).collect();
                mine.into_iter().filter(|h| st.regs.remove(&p, *h)).collect()
            };
            self.unregister_in_shim(gone);
            let r = self.ctx.state().update(|d| {
                d.file.shim_calls_suspended.insert(p.clone());
                Ok(())
            });
            if r.is_ok() {
                self.ctx.emit(Event::ShimCallsSuspended { plugin: p });
            }
        }
    }

    // --- shim renderer ops ----------------------------------------------------------------

    async fn shim_op(&self, inj: InjectionInfo, op: &str, p: Value) -> RpcResult<Value> {
        let svc = self.ctx.svc();
        let de = |p: Value| -> RpcResult<_> { Ok(p) };
        match op {
            op_names::SHIM_CALLBACK => {
                let cb = serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                self.callback(cb).await;
                Ok(json!({}))
            }
            op_names::SHIM_EVENT => {
                let e: ShimEventParams =
                    serde_json::from_value(de(p)?).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                self.shim_event(e);
                Ok(json!({}))
            }
            op_names::L3_HEALTH => {
                let h: L3HealthParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                self.l3_health(inj, h).await;
                Ok(json!({}))
            }
            op_names::SURFACE_OPEN => {
                let sp: SurfaceOpenParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                let point = l3::mount_point(sp.surface)
                    .ok_or_else(|| rpc_err(ErrorCode::Eperm, "panels are not drawn in Steam"))?;
                if !self.mounted(&sp.plugin, point, &sp.id) {
                    return Err(rpc_err(ErrorCode::Eperm, "not in the latest l3.mounts"));
                }
                let r = svc.supervisor.open_surface(inj.conn, &sp).await?;
                lock(&self.st).l3.opened.insert((sp.plugin.clone(), sp.surface, sp.id.clone(), r.inst));
                to_value(&r)
            }
            op_names::UI_LAYOUT => {
                let (plugin, l) = bathys_proto::shim::ui_layout(&p)?;
                svc.supervisor.layout(inj.conn, &plugin, l).map(|()| json!({}))
            }
            op_names::UI_PAINT => {
                let pp: UiPaint = serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                // the first slow frame wins; the plugin's later instances in Steam get §6 trees (§6.8 rule 15), once
                // the backstop turns looks off (until then it only reports)
                let slow = pp.slow_ms.filter(|_| !lock(&self.st).look_off.contains_key(&pp.plugin));
                svc.supervisor.paint(inj.conn, &pp, slow)?;
                if let Some(ms) = slow.filter(|_| crate::supervisor::elements::BACKSTOP_TURNS_OFF) {
                    lock(&self.st).look_off.entry(pp.plugin.clone()).or_insert(ms);
                    self.ctx.emit(Event::HealthChanged);
                }
                Ok(json!({}))
            }
            op_names::SURFACE_CLOSE => {
                let cp: SurfaceCloseParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                svc.supervisor.close_surface(inj.conn, &cp).await?;
                if let Some(inst) = cp.inst {
                    lock(&self.st).l3.opened.retain(|(pl, _, id, i)| !(pl == &cp.plugin && id == &cp.id && *i == inst));
                }
                Ok(json!({}))
            }
            op_names::UI_EVENT => {
                let ep: UiEventParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                svc.supervisor.ui_event(inj.conn, &ep).await.map(|()| json!({}))
            }
            op_names::UI_SETTING => {
                let sp: UiSettingParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                svc.supervisor.ui_setting(inj.conn, &sp).await.map(|()| json!({}))
            }
            op_names::LINK_OPEN => {
                let lp: LinkOpenParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                to_value(&svc.supervisor.link_open(inj.conn, &lp).await?)
            }
            op_names::MENU_RUN => {
                let mp: MenuRunParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                if !self.mounted(&mp.plugin, MountPoint::ContextMenu, &mp.id) {
                    return Err(rpc_err(ErrorCode::Eperm, "not in the latest l3.mounts"));
                }
                svc.supervisor.run_menu(inj.conn, &mp).await.map(|()| json!({}))
            }
            op_names::DIALOG_ANSWER => {
                let ap: DialogAnswerParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                svc.dialogs.answer(inj.conn, &ap).map(|()| json!({}))
            }
            op_names::MEDIA_GET => {
                let mp: bathys_proto::shim::MediaGetParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                if !self.plugin_mounted(&mp.plugin) {
                    return Err(rpc_err(ErrorCode::Eperm, "not a plugin of the latest l3.mounts"));
                }
                match bathys_proto::shim::media_ref(&mp.url)? {
                    bathys_proto::shim::MediaRef::Remote(u) => {
                        // shim-l3 loads `@steam-media` hosts itself (§6.4); hostd never fetches them for it.
                        let host = url::Url::parse(u).ok().and_then(|x| x.host_str().map(str::to_ascii_lowercase));
                        if host.is_some_and(|h| self.media_groups.contains(STEAM_MEDIA_GROUP, &h)) {
                            return Err(rpc_err(ErrorCode::Einval, "shim-l3 loads @steam-media images itself"));
                        }
                        if !svc.supervisor.delivered_media(&mp.plugin, &mp.url) {
                            return Err(rpc_err(ErrorCode::Eperm, "not in a tree delivered to Steam"));
                        }
                    }
                    bathys_proto::shim::MediaRef::DataRef(_) => {
                        if !svc.supervisor.delivered_media(&mp.plugin, &mp.url) {
                            return Err(rpc_err(ErrorCode::Eperm, "not in a tree delivered to Steam"));
                        }
                    }
                    bathys_proto::shim::MediaRef::Asset(_) => {}
                }
                let rec = svc.registry.get(&mp.plugin).ok_or_else(|| rpc_err(ErrorCode::Enoent, "no such plugin"))?;
                let img = svc.media.plugin_image(&rec.ctx, &mp.url).await?;
                to_value(&bathys_proto::shim::MediaGetResult {
                    mime: img.mime.to_owned(),
                    data: base64::engine::general_purpose::STANDARD.encode(&img.bytes),
                })
            }
            // shim-l3 copied the text of a host Copy button (D-COPY-PATH): plugins' clipboard
            // writes are refused for the next 60 s (§5.3), so none can replace what the user
            // is about to paste. Only for a plugin of the latest l3.mounts, 4 per second.
            op_names::COPY_DONE => {
                let cp: bathys_proto::api::CopyDoneParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                if !self.plugin_mounted(&cp.plugin) {
                    return Err(rpc_err(ErrorCode::Eperm, "not a plugin of the latest l3.mounts"));
                }
                {
                    let mut st = lock(&self.st);
                    let now = Instant::now();
                    let copies = &mut st.l3.copies;
                    while copies.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1)) {
                        copies.pop_front();
                    }
                    if copies.len() >= bathys_proto::api::COPY_DONE_PER_SECOND as usize {
                        return Err(rpc_err(ErrorCode::Erate, "at most 4 copy.done per second"));
                    }
                    copies.push_back(now);
                }
                svc.broker.note_host_copy();
                Ok(json!({}))
            }
            op_names::PLUGIN_INSTRUCTIONS => {
                let pp: bathys_proto::shim::PluginParams =
                    serde_json::from_value(p).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))?;
                if !self.plugin_mounted(&pp.plugin) {
                    return Err(rpc_err(ErrorCode::Eperm, "not a plugin of the latest l3.mounts"));
                }
                let rec = svc.registry.get(&pp.plugin).ok_or_else(|| rpc_err(ErrorCode::Enoent, "no such plugin"))?;
                let v: Vec<bathys_proto::api::InstructionView> =
                    rec.ctx.manifest.contributes.instructions.iter().map(Into::into).collect();
                to_value(&v)
            }
            other => Err(rpc_err(ErrorCode::Einval, format!("unknown shim op `{other}`"))),
        }
    }

    fn shim_event(&self, e: ShimEventParams) {
        let appid = e.payload.get("appid").and_then(Value::as_u64).and_then(|a| u32::try_from(a).ok()).unwrap_or(0);
        let mut st = lock(&self.st);
        let before = st.tracker.focus();
        let home = st.home.clone();
        let mut changes = Vec::new();
        let mut page = None;
        match e.name.as_str() {
            "app.started" => changes.extend(st.tracker.l2_started(appid, &home)),
            "app.stopped" => changes.extend(st.tracker.l2_stopped(appid)),
            "gamePage.opened" => {
                if st.tracker.source() == Source::L2 && st.tracker.game_page_opened(appid, &home) {
                    page = Some(AppId(appid));
                }
            }
            // Host-internal (§7.1): the route left that game page. The focus ctx falls back to
            // the running game and open instances re-render (the supervisor's 250 ms debounce);
            // plugins get no event.
            "gamePage.closed" => {
                st.tracker.game_page_closed(appid);
            }
            "steam.suspend" | "steam.resume" => {
                st.tracker.clear_game_page();
                drop(st);
                self.ctx.emit(Event::SteamSuspended { suspended: e.name == "steam.suspend" });
                let after = lock(&self.st).tracker.focus();
                if after != before {
                    self.ctx.emit(Event::FocusChanged { ctx: after });
                }
                return;
            }
            _ => {}
        }
        drop(st);
        if let Some(appid) = page {
            self.ctx.emit(Event::Plugin(HostEvent::GamePageOpened { appid }));
        }
        self.emit_changes(changes, before);
    }

    async fn l3_health(&self, inj: InjectionInfo, h: L3HealthParams) {
        let (close, changed, elements) = {
            let mut st = lock(&self.st);
            if st.l3.loaded_for != Some(inj.n) && st.l3.loading != Some(inj.n) {
                return;
            }
            let before = l3::paused_points(&st.l3.points);
            let elements_before = st.l3.elements_ok();
            st.l3.points.insert(h.point, PointHealth { point: h.point, ok: h.ok, reason: h.reason.clone() });
            let elements = (elements_before != st.l3.elements_ok()).then_some(!elements_before);
            let after = l3::paused_points(&st.l3.points);
            let newly: HashSet<MountPoint> = after.difference(&before).copied().collect();
            let close: Vec<(PluginId, SurfaceKind, String, u64)> = st
                .l3
                .opened
                .iter()
                .filter(|(_, k, _, _)| l3::mount_point(*k).is_some_and(|p| newly.contains(&p)))
                .cloned()
                .collect();
            for c in &close {
                st.l3.opened.remove(c);
            }
            (close, before != after, elements)
        };
        let sup = self.ctx.svc().supervisor.clone();
        let mut close: Vec<SurfaceCloseParams> = close
            .into_iter()
            .map(|(plugin, kind, id, inst)| SurfaceCloseParams { plugin, surface: kind.into(), id, inst: Some(inst) })
            .collect();
        // §5.2: the element-tree instances close when the point stops being healthy (shim-l3 opens them again).
        if elements == Some(false) {
            close.extend(sup.element_instances(inj.conn));
        }
        for p in close {
            let _ = sup.close_surface(inj.conn, &p).await;
            if let (Some(inst), Some(kind)) = (p.inst, p.surface.kind()) {
                lock(&self.st).l3.opened.remove(&(p.plugin, kind, p.id, inst));
            }
        }
        if elements == Some(true) {
            self.push_all_styles(true);
        }
        if changed {
            self.recompute_mounts();
        }
        self.refresh_l3_health();
        self.ctx.emit(Event::HealthChanged);
    }

    // --- broker methods -------------------------------------------------------------------

    async fn gamefiles_root(&self, appid: AppId, root: GamefilesRoot) -> RpcResult<(PathBuf, bool)> {
        let home = self.home();
        let (dir, prefix) = match (apps::lookup(&self.steam, appid, &home).await?, root) {
            (Known::App(a), GamefilesRoot::Install) => {
                (a.install_path.ok_or_else(|| rpc_err(ErrorCode::Enoent, "the app has no install folder"))?, false)
            }
            (Known::App(a), GamefilesRoot::Prefix) => {
                (a.library_path.join("steamapps/compatdata").join(appid.0.to_string()).join("pfx"), true)
            }
            (Known::Shortcut(_), GamefilesRoot::Install) => {
                return Err(rpc_err(ErrorCode::Enotsup, "non-Steam shortcuts have no install folder"))
            }
            (Known::Shortcut(_), GamefilesRoot::Prefix) => (
                self.steam.root().rpc()?.steamapps_dir().join("compatdata").join(appid.0.to_string()).join("pfx"),
                true,
            ),
        };
        if !dir.is_dir() {
            return Err(rpc_err(
                ErrorCode::Enoent,
                if prefix { "the app has no prefix" } else { "the install folder is missing" },
            ));
        }
        Ok((dir, prefix))
    }

    async fn current_app(&self) -> RpcResult<Option<CurrentApp>> {
        let home = self.home();
        let appid = if lock(&self.st).tracker.source() == Source::L2 {
            lock(&self.st).tracker.newest()
        } else {
            let steam = self.steam.clone();
            let games = tokio::task::spawn_blocking(move || steam.proc().running_games()).await.unwrap_or_default();
            games.into_iter().map(|g| g.appid).find(|a| *a != 0 && !home.is_home(*a)).map(AppId)
        };
        let appid = match appid {
            Some(a) => Some(a),
            None => {
                let display = self.ctx.gamescope_env().into_iter().find(|(k, _)| *k == "DISPLAY").map(|(_, v)| v);
                self.cfg.focus_source.focused_app(display).await.filter(|a| !home.is_home(*a)).map(AppId)
            }
        };
        let Some(appid) = appid else { return Ok(None) };
        let name = match apps::lookup(&self.steam, appid, &home).await {
            Ok(k) => k.name().to_owned(),
            Err(_) => String::new(),
        };
        Ok(Some(CurrentApp { appid, name }))
    }

    fn suspended(&self, plugin: &PluginId) -> bool {
        self.ctx.state().read(|d| d.file.shim_calls_suspended.contains(plugin))
    }

    fn contract(&self) -> Option<Arc<L2Contract>> {
        if self.cdp.is_none() {
            // A link override (tests): the compiled contract minus what its hello reported.
            let base = self.cfg.contract.clone()?;
            return Some(match self.link.contract() {
                Some(h) => Arc::new(callable::effective_contract(&base, &h)),
                None => base,
            });
        }
        lock(&self.st).contract.clone()
    }

    async fn shim_call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value> {
        let plugin = &call.plugin;
        let suspended = self.suspended(&plugin.id);
        let t = self.cfg.timing.call_timeout;
        // Only a request that reaches the shim can take Steam down: the crash breaker blames
        // the plugin whose request was last sent, not one refused by the allowlist.
        let link = BlameLink { svc: self, plugin: &plugin.id };
        if method == "steam.call" {
            let cp = b::parse_params::<methods::SteamCall>(p)?;
            let contract = self.contract();
            let svc = self.ctx.svc();
            let user_action = || {
                svc.supervisor.has_open_surface(&plugin.id)
                    || svc.broker.has_activation(&plugin.id, method, limits::STEAM_WRITE_ACTIVATION_MS)
            };
            let consented = self.ctx.state().read(|d| d.file.consented_api.contains_key(&plugin.id));
            let s = callable::Standing { suspended, consented, user_action: &user_action };
            let entry = callable::check(&self.cfg.callable, contract.as_deref(), plugin, s, &cp)?;
            // §7.2: an `appid` argument names an app of this device, never Home or Bathysphere's own shortcuts (§8.3).
            for (rule, v) in entry.args.iter().flatten().zip(cp.args.iter().flatten()) {
                if rule.ty == ArgType::Appid {
                    let appid = AppId(v.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or_default());
                    apps::lookup(&self.steam, appid, &self.home()).await?;
                }
            }
            match entry.kind {
                Kind::Register => self.register(call, &link, cp, t).await,
                _ => callable::steam_call(&link, cp, t).await,
            }
        } else if method == "steam.unregister" {
            let up = b::parse_params::<methods::SteamUnregister>(p)?;
            let ended = lock(&self.st).regs.remove(&plugin.id, up.handle);
            if ended {
                self.unregister_in_shim(vec![up.handle]);
            }
            Ok(json!({}))
        } else {
            let sp = b::parse_params::<methods::SteamStoreGet>(p)?;
            callable::store_get(&self.cfg.callable, &link, plugin, suspended, sp, t).await
        }
    }

    /// `steam.call` of a registration (§7.2): a new handle for the calling run, registered in the shim.
    async fn register(
        &self,
        call: &CallCtx,
        link: &BlameLink<'_>,
        cp: b::SteamCallParams,
        t: Duration,
    ) -> RpcResult<Value> {
        let (method, args) = (cp.method, cp.args.unwrap_or_default());
        let reg = registrations::Reg {
            plugin: call.plugin.id.clone(),
            run: call.run,
            method: method.clone(),
            args: args.clone(),
        };
        let handle = lock(&self.st).regs.add(reg)?;
        match link.request(ShimRequest::Register { handle, method, args }, t).await {
            Ok(_) => Ok(json!({ "handle": handle })),
            Err(e) => {
                lock(&self.st).regs.remove(&call.plugin.id, handle);
                self.unregister_in_shim(vec![handle]);
                Err(e)
            }
        }
    }

    /// Tell the shim the registrations `handles` ended (it unregisters from Steam what no one shares any more).
    fn unregister_in_shim(&self, handles: Vec<u64>) {
        let (Some(me), false) = (self.me.upgrade(), handles.is_empty()) else { return };
        tokio::spawn(async move {
            for handle in handles {
                let _ = me.link.request(ShimRequest::Unregister { handle }, me.cfg.timing.internal_timeout).await;
            }
        });
    }

    /// Queue a `shim.callback` for each registration it names (§7.2), unless it names Home (§8.3), and deliver what is
    /// due.
    async fn callback(&self, cb: bathys_proto::shim::ShimCallback) {
        let mut args = Value::Array(cb.args);
        if scrub_result(&mut args).is_err() {
            return;
        }
        let Value::Array(args) = args else { return };
        let home = self.home();
        if args.iter().any(|v| names_home(v, &home)) {
            return;
        }
        lock(&self.st).regs.push(&cb.handles, &args);
        self.deliver();
    }

    /// Deliver the callbacks due, each to its registration's run (a handle whose run ended meanwhile ends too), and
    /// wake up for the ones still waiting.
    fn deliver(&self) {
        let (out, wake) = lock(&self.st).regs.due(Instant::now());
        let sup = self.ctx.svc().supervisor.clone();
        let mut gone = Vec::new();
        for (handle, r, args) in out {
            let p = SteamCallbackParams { method: r.method, handle, args };
            if !sup.steam_callback(&r.plugin, r.run, p) && lock(&self.st).regs.remove(&r.plugin, handle) {
                gone.push(handle);
            }
        }
        self.unregister_in_shim(gone);
        if let Some(at) = wake {
            let me = self.me.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(at).await;
                if let Some(me) = me.upgrade() {
                    me.deliver();
                }
            });
        }
    }

    async fn call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value> {
        let plugin = &call.plugin;
        let home = self.home();
        match method {
            "steam.apps.list" => {
                let lp = b::parse_params::<methods::SteamAppsList>(p)?;
                let shortcuts = plugin.has(Permission::SteamShortcutsRead);
                to_value(&apps::list(&self.steam, lp.installed_only.unwrap_or(false), shortcuts, &home).await?)
            }
            "steam.apps.library" => {
                let lp = b::parse_params::<methods::SteamAppsLibrary>(p)?;
                // Its consent words name what it reads; those of an earlier revision did not (§5.3).
                if self.ctx.state().read(|d| d.file.consent_words.get(&plugin.id).copied())
                    < Some(bathys_proto::CONSENT_WORDS)
                {
                    return Err(rpc_err(ErrorCode::Eperm, "the plugin's consent did not name what the library read gives: an update or reinstall asks again"));
                }
                to_value(&self.library(lp.after, &home).await?)
            }
            "steam.home.suggest" => {
                let hp = b::parse_params::<methods::SteamHomeSuggest>(p)?;
                // A game of the library, which Steam can draw: never a non-Steam game or Home (§5.3).
                // Without steam.apps.read, only installed games: the answer must not tell the rest of the library.
                let ctx = self.app_ctx(hp.appid).await?;
                let known = ctx.installed || (plugin.has(Permission::SteamAppsRead) && !ctx.name.is_empty());
                if ctx.is_shortcut || !known {
                    return Err(rpc_err(ErrorCode::Enoent, format!("app {} is not a game of this library", hp.appid)));
                }
                lock(&self.st).home_pick = Some((plugin.id.clone(), hp.appid, hp.text));
                self.recompute_mounts();
                to_value(&b::Empty {})
            }
            "steam.home.clear" => {
                b::parse_params::<methods::SteamHomeClear>(p)?;
                let mine = {
                    let mut st = lock(&self.st);
                    let mine = st.home_pick.as_ref().is_some_and(|(p, ..)| *p == plugin.id);
                    if mine {
                        st.home_pick = None;
                    }
                    mine
                };
                if mine {
                    self.recompute_mounts();
                }
                to_value(&b::Empty {})
            }
            "steam.apps.details" => {
                let ap = b::parse_params::<methods::SteamAppsDetails>(p)?;
                match apps::details(&self.steam, ap.appid, plugin.has(Permission::SteamShortcutsRead), &home).await {
                    // A game never installed here: its name, when Steam knows it.
                    Err(e) if e.code == ErrorCode::Enoent => match self.app_ctx(ap.appid).await?.name {
                        name if name.is_empty() => Err(e),
                        name => to_value(&b::AppDetails {
                            appid: ap.appid,
                            name,
                            installed: false,
                            is_shortcut: false,
                            install_dir: None,
                            size_on_disk: None,
                            build_id: None,
                            last_updated: None,
                            compat_tool: None,
                            shortcut: None,
                        }),
                    },
                    r => to_value(&r?),
                }
            }
            "steam.apps.current" => to_value(&self.current_app().await?),
            "steam.texts.get" => {
                let tp = b::parse_params::<methods::SteamTextsGet>(p)?;
                let dir = self.steam.root().rpc()?.path.join("steamui/localization");
                let lang = lock(&self.st).locale.steam_language.clone().unwrap_or_else(|| "english".into());
                let texts = tokio::task::spawn_blocking(move || texts::pick(&tp.keys, &texts::texts(&dir, &lang)))
                    .await
                    .map_err(|e| rpc_err(ErrorCode::Einternal, e.to_string()))?;
                to_value(&b::SteamTexts { texts })
            }
            "steam.apps.launch" => {
                let ap = b::parse_params::<methods::SteamAppsLaunch>(p)?;
                if apps::lookup(&self.steam, ap.appid, &home).await?.is_shortcut() {
                    return Err(rpc_err(ErrorCode::Eperm, "non-Steam shortcuts are not launched by plugins"));
                }
                self.steam.launch(ap.appid.0).await.rpc()?;
                Ok(json!({}))
            }
            "steam.apps.launchOptions.get" => {
                let ap = b::parse_params::<methods::SteamAppsLaunchOptionsGet>(p)?;
                let t = self.cfg.timing.internal_timeout;
                to_value(
                    &launchopts::get(&self.steam, &*self.link, self.l2_healthy(), plugin, ap.appid, &home, t).await?,
                )
            }
            "steam.apps.launchOptions.set" => {
                let sp = b::parse_params::<methods::SteamAppsLaunchOptionsSet>(p)?;
                let _guard = self.lo_lock.lock().await;
                let sc = launchopts::SetContext {
                    l2_healthy: self.l2_healthy(),
                    running: self.is_running(sp.appid).await,
                    timeout: self.cfg.timing.internal_timeout,
                    readback: self.cfg.timing.readback,
                };
                to_value(
                    &launchopts::set(&self.steam, &*self.link, plugin, &self.cfg.launch_vars, &sp, &home, sc).await?,
                )
            }
            "steam.gamefiles.find" => {
                let fp = b::parse_params::<methods::SteamGamefilesFind>(p)?;
                let (root, prefix) = self.gamefiles_root(fp.appid, fp.root).await?;
                let q = FindQuery {
                    names: fp.names,
                    depth: fp.depth.unwrap_or(limits::GAMEFILES_MAX_DEPTH),
                    max: fp.max.unwrap_or(limits::GAMEFILES_MAX_ENTRIES),
                    prefix,
                    time_limit: Duration::from_millis(limits::GAMEFILES_FIND_TIME_LIMIT_MS),
                };
                to_value(&blocking(move || files::gamefiles_find(&root, &q)).await?)
            }
            "steam.gamefiles.stat" => {
                let gp = b::parse_params::<methods::SteamGamefilesStat>(p)?;
                let (root, prefix) = self.gamefiles_root(gp.appid, gp.root).await?;
                to_value(&blocking(move || files::gamefiles_stat(&root, &gp.path, prefix)).await?)
            }
            "steam.gamefiles.read" => {
                let rp = b::parse_params::<methods::SteamGamefilesRead>(p)?;
                let (root, prefix) = self.gamefiles_root(rp.appid, rp.root).await?;
                let rr = RangeRead {
                    offset: rp.offset.unwrap_or(0),
                    max_bytes: rp.max_bytes.unwrap_or(limits::GAMEFILES_READ_MAX_BYTES),
                    from_end: rp.from_end.unwrap_or(false),
                    encoding: rp.encoding.unwrap_or_default(),
                };
                to_value(&blocking(move || files::gamefiles_read(&root, &rp.path, prefix, rr)).await?)
            }
            "steam.gamefiles.fileVersion" => {
                let gp = b::parse_params::<methods::SteamGamefilesFileVersion>(p)?;
                let (root, prefix) = self.gamefiles_root(gp.appid, gp.root).await?;
                to_value(&blocking(move || files::gamefiles_file_version(&root, &gp.path, prefix)).await?)
            }
            "steam.user.current" => to_value(&apps::current_user(&self.steam).await?),
            "steam.artwork.set" => {
                let ap = b::parse_params::<methods::SteamArtworkSet>(p)?;
                let media = self.ctx.svc().media.clone();
                self.known(plugin, ap.appid).await?;
                artwork::set(&self.steam, self.ctx.paths(), media, plugin, &ap).await?;
                self.artwork_changed(ap.appid).await;
                Ok(json!({}))
            }
            "steam.artwork.reset" => {
                let ap = b::parse_params::<methods::SteamArtworkReset>(p)?;
                if artwork::reset(&self.steam, self.ctx.paths(), plugin, &ap).await? {
                    self.artwork_changed(ap.appid).await;
                }
                Ok(json!({}))
            }
            "steam.storage.usage" => {
                let sp = b::parse_params::<methods::SteamStorageUsage>(p)?;
                let dirs = self.storage_dirs(sp.kind).await?;
                let home = self.home();
                to_value(&b::StorageUsage { apps: blocking(move || storage::usage(&dirs, |a| home.is_home(a))).await? })
            }
            "steam.storage.clear" => {
                let sp = b::parse_params::<methods::SteamStorageClear>(p)?;
                to_value(&self.storage_clear(plugin, sp).await?)
            }
            "steam.movies.set" => {
                let mp = b::parse_params::<methods::SteamMoviesSet>(p)?;
                let (root, rel) = match mp.source() {
                    b::MovieSource::Asset(rel) => (plugin.package_dir.clone(), rel.to_owned()),
                    b::MovieSource::Files(rel) if plugin.has(Permission::FilesPlugin) => {
                        (self.ctx.paths().plugin_files_dir(&plugin.id), rel.to_owned())
                    }
                    b::MovieSource::Files(_) => {
                        return Err(rpc_err(ErrorCode::Eperm, "a movie from files/ needs `files.plugin`"))
                    }
                    b::MovieSource::DeckyRuntime(rel) => {
                        (self.ctx.paths().plugin_data_dir(&plugin.id).join("decky/runtime"), rel.to_owned())
                    }
                };
                let movies = self.steam.root().rpc()?.config_dir().join("uioverrides/movies");
                let backups = self.ctx.paths().plugin_data_dir(&plugin.id).join("movies-backup");
                blocking(move || {
                    let video = files::read_file_capped(&root, &rel, limits::MOVIE_MAX_BYTES, "the movie")?;
                    if !movies::is_webm(&video) {
                        return Err(rpc_err(ErrorCode::Einval, "the movie is not a webm video"));
                    }
                    movies::set(&movies, &backups, mp.movie, &video)
                })
                .await?;
                Ok(json!({}))
            }
            "steam.movies.reset" => {
                let mp = b::parse_params::<methods::SteamMoviesReset>(p)?;
                let movies = self.steam.root().rpc()?.config_dir().join("uioverrides/movies");
                let backups = self.ctx.paths().plugin_data_dir(&plugin.id).join("movies-backup");
                blocking(move || movies::reset(&movies, &backups, mp.movie)).await?;
                Ok(json!({}))
            }
            "steam.call" | "steam.store.get" | "steam.unregister" => self.shim_call(call, method, p).await,
            "fs.home.read" | "fs.home.stat" => {
                let (path, max, enc) = if method == "fs.home.stat" {
                    (b::parse_params::<methods::FsHomeStat>(p)?.path, None, Default::default())
                } else {
                    let rp = b::parse_params::<methods::FsHomeRead>(p)?;
                    (rp.path, rp.max_bytes, rp.encoding.unwrap_or_default())
                };
                if !plugin.manifest.home_read.contains(&path) {
                    return Err(rpc_err(ErrorCode::Eperm, "the path is not one of the manifest's homeRead entries"));
                }
                let home_dir = self.cfg.l0.home.clone();
                let rule = ReadRule { file_cap: Some(limits::HOME_READ_MAX_BYTES), world_readable: false };
                if method == "fs.home.stat" {
                    to_value(
                        &blocking(move || files::stat(&home_dir, &path, rule, "the home folder", "the file")).await?,
                    )
                } else {
                    let s = blocking(move || {
                        files::read_head(&home_dir, &path, max, enc, rule, "the home folder", "the file")
                    })
                    .await?;
                    Ok(Value::String(s))
                }
            }
            "fs.system.read" | "fs.system.stat" => {
                let (path, max, enc) = if method == "fs.system.stat" {
                    (b::parse_params::<methods::FsSystemStat>(p)?.path, None, Default::default())
                } else {
                    let rp = b::parse_params::<methods::FsSystemRead>(p)?;
                    (rp.path, rp.max_bytes, rp.encoding.unwrap_or_default())
                };
                if !plugin.manifest.system_read.contains(&path) {
                    return Err(rpc_err(ErrorCode::Eperm, "the path is not one of the manifest's systemRead entries"));
                }
                let rel = path.trim_start_matches('/').to_owned();
                let root = self.cfg.l0.system_root.clone();
                let rule = ReadRule { file_cap: Some(limits::HOME_READ_MAX_BYTES), world_readable: true };
                if method == "fs.system.stat" {
                    to_value(&blocking(move || files::stat(&root, &rel, rule, "the system root", "the file")).await?)
                } else {
                    let s =
                        blocking(move || files::read_head(&root, &rel, max, enc, rule, "the system root", "the file"))
                            .await?;
                    Ok(Value::String(s))
                }
            }
            "session.env.read" => {
                let ep = b::parse_params::<methods::SessionEnvRead>(p)?;
                let steam = self.steam.clone();
                let steam_env = async move {
                    tokio::task::spawn_blocking(move || {
                        let proc = steam.proc();
                        proc.steam_pid().and_then(|pid| proc.environ(pid))
                    })
                    .await
                    .ok()
                    .flatten()
                };
                to_value(&session::env_read(&*self.cfg.session, &plugin.manifest, ep.source, steam_env).await?)
            }
            "systemd.user.units" => to_value(&session::units(&*self.cfg.session, &plugin.manifest).await?),
            other => Err(rpc_err(ErrorCode::Einval, format!("unknown method `{other}`"))),
        }
    }

    async fn sync_flag(&self) {
        if self.ctx.safe_mode().on() {
            return;
        }
        let on = self.ctx.settings().layers.l2;
        let steam = self.steam.clone();
        let manifest = self.ctx.paths().install_manifest_file();
        let r = blocking(move || {
            let decky = steam.decky_installed();
            flag::sync(&steam.debug_flag(), on, decky, &manifest)
        })
        .await;
        match r {
            Ok(c) if c.created.is_empty() && c.removed.is_empty() => {}
            Ok(_) => self.ctx.emit(Event::HealthChanged),
            Err(e) if e.code == ErrorCode::Enotsup => {} // no Steam directory: nothing to flag
            Err(e) => tracing::warn!(code = e.code.as_str(), "could not update Steam's debug flag"),
        }
    }

    async fn on_bus(&self, e: Event) {
        match e {
            Event::SettingChanged { key } if key == "layers.l2" => {
                self.sync_flag().await;
                if let Some(c) = &self.cdp {
                    c.check_now();
                }
                self.refresh_l2_health();
                self.refresh_l3().await;
            }
            // A loaded shim-l3 keeps its pack until the next injection; one that found no pack
            // looks again (developer packs count while developerMode is on).
            Event::SettingChanged { key } if key == "layers.l3" || key == "developerMode" => {
                self.store.as_ref().inspect(|s| s.refresh());
                self.refresh_l3().await
            }
            Event::PluginsChanged | Event::PluginStateChanged { .. } | Event::PluginDeactivated { .. } => {
                self.store.as_ref().inspect(|s| s.refresh());
                self.recompute_mounts()
            }
            _ => {}
        }
    }
}

#[async_trait]
impl LinkEvents for Svc {
    async fn on_unanswered(&self, inj: InjectionInfo, p: Value, v: Value) {
        let (Ok(sp), Some(inst)) = (serde_json::from_value::<SurfaceOpenParams>(p), v["inst"].as_u64()) else { return };
        let cp = SurfaceCloseParams { plugin: sp.plugin, surface: sp.surface.into(), id: sp.id, inst: Some(inst) };
        let _ = self.ctx.svc().supervisor.close_surface(inj.conn, &cp).await;
    }

    async fn on_request(&self, inj: InjectionInfo, op: &str, p: Value) -> RpcResult<Value> {
        if lock(&self.st).inj != Some(inj) {
            return Err(rpc_err(ErrorCode::Eperm, "not the current injection"));
        }
        self.shim_op(inj, op, p).await
    }

    async fn on_hello(&self, inj: InjectionInfo, hello: Option<HelloParams>) {
        let Some(hello) = hello else { return };
        let scan = self.scan().await;
        let (changes, before) = {
            let mut st = lock(&self.st);
            st.contract =
                self.cfg.contract.as_ref().map(|c| Arc::new(callable::effective_contract(c, &hello.contract)));
            st.hello = Some(hello);
            st.inj = Some(inj);
            st.injected_at = Some(Instant::now());
            st.l3 = L3State::default();
            let before = st.tracker.focus();
            let home = st.home.clone();
            (st.tracker.set_source(Source::L2, &scan, &home), before)
        };
        self.emit_changes(changes, before);
        // §7.2: the new injection registers every live plugin registration again.
        if let Some(me) = self.me.upgrade() {
            let regs = lock(&self.st).regs.all();
            tokio::spawn(async move {
                for (handle, r) in regs {
                    let req = ShimRequest::Register { handle, method: r.method, args: r.args };
                    let _ =
                        BlameLink { svc: &me, plugin: &r.plugin }.request(req, me.cfg.timing.internal_timeout).await;
                }
            });
        }
        self.refresh_locale_and_build().await;
        self.refresh_l2_health();
        self.refresh_l3().await;
    }

    async fn on_lost(&self, inj: InjectionInfo, counted: bool, _reason: LostReason) {
        // An injection that never said hello is not current, but its loss still counts towards
        // the crash breaker.
        let current = {
            let mut st = lock(&self.st);
            if st.inj == Some(inj) {
                let at = st.injected_at.take();
                st.inj = None;
                st.hello = None;
                st.contract = None;
                st.l3 = L3State::default();
                let before = st.tracker.focus();
                let home = st.home.clone();
                // Back to the L0 scan; its next round reconciles the running set (a game L0
                // still sees keeps running, the others stop).
                let changes = st.tracker.set_source(Source::L0, &[], &home);
                Some((at, changes, before))
            } else {
                None
            }
        };
        let at = match current {
            Some((at, changes, before)) => {
                self.emit_changes(changes, before);
                at
            }
            None => None,
        };
        if counted {
            self.breaker(at).await;
        }
        self.refresh_l2_health();
        self.refresh_l3_health();
    }

    fn on_status(&self) {
        self.refresh_l2_health();
        self.ctx.emit(Event::HealthChanged);
    }
}

#[async_trait]
impl Component for SteamSvc {
    async fn start(&self) -> Result<(), crate::StartError> {
        let svc = self.inner.clone();
        svc.refresh_locale_and_build().await;
        svc.refresh_own_shortcuts().await;
        svc.sync_flag().await;
        svc.poll_apps().await;
        svc.poll_home_focus().await;
        svc.refresh_l2_health();
        svc.refresh_l3_health();
        let mut tasks = Vec::new();
        // The L0 running-app scan (and, every 30 rounds, locale, build and Home's shortcut).
        {
            let weak: Weak<Svc> = Arc::downgrade(&svc);
            let every = svc.cfg.timing.apps_poll;
            let shutdown = svc.ctx.clone();
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(every);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut n: u64 = 0;
                loop {
                    tokio::select! {
                        _ = tick.tick() => {}
                        _ = shutdown.shutdown_requested() => break,
                    }
                    let Some(svc) = weak.upgrade() else { break };
                    svc.poll_apps().await;
                    svc.poll_home_focus().await;
                    n += 1;
                    if n.is_multiple_of(30) {
                        svc.refresh_locale_and_build().await;
                        svc.refresh_own_shortcuts().await;
                        // Something deleted the flag while hostd runs: back for Steam's next start.
                        if svc.ctx.settings().layers.l2 {
                            svc.sync_flag().await;
                        }
                    }
                }
            }));
        }
        // The bus listener.
        {
            let weak: Weak<Svc> = Arc::downgrade(&svc);
            let mut sub = svc.ctx.subscribe("steam");
            tasks.push(tokio::spawn(async move {
                while let Some(r) = sub.recv().await {
                    let Some(svc) = weak.upgrade() else { break };
                    match r {
                        Received::Event(e) => svc.on_bus(e).await,
                        Received::Lagged { .. } => {
                            svc.recompute_home();
                            svc.refresh_l2_health();
                            svc.refresh_l3().await;
                        }
                    }
                }
            }));
        }
        *svc.tasks.lock().unwrap_or_else(|p| p.into_inner()) = tasks;
        if let Some(c) = &svc.cdp {
            c.start();
            c.check_now();
        }
        if let Some(s) = &svc.store {
            s.start();
        }
        Ok(())
    }

    async fn shutdown(&self) {
        let svc = &self.inner;
        // Unmount shim-l3's UI before the link goes (it would be dead without hostd).
        svc.push_mounts(Vec::new());
        for t in svc.tasks.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            t.abort();
        }
        if let Some(c) = &svc.cdp {
            c.stop().await;
        }
        if let Some(s) = &svc.store {
            s.stop().await;
        }
    }
}

#[async_trait]
impl SteamService for SteamSvc {
    async fn call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value> {
        self.inner.call(call, method, p).await
    }

    fn focus_ctx(&self) -> FocusCtx {
        lock(&self.inner.st).tracker.focus()
    }

    async fn app_ctx(&self, appid: AppId) -> RpcResult<AppCtx> {
        self.inner.app_ctx(appid).await
    }

    fn running_apps(&self) -> Vec<AppId> {
        lock(&self.inner.st).tracker.running()
    }

    fn locale(&self) -> Locale {
        lock(&self.inner.st).locale.clone()
    }

    fn note_home_appid(&self, appid: AppId) {
        lock(&self.inner.st).noted_home = Some(appid.0);
        self.inner.recompute_home();
    }

    fn route_mounted(&self, plugin: &PluginId, id: &str) -> bool {
        self.inner.mounted(plugin, MountPoint::Route, id)
    }

    fn elements_ok(&self) -> bool {
        lock(&self.inner.st).l3.elements_ok()
    }

    fn paused_points(&self) -> HashSet<MountPoint> {
        l3::paused_points(&lock(&self.inner.st).l3.points)
    }

    fn look_off(&self, plugin: &PluginId) -> bool {
        lock(&self.inner.st).look_off.contains_key(plugin)
    }

    fn push_styles(&self, plugin: &PluginId, sheets: Vec<String>) {
        self.inner.push_styles(plugin, sheets);
    }

    async fn open_steam_url(&self, url: &str) -> RpcResult<()> {
        if !url.starts_with("steam://") || !url.bytes().all(|b| (0x21..0x7f).contains(&b)) {
            return Err(rpc_err(ErrorCode::Einval, "only steam:// URLs of printable ASCII go to Steam"));
        }
        self.inner.steam.open_steam_url(url.to_owned()).await.map(|_| ()).rpc()
    }

    async fn restart_steam(&self, conn: ConnId) -> RpcResult<()> {
        let svc = &self.inner;
        let running = svc.running_named().await;
        if let Some(c) = &svc.cdp {
            c.expect_steam_exit(Duration::from_secs(120));
        }
        let r = restart::restart(
            restart::RestartInputs {
                ctx: &svc.ctx,
                steam: &svc.steam,
                session: &*svc.cfg.session,
                tracker: &svc.cfg.tracker_file,
                min_uptime: svc.cfg.timing.min_steam_uptime,
                running,
            },
            conn,
            || svc.running_named(),
        )
        .await;
        if r.is_err() {
            if let Some(c) = &svc.cdp {
                c.expect_steam_exit(Duration::ZERO);
            }
        }
        r
    }

    fn run_ended(&self, plugin: &PluginId, run: crate::types::RunId) {
        let gone = lock(&self.inner.st).regs.end_run(plugin, run);
        self.inner.unregister_in_shim(gone);
    }

    async fn steam_callback(&self, cb: bathys_proto::shim::ShimCallback) {
        self.inner.callback(cb).await;
    }

    async fn health(&self) -> SteamHealthReport {
        let svc = &self.inner;
        let steam = svc.steam.clone();
        let tracker = svc.cfg.tracker_file.clone();
        let (running, uptime, flag_h, lines) = tokio::task::spawn_blocking(move || {
            let pid = steam.proc().steam_pid();
            let uptime = pid.and_then(|p| restart::process_uptime(&steam.config().proc_root, p));
            let flag_h = flag::health(&steam.debug_flag(), steam.decky_installed());
            (pid.is_some(), uptime, flag_h, restart::tracker_lines(&tracker).unwrap_or(0))
        })
        .await
        .unwrap_or((false, None, flag::health(&svc.steam.debug_flag(), false), 0));
        let st = lock(&svc.st);
        let points: Vec<PointHealth> = l3::POINT_ORDER.iter().filter_map(|p| st.l3.points.get(p).cloned()).collect();
        let pack = st.l3.pack.as_ref().filter(|_| st.l3.loaded_for.is_some());
        let cdp = svc.link.cdp_health();
        SteamHealthReport {
            steam: SteamHealth { running, build: st.build.clone(), uptime_s: uptime.map(|u| u.as_secs()) },
            debug_flag: flag_h,
            cdp,
            restart_tracker: RestartTracker { lines },
            l3: L3Health {
                data_pack: pack.map(l3::AnchorPack::label),
                pack_source: pack.map(|p| p.source),
                bundler: pack.map(|p| p.bundler).or_else(|| st.hello.as_ref().map(|h| h.bundler)),
                points,
                look_off: st.look_off.iter().map(|(p, ms)| LookOff { plugin: p.clone(), frame_ms: *ms }).collect(),
            },
        }
    }
}

/// Contract methods Steam has only inside browser views, never in SharedJSContext where the shim looks: their absence
/// there says nothing (L2 would read "degraded" for this one alone).
const BROWSER_VIEW_ONLY: &[&str] = &["BrowserView.RegisterForMessageFromParent"];

/// L2's reason when the shim's contract check failed (none when only browser-view methods are missing): the counts,
/// and the first missing methods by name, so a tester can tell which.
fn contract_reason(c: &bathys_proto::shim::ShimContract) -> Option<String> {
    let missing: Vec<&str> = c.missing.iter().map(String::as_str).filter(|m| !BROWSER_VIEW_ONLY.contains(m)).collect();
    if missing.is_empty() && c.arity.is_empty() {
        return None;
    }
    let named = match missing.len() {
        0 => String::new(),
        n => format!(" ({}{})", missing[..n.min(3)].join(", "), if n > 3 { ", …" } else { "" }),
    };
    Some(format!(
        "{} contract methods are missing{named} and {} changed on this Steam build",
        missing.len(),
        c.arity.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam::context::FixedFocus;
    use crate::steam::SteamConfig;

    /// Home's shortcut appid in these tests (a non-Steam shortcut id has the top bit set).
    const HOME: u32 = 0x8000_0001;

    #[test]
    fn l2s_reason_names_the_first_missing_methods_and_leaves_browser_view_ones_out() {
        let r = |m: &[&str]| {
            let missing = m.iter().map(|s| s.to_string()).collect();
            contract_reason(&bathys_proto::shim::ShimContract { ok: false, missing, arity: vec![] })
        };
        let one = Some("1 contract methods are missing (UI.GetUIMode) and 0 changed on this Steam build".to_string());
        assert_eq!(r(&["UI.GetUIMode"]), one);
        assert_eq!(
            r(&["A.a", "B.b", "C.c", "D.d"]).unwrap(),
            "4 contract methods are missing (A.a, B.b, C.c, …) and 0 changed on this Steam build"
        );
        // only a method Steam has inside browser views missing in SharedJSContext: L2 ok
        assert_eq!(r(&["BrowserView.RegisterForMessageFromParent"]), None);
        assert_eq!(r(&["BrowserView.RegisterForMessageFromParent", "UI.GetUIMode"]), one);
    }

    fn ctx_with_steam(dir: &std::path::Path, edit: impl FnOnce(&mut SteamConfig)) -> HostCtx {
        crate::testing::ctx_with(dir, |ctx, svc| {
            let mut cfg = SteamConfig::fake(ctx.paths());
            edit(&mut cfg);
            svc.steam = crate::steam::build(ctx, cfg);
        })
    }

    #[tokio::test]
    async fn steam_urls_go_to_the_launcher_of_the_root_in_use() {
        let d = tempfile::tempdir().unwrap();
        let runner = Arc::new(bathys_steam::launch::RecordingRunner::new(&[("steam", "/usr/bin/steam")]));
        let r2 = runner.clone();
        let ctx = ctx_with_steam(d.path(), move |c| c.l0.runner = r2);
        let steam = ctx.svc().steam.clone();
        steam.open_steam_url("steam://openurl/https://docs.example.com/guide").await.unwrap();
        let calls = runner.calls();
        assert!(
            calls.iter().any(|c| c.args.iter().any(|a| a == "steam://openurl/https://docs.example.com/guide")),
            "{calls:?}"
        );
        // Only steam:// URLs of printable ASCII go to Steam; nothing else is started for them.
        for bad in ["https://docs.example.com/", "steam://openurl/https://x y", "steam://open\n", "file:///etc/passwd"]
        {
            assert_eq!(steam.open_steam_url(bad).await.unwrap_err().code, ErrorCode::Einval, "{bad}");
        }
        assert_eq!(runner.calls().len(), calls.len());
    }

    #[tokio::test]
    async fn home_in_focus_puts_host_ui_over_the_game() {
        for (focused, shown) in [(Some(HOME), true), (Some(620), false), (None, false)] {
            let d = tempfile::tempdir().unwrap();
            let ctx = ctx_with_steam(d.path(), |c| c.focus_source = Arc::new(FixedFocus(focused)));
            ctx.svc().steam.note_home_appid(AppId(HOME));
            ctx.svc().steam.start().await.unwrap();
            assert_eq!(ctx.host_ui_shown(), shown, "focused {focused:?}");
            ctx.svc().steam.shutdown().await;
        }
    }
}
