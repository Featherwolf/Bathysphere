// SPDX-License-Identifier: GPL-2.0-or-later
//! The supervisor's state and lifecycle (§4 "Registry & lifecycle"): lazy start, idle stop,
//! crash backoff and suspension, background plugins, event delivery and the bus listener.
//!
//! One [`Slot`] per plugin holds its current run (at most one sandbox per plugin: a new start
//! waits for a stopping run to be gone), its crash history, its surface instances and modal
//! (which outlive a crashed run and are re-rendered after the restart), the connections that
//! most recently interacted with it, and manifest events queued while its sandbox starts.
//! Surfaces, modals and tree delivery are in [`super::surfaces`].
//!
//! Locking: one `std::sync::Mutex` over all slots, never held across an `.await` and never while
//! calling another service; pushes are collected under the lock and sent after it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::future::BoxFuture;
use serde_json::{Map, Value};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use bathys_proto::api::{push_names, IsolationReport, Push, ToastPush};
use bathys_proto::caps;
use bathys_proto::manifest::MediaGroups;
use bathys_proto::rpc::{
    event_names, is_bcp47, is_steam_language, ActivateParams, HostEvent, HostToRuntime, Invoke, LogLevel,
    SettingsChangedParams, SteamCallbackParams,
};

use super::backend::Backend;
use super::deliver::status_card;
use super::format::Formatters;
use super::logs::PluginLogs;
use super::run::{self, InvokeFail, LaunchArgs, PauseCheck, RunEnd, RunPhase, RunShared, StartFail};
use super::surfaces::{Instance, Modal, Pending, Target};
use super::SupervisorConfig;
use crate::ctx::HostCtx;
use crate::events::{Event, Received, Subscription};
use crate::launcher::LaunchError;
use crate::types::{
    rpc_err, ConnId, DeactivateReason, ErrorCode, FocusCtx, Locale, Permission, PluginCtx, PluginId, RpcError,
    RpcResult, RunId, SurfaceKey,
};

/// Manifest events kept per plugin while its sandbox starts.
const MAX_QUEUED_EVENTS: usize = 64;
/// Why a plugin whose backend's Decky folders are over their quota is suspended (§5.5).
pub const OVER_QUOTA: &str = "because its files take more than 50 MiB";
/// Connections remembered as "most recently interacting" per plugin.
const MAX_RECENT: usize = 16;

/// How a lazy start treats a crash backoff that is still running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartPolicy {
    /// A user request: wait for a short backoff, else `EBUSY`.
    Interactive,
    /// Background work (events, `background: true`, restarts): wait it out.
    Background,
}

/// Per-plugin state.
#[derive(Default)]
pub struct Slot {
    /// The current run (starting, ready or stopping).
    pub run: Option<Arc<RunShared>>,
    /// A start in progress: resolves with its outcome.
    pub starting: Option<watch::Receiver<Option<RpcResult<()>>>>,
    /// A stop in progress: becomes `true` once the old process is gone.
    pub stopping: Option<watch::Receiver<bool>>,
    /// Crash times within the window.
    pub crashes: VecDeque<Instant>,
    /// No start before this (crash backoff).
    pub not_before: Option<Instant>,
    /// A restart after the backoff is scheduled.
    pub restart_pending: bool,
    /// The last run crashed (cleared by the next successful start or a stop).
    pub crashed: bool,
    /// Replies that arrived after their invoke was no longer pending.
    pub late_replies: u64,
    /// The next `inst` (never reused within a hostd run).
    pub next_inst: u64,
    /// Open surface instances by `inst`.
    pub instances: BTreeMap<u64, Instance>,
    /// Instance keys → `inst`.
    pub by_key: HashMap<SurfaceKey, u64>,
    /// The plugin's modal.
    pub modal: Option<Modal>,
    /// Modals issued so far (`m:<n>`, n from 1).
    pub modal_seq: u64,
    /// The user closed its modal: `ui.modal.open` is `EPERM` until its next user activation (§5.3).
    pub modal_shut: bool,
    /// Connections that most recently sent a `ui.event`, command or `surface.open`, newest first.
    pub recent: VecDeque<ConnId>,
    /// The path parameters `ui.navigate` last opened each route with (the route ctx `params`, §5.2).
    pub route_params: HashMap<String, BTreeMap<String, String>>,
    /// Manifest events waiting for the sandbox to start.
    pub queued_events: VecDeque<HostEvent>,
    /// Its element-tree and CSS checks, one at a time within their budget (§6.8, §6.9).
    pub checks: Arc<tokio::sync::Mutex<super::elements::Budget>>,
    /// Its checked `ui.styles` set, for this sandbox run (§6.9).
    pub styles: Vec<Arc<super::elements::StyleSheet>>,
    /// The kinds of drop logged in this sandbox run (§6.8 rule 3).
    pub drops_logged: HashSet<&'static str>,
    /// The newest sandbox run that ended (its [`RunId`]; 0: none): `ui.styles` of a run up to it is refused.
    pub ended_run: u64,
}

impl Slot {
    /// Does the plugin show anything (an instance or a modal)?
    pub fn shows_anything(&self) -> bool {
        self.modal.is_some() || self.instances.values().any(|i| !i.shown.conns.is_empty())
    }

    /// Does `conn` show a surface or the modal of this plugin?
    pub fn conn_shows(&self, conn: ConnId) -> bool {
        self.modal.as_ref().is_some_and(|m| m.conn == conn)
            || self.instances.values().any(|i| i.shown.conns.contains_key(&conn))
    }

    /// Remember `conn` as the most recent interacting connection.
    pub fn touch(&mut self, conn: ConnId) {
        self.recent.retain(|c| *c != conn);
        self.recent.push_front(conn);
        self.recent.truncate(MAX_RECENT);
    }

    /// Take the current run out to stop it, and mark the stop in the same step so a new start
    /// waits until the old process is gone (one sandbox per plugin).
    pub fn take_run_for_stop(&mut self) -> Option<(Arc<RunShared>, watch::Sender<bool>)> {
        let run = self.run.take()?;
        let (tx, rx) = watch::channel(false);
        self.stopping = Some(rx);
        Some((run, tx))
    }

    /// The current run if it is ready.
    pub fn ready_run(&self) -> Option<Arc<RunShared>> {
        self.run.as_ref().filter(|r| r.phase() == RunPhase::Ready).cloned()
    }
}

/// All slots.
#[derive(Default)]
pub struct State {
    /// By plugin.
    pub slots: HashMap<PluginId, Slot>,
}

impl State {
    /// The slot of `id`, created on first use.
    pub fn slot(&mut self, id: &PluginId) -> &mut Slot {
        self.slots.entry(id.clone()).or_default()
    }
}

/// The supervisor.
pub struct Core {
    /// Host context.
    pub ctx: HostCtx,
    /// Configuration.
    pub config: SupervisorConfig,
    /// Plugin logs.
    pub logs: PluginLogs,
    /// `date`/`number` formatters.
    pub formatters: Formatters,
    /// Host media groups (richText media rules).
    pub groups: MediaGroups,
    state: Mutex<State>,
    isolation: Mutex<Option<IsolationReport>>,
    backends: Mutex<Option<String>>,
    next_run: AtomicU64,
    pub(super) next_tree: AtomicU64,
    shutting_down: AtomicBool,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    focus: watch::Sender<FocusCtx>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervisor").finish_non_exhaustive()
    }
}

fn load_media_groups(ctx: &HostCtx) -> MediaGroups {
    let path = ctx.paths().media_groups_file();
    match crate::util::fs::read_limited(&path, 256 * 1024) {
        Ok(bytes) => match String::from_utf8(bytes)
            .map_err(|e| e.to_string())
            .and_then(|t| MediaGroups::parse(&t).map_err(|e| e.to_string()))
        {
            Ok(g) => g,
            Err(e) => {
                tracing::error!(error = %e, "media-groups.json is invalid; using the built-in groups");
                MediaGroups::builtin()
            }
        },
        Err(_) => MediaGroups::builtin(),
    }
}

impl Core {
    /// A supervisor over `ctx`.
    pub fn new(ctx: HostCtx, config: SupervisorConfig) -> Arc<Core> {
        Arc::new(Core {
            logs: PluginLogs::new(ctx.paths().clone()),
            formatters: Formatters::new(config.time_zone.clone()),
            groups: load_media_groups(&ctx),
            state: Mutex::new(State::default()),
            isolation: Mutex::new(None),
            backends: Mutex::new(None),
            next_run: AtomicU64::new(1),
            next_tree: AtomicU64::new(1),
            shutting_down: AtomicBool::new(false),
            tasks: Mutex::new(Vec::new()),
            focus: watch::channel(FocusCtx::default()).0,
            ctx,
            config,
        })
    }

    /// The state lock.
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Is hostd stopping?
    pub fn shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    // --- logs ------------------------------------------------------------------------------

    /// A host-written line in the plugin's log (also at debug in hostd's log). Parts of `msg`
    /// can come from the plugin (an error message it threw, its sandbox's stderr), so control
    /// characters are escaped in hostd's log: a plugin cannot forge hostd log lines or send
    /// terminal escapes to whoever reads the log.
    pub fn host_log(&self, plugin: &PluginId, level: LogLevel, msg: &str) {
        tracing::debug!(plugin = %plugin, "{}", msg.escape_debug());
        self.logs.host_line(plugin, level, msg, self.ctx.now_ms());
    }

    /// A `log` message of the plugin.
    pub fn plugin_log(&self, plugin: &PluginId, level: LogLevel, msg: &str) {
        self.logs.plugin_line(plugin, level, msg, self.ctx.now_ms());
    }

    /// A reply arrived for an invoke that is no longer pending.
    pub fn late_reply(&self, plugin: &PluginId) {
        self.lock().slot(plugin).late_replies += 1;
    }

    /// The isolation of the latest sandbox (`health.isolation`).
    pub fn note_isolation(&self, r: &bathys_sandbox::IsolationReport) {
        let r = IsolationReport {
            bwrap: r.bwrap,
            landlock_abi: r.landlock_abi,
            seccomp: r.seccomp,
            cgroup: r.cgroup,
            reason: r.reason.clone(),
        };
        let changed = {
            let mut cur = self.isolation.lock().unwrap_or_else(|p| p.into_inner());
            let changed = cur.as_ref() != Some(&r);
            *cur = Some(r);
            changed
        };
        if changed {
            self.ctx.emit(Event::HealthChanged);
        }
    }

    /// Why Python backends do not run here, or the Landlock rules the sandbox of the last one started lacks (§5.1);
    /// `None` when it lacks none.
    pub fn note_backends(&self, why: Option<String>) {
        let changed = {
            let mut cur = self.backends.lock().unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut *cur, why) != *cur
        };
        if changed {
            self.ctx.emit(Event::HealthChanged);
        }
    }

    /// `health.isolation`, whose `reason` ends with [`Core::note_backends`]'s words.
    pub fn isolation(&self) -> Option<IsolationReport> {
        let mut r = self.isolation.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let (Some(r), Some(why)) = (&mut r, self.backends.lock().unwrap_or_else(|p| p.into_inner()).clone()) {
            r.reason = Some(r.reason.take().map_or(why.clone(), |old| format!("{old}; {why}")));
        }
        r
    }

    /// Is the plugin's invoke clock paused (a host dialog or its modal is open, §5.2)?
    pub fn pause_check(self: &Arc<Self>, plugin: &PluginId) -> PauseCheck {
        let core = self.clone();
        let plugin = plugin.clone();
        Arc::new(move || {
            let modal = core.lock().slots.get(&plugin).is_some_and(|s| s.modal.is_some());
            modal || core.ctx.svc().dialogs.has_open(&plugin)
        })
    }

    // --- starting ----------------------------------------------------------------------------

    /// The plugin's ready run, starting the sandbox if needed (§4 lazy start).
    pub async fn ensure_running(self: &Arc<Self>, plugin: &PluginId, policy: StartPolicy) -> RpcResult<Arc<RunShared>> {
        enum Next {
            Ready(Arc<RunShared>),
            Wait(watch::Receiver<Option<RpcResult<()>>>),
            WaitStop(watch::Receiver<bool>),
            WaitEnd(watch::Receiver<Option<RunEnd>>),
            Sleep(Instant),
            Start(watch::Sender<Option<RpcResult<()>>>),
        }
        if self.ctx.safe_mode().on() {
            return Err(rpc_err(ErrorCode::Eperm, "Bathysphere is in safe mode: plugins do not run"));
        }
        for _ in 0..16 {
            if self.shutting_down() {
                return Err(rpc_err(ErrorCode::Ebusy, "Bathysphere is shutting down"));
            }
            let next = {
                let mut st = self.lock();
                let slot = st.slot(plugin);
                if slot.run.as_ref().is_some_and(|r| r.ended()) {
                    // Already accounted for by `run_ended`; registered by a start that raced it.
                    slot.run = None;
                }
                if let Some(r) = slot.ready_run() {
                    Next::Ready(r)
                } else if let Some(rx) = &slot.starting {
                    Next::Wait(rx.clone())
                } else if let Some(rx) = &slot.stopping {
                    Next::WaitStop(rx.clone())
                } else if let Some(r) = &slot.run {
                    // A run that is ending (crashed, not yet cleaned up): one sandbox at a time.
                    Next::WaitEnd(r.watch_end())
                } else if let Some(nb) = slot.not_before.filter(|nb| *nb > Instant::now()) {
                    Next::Sleep(nb)
                } else {
                    let (tx, rx) = watch::channel(None);
                    slot.starting = Some(rx);
                    Next::Start(tx)
                }
            };
            match next {
                Next::Ready(r) => return Ok(r),
                Next::Wait(mut rx) => loop {
                    if let Some(r) = rx.borrow_and_update().clone() {
                        r?;
                        break;
                    }
                    if rx.changed().await.is_err() {
                        break;
                    }
                },
                Next::WaitStop(mut rx) => {
                    while !*rx.borrow_and_update() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                }
                Next::WaitEnd(mut rx) => {
                    while rx.borrow_and_update().is_none() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                    // `run_ended` clears the slot right after the end is published.
                    tokio::task::yield_now().await;
                }
                Next::Sleep(nb) => {
                    let left = nb.saturating_duration_since(Instant::now());
                    if policy == StartPolicy::Interactive && left > self.config.timing.interactive_backoff_wait {
                        return Err(rpc_err(
                            ErrorCode::Ebusy,
                            format!("the plugin is restarting after a crash; try again in {} s", left.as_secs().max(1)),
                        ));
                    }
                    tokio::time::sleep_until(nb).await;
                }
                Next::Start(tx) => {
                    let core = self.clone();
                    let plugin = plugin.clone();
                    tokio::spawn(async move { core.start_task(plugin, tx).await });
                }
            }
        }
        Err(rpc_err(ErrorCode::Ebusy, "the plugin did not start; try again"))
    }

    async fn start_task(self: Arc<Self>, plugin: PluginId, tx: watch::Sender<Option<RpcResult<()>>>) {
        let r = self.start_run(&plugin).await;
        let queued = {
            let mut st = self.lock();
            let slot = st.slot(&plugin);
            slot.starting = None;
            if r.is_err() {
                std::mem::take(&mut slot.queued_events)
            } else {
                VecDeque::new()
            }
        };
        if !queued.is_empty() {
            self.host_log(
                &plugin,
                LogLevel::Warn,
                &format!("{} queued events were dropped: the plugin did not start", queued.len()),
            );
        }
        let _ = tx.send(Some(r.clone()));
        if r.is_ok() {
            self.after_start(&plugin).await;
        }
    }

    /// The `init` message for `plugin` (§5.2), with `memoryLimitMb`, and `utcOffsetMin` and `utcOffsets` from the time
    /// zone `date`s are shown in (§5.6: they keep a Decky frontend's local times right, across daylight saving time).
    fn init_message(&self, plugin: &PluginCtx, locale: &Locale) -> HostToRuntime {
        let layers = self.ctx.layers_for(plugin.declared);
        let settings = self.ctx.plugin_settings(&plugin.manifest);
        let mut init = HostToRuntime::init((*plugin.manifest).clone(), locale.bcp47.clone(), layers, settings);
        if let HostToRuntime::Init(m) = &mut init {
            m.steam_language.clone_from(&locale.steam_language);
            m.memory_limit_mb = Some(self.config.memory_limit_mb);
            let (now, offsets) = self.formatters.utc_offsets(jiff::Timestamp::now());
            m.utc_offset_min = Some(now);
            m.utc_offsets = offsets;
        }
        init
    }

    fn init_locale(&self) -> Locale {
        let l = self.ctx.svc().steam.locale();
        Locale {
            bcp47: if is_bcp47(&l.bcp47) { l.bcp47 } else { "en".into() },
            steam_language: l.steam_language.filter(|s| is_steam_language(s)),
        }
    }

    async fn start_run(self: &Arc<Self>, plugin: &PluginId) -> RpcResult<()> {
        let pctx = self.ctx.svc().registry.runnable(plugin)?;
        let locale = self.init_locale();
        let init = self.init_message(&pctx, &locale);
        let id = RunId(self.next_run.fetch_add(1, Ordering::Relaxed));
        // §5.5: the backend starts first, so the runtime's `backend.call`s can go to it at once (they wait for its
        // `ready` there, in order). Where it cannot run, the plugin runs without it and health says why.
        let backend = match &pctx.manifest.backend {
            None => None,
            Some(_) => Some(match Backend::launch(self, id, &pctx).await {
                Ok(b) => Ok(b),
                Err(LaunchError::Unavailable(m)) => {
                    self.host_log(plugin, LogLevel::Error, &format!("its backend does not run: {m}"));
                    // Health is the device's: it names whose backend did not start (the reason may be the plugin's).
                    self.note_backends(Some(format!("{plugin}: {m}")));
                    Err(m)
                }
                Err(LaunchError::OverQuota(m)) => {
                    self.host_log(plugin, LogLevel::Error, &m);
                    self.suspend(plugin, OVER_QUOTA).await;
                    return Err(rpc_err(ErrorCode::Eperm, format!("{} was turned off: {m}", pctx.name())));
                }
                Err(LaunchError::Failed(m)) => {
                    self.crashed(plugin, &format!("backend launch failed: {m}")).await;
                    return Err(rpc_err(ErrorCode::Eplugin, "the plugin's backend could not be started"));
                }
            }),
        };
        let since = Instant::now();
        let args = LaunchArgs {
            id,
            plugin: pctx.clone(),
            locale,
            init,
            memory_limit_mb: self.config.memory_limit_mb,
            ready_timeout: self.config.timing.ready_timeout,
            backend: backend.clone(),
        };
        let launched = run::launch(self, args).await;
        if let (Err(_), Some(Ok(b))) = (&launched, &backend) {
            b.stop(false, &self.config.timing).await;
        }
        let run = match launched {
            Ok(r) => r,
            Err(StartFail::Unavailable(m)) => {
                self.host_log(plugin, LogLevel::Error, &format!("cannot start: no sandbox available: {m}"));
                return Err(rpc_err(ErrorCode::Enotsup, format!("no sandbox is available on this device: {m}")));
            }
            Err(StartFail::LaunchFailed(m)) => {
                self.crashed(plugin, &format!("launch failed: {m}")).await;
                return Err(rpc_err(ErrorCode::Eplugin, "the plugin's sandbox could not be started"));
            }
            Err(StartFail::Ended(m)) => {
                return Err(rpc_err(ErrorCode::Eplugin, format!("the plugin stopped while starting: {m}")));
            }
        };
        {
            let mut st = self.lock();
            if run.ended() {
                return Err(rpc_err(ErrorCode::Eplugin, "the plugin stopped while starting"));
            }
            st.slot(plugin).run = Some(run.clone());
        }
        // §4: no `ready` within 10 s is a crash, the backend's too; the run's end counts it.
        if let Some(Ok(b)) = &backend {
            if let Err(why) = b.ready(self.config.timing.ready_timeout.saturating_sub(since.elapsed())).await {
                run.kill(why.clone());
                return Err(rpc_err(ErrorCode::Eplugin, format!("the plugin stopped while starting: {why}")));
            }
        }
        let settings = self.ctx.plugin_settings(&pctx.manifest);
        let activate = Invoke::Activate(ActivateParams { settings });
        match run.invoke(&activate, self.config.timing.activate_timeout, None).await {
            Ok(_) => {}
            Err(InvokeFail::Rpc(e)) => {
                self.host_log(plugin, LogLevel::Warn, &format!("activate failed: {}: {}", e.code, e.message));
            }
            Err(InvokeFail::Gone { .. }) => {
                return Err(rpc_err(ErrorCode::Eplugin, "the plugin stopped while starting"));
            }
        }
        if !run::mark_ready(&run) {
            return Err(rpc_err(ErrorCode::Eplugin, "the plugin stopped while starting"));
        }
        self.lock().slot(plugin).crashed = false;
        self.host_log(plugin, LogLevel::Info, &format!("sandbox started (run {})", run.id.0));
        self.ctx.emit(Event::PluginStateChanged { plugin: plugin.clone() });
        Ok(())
    }

    /// After a start: `steam.apps.running` for a manifest subscription (§5.2), the queued
    /// manifest events in order, and a fresh render of instances that survived a crash.
    async fn after_start(self: &Arc<Self>, plugin: &PluginId) {
        let (run, queued, insts) = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            let Some(run) = slot.ready_run() else { return };
            let queued: Vec<HostEvent> = slot.queued_events.drain(..).collect();
            let insts: Vec<u64> = slot
                .instances
                .iter()
                .filter(|(_, i)| i.opening.is_none() && !i.shown.conns.is_empty())
                .map(|(n, _)| *n)
                .collect();
            (run, queued, insts)
        };
        let m = &run.plugin.manifest;
        if m.events.iter().any(|e| e == event_names::STEAM_APPS_RUNNING) && run.plugin.has(Permission::SteamAppsRead) {
            let ev = HostEvent::AppsRunning { appids: self.ctx.svc().steam.running_apps() };
            self.send_event(&run, &ev);
        }
        for ev in queued {
            if self.deliverable(&run, ev.name()) {
                self.send_event(&run, &ev);
            }
        }
        for inst in insts {
            let core = self.clone();
            let plugin = plugin.clone();
            tokio::spawn(async move { core.rerender(&plugin, Target::Inst(inst), true).await });
        }
    }

    // --- run end, crashes, suspension ------------------------------------------------------

    /// A run ended (called by its actor once the process is gone).
    pub async fn run_ended(self: &Arc<Self>, run: &Arc<RunShared>, end: RunEnd) {
        let plugin = run.plugin.id.clone();
        self.logs.flush(&plugin, self.ctx.now_ms());
        let level = if end.expected { LogLevel::Info } else { LogLevel::Error };
        self.host_log(&plugin, level, &format!("sandbox stopped: {}", end.reason));
        {
            let mut st = self.lock();
            let slot = st.slot(&plugin);
            if slot.run.as_ref().is_some_and(|r| Arc::ptr_eq(r, run)) {
                slot.run = None;
            }
        }
        self.ctx.svc().broker.run_ended(&plugin, run.id);
        self.ctx.svc().steam.run_ended(&plugin, run.id);
        self.styles_ended(&plugin, run.id);
        if end.expected {
            self.ctx.emit(Event::PluginStateChanged { plugin });
        } else {
            tracing::warn!(plugin = %plugin, "plugin sandbox crashed");
            self.crashed(&plugin, &end.reason).await;
        }
    }

    /// Crash accounting (§4): backoff 1 s, 5 s, 30 s; 5 crashes in 10 minutes suspend. (Boxed:
    /// a restart starts a sandbox whose start can crash again.)
    pub fn crashed<'a>(self: &'a Arc<Self>, plugin: &'a PluginId, reason: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(self.crashed_inner(plugin, reason))
    }

    async fn crashed_inner(self: &Arc<Self>, plugin: &PluginId, reason: &str) {
        if self.shutting_down() {
            return;
        }
        let t = &self.config.timing;
        let now = Instant::now();
        let background = self.ctx.svc().registry.get(plugin).is_some_and(|r| r.ctx.manifest.contributes.background);
        let (count, backoff) = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            slot.crashes.push_back(now);
            slot.crashed = true;
            while slot.crashes.front().is_some_and(|c| now.duration_since(*c) > t.crash_window) {
                slot.crashes.pop_front();
            }
            let n = slot.crashes.len();
            let backoff = t.backoff[(n.saturating_sub(1)).min(t.backoff.len() - 1)];
            (n, backoff)
        };
        self.host_log(
            plugin,
            LogLevel::Error,
            &format!("crash {count} within the last {} s: {reason}", t.crash_window.as_secs()),
        );
        if count >= t.crash_limit {
            self.suspend(plugin, "after repeated crashes").await;
            return;
        }
        let name = self.plugin_name(plugin);
        let card = status_card(
            &name,
            "warn",
            &format!("{name} stopped unexpectedly and restarts in {} s.", backoff.as_secs().max(1)),
        );
        let (restart, pushes) = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            slot.not_before = Some(now + backoff);
            let mut pushes = self.take_modal(slot, plugin);
            let pending = Arc::new(Pending::host(self.next_tree_seq(), card));
            let insts: Vec<u64> = slot.instances.keys().copied().collect();
            for i in insts {
                self.publish(slot, plugin, Target::Inst(i), pending.clone(), &mut pushes);
            }
            let demand = background || slot.shows_anything();
            let restart = demand && !slot.restart_pending;
            if restart {
                slot.restart_pending = true;
            }
            (restart, pushes)
        };
        self.send_pushes(pushes);
        self.ctx.svc().dialogs.close_for_plugin(plugin);
        self.ctx.emit(Event::PluginStateChanged { plugin: plugin.clone() });
        if restart {
            let core = self.clone();
            let plugin = plugin.clone();
            tokio::spawn(async move {
                tokio::time::sleep(backoff).await;
                let demand = {
                    let mut st = core.lock();
                    let slot = st.slot(&plugin);
                    slot.restart_pending = false;
                    background || slot.shows_anything()
                };
                if demand && !core.shutting_down() {
                    if let Err(e) = core.ensure_running(&plugin, StartPolicy::Background).await {
                        core.host_log(&plugin, LogLevel::Warn, &format!("restart failed: {}: {}", e.code, e.message));
                    }
                }
            });
        }
    }

    /// Suspend until the user enables the plugin again, `why` (§4: 5 crashes in 10 minutes; §5.5: its backend's Decky
    /// folders over their quota).
    pub async fn suspend(self: &Arc<Self>, plugin: &PluginId, why: &str) {
        let persisted = self.ctx.state().update(|d| {
            d.file.suspended.insert(plugin.clone());
            Ok(())
        });
        if let Err(e) = persisted {
            tracing::error!(plugin = %plugin, error = %e, "could not record the suspension");
        }
        let name = self.plugin_name(plugin);
        let card = status_card(
            &name,
            "bad",
            &format!("{name} stopped {why} and was turned off. Turn it on again on its page in Bathysphere Home."),
        );
        let (run, pushes) = {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            slot.not_before = None;
            slot.restart_pending = false;
            slot.queued_events.clear();
            let mut pushes = self.take_modal(slot, plugin);
            let pending = Arc::new(Pending::host(self.next_tree_seq(), card));
            self.final_tree_and_close(slot, plugin, &pending, &mut pushes);
            (slot.take_run_for_stop(), pushes)
        };
        self.send_pushes(pushes);
        if let Some((run, tx)) = run {
            self.finish_stop(plugin, &run, tx, false).await;
        }
        self.host_log(plugin, LogLevel::Error, &format!("suspended {why}"));
        tracing::warn!(plugin = %plugin, "plugin suspended {why}");
        self.ctx.svc().dialogs.close_for_plugin(plugin);
        self.ctx.emit(Event::PluginDeactivated { plugin: plugin.clone(), reason: DeactivateReason::CrashSuspended });
        self.ctx.emit(Event::PluginStateChanged { plugin: plugin.clone() });
        self.ctx.svc().hardware.plugin_deactivated(plugin, DeactivateReason::CrashSuspended).await;
        let toast = ToastPush {
            plugin: plugin.clone(),
            plugin_name: name,
            title: format!("Stopped {why}"),
            body: Some("Turn it on again on its page in Bathysphere Home.".into()),
            duration_ms: bathys_proto::rpc::broker::limits::TOAST_DEFAULT_MS,
        };
        self.ctx.clients().broadcast(&Push::new(push_names::TOAST, &toast));
    }

    /// `clear_suspension`: forget the crash history and the suspension.
    pub async fn clear_suspension(self: &Arc<Self>, plugin: &PluginId) {
        let r = self.ctx.state().update(|d| {
            d.file.suspended.remove(plugin);
            Ok(())
        });
        if let Err(e) = r {
            tracing::error!(plugin = %plugin, error = %e, "could not clear the suspension");
        }
        {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            slot.crashes.clear();
            slot.not_before = None;
            slot.crashed = false;
        }
        self.ctx.emit(Event::PluginStateChanged { plugin: plugin.clone() });
        if self.ctx.svc().registry.get(plugin).is_some_and(|r| r.enabled && r.ctx.manifest.contributes.background) {
            let core = self.clone();
            let plugin = plugin.clone();
            tokio::spawn(async move {
                let _ = core.ensure_running(&plugin, StartPolicy::Background).await;
            });
        }
    }

    /// The plugin's display name (its id when unknown).
    pub fn plugin_name(&self, plugin: &PluginId) -> String {
        self.ctx.svc().registry.get(plugin).map(|r| r.ctx.name().to_owned()).unwrap_or_else(|| plugin.to_string())
    }

    pub(super) fn next_tree_seq(&self) -> u64 {
        self.next_tree.fetch_add(1, Ordering::Relaxed)
    }

    // --- stopping ----------------------------------------------------------------------------

    /// Stop the plugin's sandbox now and close its surfaces and modal (`reason` for the log and
    /// the card renderers keep showing). Returns once the process is gone.
    pub async fn stop_plugin(self: &Arc<Self>, plugin: &PluginId, reason: DeactivateReason) {
        let text = match reason {
            DeactivateReason::Disabled => Some("was turned off"),
            DeactivateReason::Uninstalled => Some("was removed"),
            DeactivateReason::Revoked => Some("was turned off because this version was withdrawn from the catalog"),
            DeactivateReason::Replaced => Some("was updated; open it again"),
            DeactivateReason::PermissionLost => Some("stopped because a permission was withdrawn"),
            DeactivateReason::SafeMode => Some("is off in safe mode"),
            DeactivateReason::CrashSuspended => Some("stopped after repeated crashes and was turned off"),
            DeactivateReason::Shutdown => None,
        };
        let name = self.plugin_name(plugin);
        for _ in 0..4 {
            let (run, starting, pushes) = {
                let mut st = self.lock();
                let slot = st.slot(plugin);
                slot.queued_events.clear();
                slot.restart_pending = false;
                slot.crashed = false;
                let mut pushes = self.take_modal(slot, plugin);
                if let Some(t) = text {
                    let card = status_card(&name, "neutral", &format!("{name} {t}."));
                    let pending = Arc::new(Pending::host(self.next_tree_seq(), card));
                    self.final_tree_and_close(slot, plugin, &pending, &mut pushes);
                } else {
                    slot.instances.clear();
                    slot.by_key.clear();
                }
                (slot.take_run_for_stop(), slot.starting.clone(), pushes)
            };
            self.send_pushes(pushes);
            self.ctx.svc().dialogs.close_for_plugin(plugin);
            match (run, starting) {
                (Some((run, tx)), _) => {
                    self.finish_stop(plugin, &run, tx, reason == DeactivateReason::Uninstalled).await;
                    self.host_log(plugin, LogLevel::Info, &format!("stopped ({reason:?})"));
                }
                (None, Some(mut rx)) => {
                    // A start is in progress: let it finish, then stop what it started.
                    while rx.borrow_and_update().is_none() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                    continue;
                }
                (None, None) => break,
            }
        }
        self.ctx.emit(Event::PluginStateChanged { plugin: plugin.clone() });
    }

    /// Stop `run` (taken out of its slot with [`Slot::take_run_for_stop`]), then let waiting
    /// starts go ahead.
    async fn finish_stop(
        self: &Arc<Self>,
        plugin: &PluginId,
        run: &Arc<RunShared>,
        tx: watch::Sender<bool>,
        uninstall: bool,
    ) {
        run.stop(self.config.timing.deactivate_timeout, self.config.timing.exit_grace, uninstall).await;
        {
            let mut st = self.lock();
            let slot = st.slot(plugin);
            if slot.stopping.as_ref().is_some_and(|r| r.same_channel(&tx.subscribe())) {
                slot.stopping = None;
            }
        }
        let _ = tx.send(true);
    }

    /// The actor's periodic idle check (§4: 60 s with no open surface, modal or host dialog, no
    /// pending invoke but `backend.event` and `steam.callback`, and no `background`; pending broker
    /// calls, `backend.call` included, do not count). The stop ends the backend too.
    pub async fn idle_tick(self: &Arc<Self>, run: &Arc<RunShared>) {
        if run.phase() != RunPhase::Ready || run.plugin.manifest.contributes.background {
            *run.idle_since().lock().unwrap_or_else(|p| p.into_inner()) = None;
            return;
        }
        let plugin = run.plugin.id.clone();
        let shows = self.lock().slots.get(&plugin).is_some_and(|s| s.shows_anything());
        let busy = shows || run.pending_invokes() > 0 || self.ctx.svc().dialogs.has_open(&plugin);
        let now = Instant::now();
        let since = {
            let mut s = run.idle_since().lock().unwrap_or_else(|p| p.into_inner());
            if busy {
                *s = None;
                return;
            }
            *s.get_or_insert(now)
        };
        if now.duration_since(since) < self.config.timing.idle_stop {
            return;
        }
        let taken = {
            let mut st = self.lock();
            let slot = st.slot(&plugin);
            if slot.run.as_ref().is_some_and(|r| Arc::ptr_eq(r, run)) && !slot.shows_anything() {
                slot.take_run_for_stop()
            } else {
                None
            }
        };
        if let Some((run, tx)) = taken {
            self.host_log(&plugin, LogLevel::Info, "stopping: idle");
            let core = self.clone();
            tokio::spawn(async move { core.finish_stop(&plugin, &run, tx, false).await });
        }
    }

    // --- events ------------------------------------------------------------------------------

    /// May `run` receive event `name` now (§5.2: permission granted, in the effective set)?
    pub fn deliverable(&self, run: &RunShared, name: &str) -> bool {
        caps::event_deliverable(name, &run.plugin.granted, &run.plugin.manifest.events, &run.subscriptions())
    }

    /// Send `event` to `run` now (in order) and log a failed reply later.
    pub fn send_event(self: &Arc<Self>, run: &Arc<RunShared>, ev: &HostEvent) {
        self.send_logged(run, &ev.to_invoke(), &format!("event `{}`", ev.name()));
    }

    /// Send `inv` (`what` in the log) to `run` now (in order) and log a failed reply later.
    pub fn send_logged(self: &Arc<Self>, run: &Arc<RunShared>, inv: &Invoke, what: &str) {
        match run.send_invoke(inv) {
            Ok(p) => {
                let core = self.clone();
                let plugin = run.plugin.id.clone();
                let pause = self.pause_check(&plugin);
                let timeout = self.config.timing.handler_timeout;
                let what = what.to_owned();
                tokio::spawn(async move {
                    if let Err(InvokeFail::Rpc(e)) = p.wait(timeout, Some(pause)).await {
                        core.host_log(&plugin, LogLevel::Warn, &format!("{what} failed: {}: {}", e.code, e.message));
                    }
                });
            }
            Err(InvokeFail::Rpc(e)) => {
                self.host_log(&run.plugin.id, LogLevel::Warn, &format!("{what} not sent: {}", e.message))
            }
            Err(InvokeFail::Gone { .. }) => {}
        }
    }

    /// Deliver a §5.2 event to every plugin that may receive it (§4: a stopped sandbox starts
    /// only for manifest `events`).
    pub async fn deliver_event(self: &Arc<Self>, ev: &HostEvent) {
        if self.shutting_down() {
            return;
        }
        let name = ev.name();
        let Ok(spec) = caps::event_spec(name) else { return };
        for rec in self.ctx.svc().registry.list() {
            if !rec.enabled || rec.revoked.is_some() {
                continue;
            }
            let id = rec.ctx.id.clone();
            let in_manifest = rec.ctx.manifest.events.iter().any(|e| e == name);
            let permitted = spec.permission.is_none_or(|p| rec.ctx.has(p));
            enum Act {
                Send(Arc<RunShared>),
                Start,
                Nothing,
            }
            let act = {
                let mut st = self.lock();
                let has_slot = st.slots.contains_key(&id);
                if !has_slot && !in_manifest {
                    continue;
                }
                let slot = st.slot(&id);
                match slot.run.clone() {
                    Some(run) if run.phase() == RunPhase::Ready => {
                        if self.deliverable(&run, name) {
                            Act::Send(run)
                        } else {
                            Act::Nothing
                        }
                    }
                    Some(run) if run.phase() == RunPhase::Starting => {
                        if self.deliverable(&run, name) {
                            push_queued(slot, ev.clone());
                        }
                        Act::Nothing
                    }
                    _ if in_manifest && permitted && !self.ctx.safe_mode().on() => {
                        push_queued(slot, ev.clone());
                        Act::Start
                    }
                    _ => Act::Nothing,
                }
            };
            match act {
                Act::Send(run) => self.send_event(&run, ev),
                Act::Start => {
                    let core = self.clone();
                    tokio::spawn(async move {
                        if let Err(e) = core.ensure_running(&id, StartPolicy::Background).await {
                            core.host_log(
                                &id,
                                LogLevel::Warn,
                                &format!("not started for an event: {}: {}", e.code, e.message),
                            );
                            core.lock().slot(&id).queued_events.clear();
                        }
                    });
                }
                Act::Nothing => {}
            }
        }
    }

    /// `events.subscribe`: replace the runtime set; deliver `steam.apps.running` when it enters
    /// the effective set (§5.2).
    pub fn set_subscriptions(self: &Arc<Self>, plugin: &PluginId, names: Vec<String>) -> RpcResult<()> {
        let run = self.lock().slots.get(plugin).and_then(|s| s.run.clone());
        let Some(run) = run else { return Ok(()) };
        let running = event_names::STEAM_APPS_RUNNING;
        let was = self.deliverable(&run, running);
        run.set_subscriptions(names);
        if !was && self.deliverable(&run, running) {
            let ev = HostEvent::AppsRunning { appids: self.ctx.svc().steam.running_apps() };
            if run.phase() == RunPhase::Ready {
                self.send_event(&run, &ev);
            } else {
                push_queued(self.lock().slot(plugin), ev);
            }
        }
        Ok(())
    }

    /// `steam.callback` to the plugin's ready run `run` (§7.2); `false` when `run` is gone.
    pub fn steam_callback(self: &Arc<Self>, plugin: &PluginId, run: RunId, p: SteamCallbackParams) -> bool {
        let Some(current) = self.lock().slots.get(plugin).and_then(|s| s.run.clone()).filter(|r| r.id == run) else {
            return false;
        };
        if current.phase() == RunPhase::Ready {
            let what = format!("steam.callback of `{}`", p.method);
            self.send_logged(&current, &Invoke::SteamCallback(p), &what);
        }
        true
    }

    fn settings_changed(self: &Arc<Self>, plugin: &PluginId, key: String, value: Value, settings: Map<String, Value>) {
        let Some(run) = self.lock().slots.get(plugin).and_then(Slot::ready_run) else { return };
        let inv = Invoke::SettingsChanged(SettingsChangedParams { key, value, settings });
        if let Ok(p) = run.send_invoke(&inv) {
            let core = self.clone();
            let plugin = plugin.clone();
            let pause = self.pause_check(&plugin);
            let timeout = self.config.timing.handler_timeout;
            tokio::spawn(async move {
                if let Err(InvokeFail::Rpc(e)) = p.wait(timeout, Some(pause)).await {
                    core.host_log(
                        &plugin,
                        LogLevel::Warn,
                        &format!("settings.changed failed: {}: {}", e.code, e.message),
                    );
                }
            });
        }
    }

    // --- registry changes ----------------------------------------------------------------------

    /// Re-check every running plugin against the registry (fail closed: a plugin that is no
    /// longer runnable stops; a changed version or grant set restarts) and start background
    /// plugins that should run.
    pub async fn reconcile(self: &Arc<Self>) {
        if self.shutting_down() {
            return;
        }
        let running: Vec<(PluginId, Arc<RunShared>)> =
            self.lock().slots.iter().filter_map(|(id, s)| s.run.clone().map(|r| (id.clone(), r))).collect();
        let reg = self.ctx.svc().registry.clone();
        for (id, run) in running {
            let reason = match reg.runnable(&id) {
                Ok(ctx) if *ctx == *run.plugin => continue,
                Ok(ctx) => {
                    let lost = run.plugin.granted.iter().any(|p| !ctx.has(*p));
                    if lost {
                        DeactivateReason::PermissionLost
                    } else {
                        DeactivateReason::Replaced
                    }
                }
                Err(_) => match reg.get(&id) {
                    None => DeactivateReason::Uninstalled,
                    Some(r) if r.revoked.is_some() => DeactivateReason::Revoked,
                    Some(r) if !r.enabled => DeactivateReason::Disabled,
                    Some(_) => DeactivateReason::PermissionLost,
                },
            };
            let core = self.clone();
            tokio::spawn(async move {
                core.stop_plugin(&id, reason).await;
                if matches!(reason, DeactivateReason::Replaced | DeactivateReason::PermissionLost) {
                    core.start_background(&id);
                }
            });
        }
        if !self.ctx.safe_mode().on() {
            for rec in reg.list() {
                if rec.enabled && rec.revoked.is_none() && rec.ctx.manifest.contributes.background {
                    self.start_background(&rec.ctx.id);
                }
            }
        }
    }

    /// Start a `background: true` plugin if it is not running.
    pub fn start_background(self: &Arc<Self>, plugin: &PluginId) {
        let reg = self.ctx.svc().registry.clone();
        let Some(rec) = reg.get(plugin) else { return };
        if !rec.enabled || !rec.ctx.manifest.contributes.background || reg.runnable(plugin).is_err() {
            return;
        }
        let idle = {
            let st = self.lock();
            st.slots.get(plugin).is_none_or(|s| s.run.is_none() && s.starting.is_none() && !s.restart_pending)
        };
        if idle {
            let core = self.clone();
            let plugin = plugin.clone();
            tokio::spawn(async move {
                if let Err(e) = core.ensure_running(&plugin, StartPolicy::Background).await {
                    core.host_log(
                        &plugin,
                        LogLevel::Warn,
                        &format!("background start failed: {}: {}", e.code, e.message),
                    );
                }
            });
        }
    }

    // --- component -------------------------------------------------------------------------

    /// Start the bus listener, the ctx debouncer and, unless the configuration fixes the time zone, the device's time
    /// zone watch; and the `background: true` plugins.
    pub fn start(self: &Arc<Self>) {
        let sub = self.ctx.subscribe("supervisor");
        let listener = tokio::spawn(self.clone().listen(sub));
        let debouncer = tokio::spawn(self.clone().focus_debouncer());
        let mut tasks = self.tasks.lock().unwrap_or_else(|p| p.into_inner());
        tasks.extend([listener, debouncer]);
        if self.config.time_zone.is_none() {
            tasks.push(tokio::spawn(self.clone().follow_zone()));
        }
        drop(tasks);
        if !self.ctx.safe_mode().on() {
            for rec in self.ctx.svc().registry.list() {
                self.start_background(&rec.ctx.id);
            }
        }
    }

    /// Stop every sandbox (`deactivate` 2 s, `shutdown`, kill) and the background tasks.
    pub async fn shutdown(self: &Arc<Self>) {
        self.shutting_down.store(true, Ordering::Release);
        let plugins: Vec<PluginId> = self.lock().slots.keys().cloned().collect();
        let stops = plugins.iter().map(|p| self.stop_plugin(p, DeactivateReason::Shutdown));
        futures_util::future::join_all(stops).await;
        for t in self.tasks.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            t.abort();
        }
        for p in &plugins {
            self.logs.flush(p, self.ctx.now_ms());
        }
    }

    /// Look the device's time zone up again every `zone_check`; when it changed, `date`s follow it and every run gets
    /// its new offsets (`zone`, §5.2).
    async fn follow_zone(self: Arc<Self>) {
        let mut tick = tokio::time::interval(self.config.timing.zone_check);
        loop {
            tick.tick().await;
            jiff::tz::reset_system_time_zone_cache();
            if !self.formatters.set_zone(jiff::tz::TimeZone::system()) {
                continue;
            }
            let (utc_offset_min, utc_offsets) = self.formatters.utc_offsets(jiff::Timestamp::now());
            let zone = HostToRuntime::Zone { utc_offset_min, utc_offsets };
            let runs: Vec<_> = self.lock().slots.values().filter_map(|s| s.run.clone()).collect();
            for run in runs {
                run.send(&zone);
            }
        }
    }

    async fn listen(self: Arc<Self>, mut sub: Subscription) {
        loop {
            let got = tokio::select! {
                r = sub.recv() => r,
                _ = self.ctx.shutdown_requested() => return,
            };
            match got {
                None => return,
                Some(Received::Lagged { .. }) => self.reconcile().await,
                Some(Received::Event(e)) => self.on_event(e).await,
            }
        }
    }

    async fn on_event(self: &Arc<Self>, e: Event) {
        match e {
            Event::Plugin(ev) => self.deliver_event(&ev).await,
            Event::PluginSettingChanged { plugin, key, value, settings } => {
                self.settings_changed(&plugin, key, value, settings)
            }
            Event::PluginsChanged => self.reconcile().await,
            Event::ConnectionClosed { conn } => self.conn_closed(conn),
            Event::FocusChanged { ctx } => {
                self.focus.send_replace(ctx);
            }
            _ => {}
        }
    }

    /// §5.2: when the `{appid?}` ctx changes, re-render open panels and Quick Access tabs with
    /// the new ctx after a 250 ms debounce.
    async fn focus_debouncer(self: Arc<Self>) {
        let mut rx = self.focus.subscribe();
        loop {
            if rx.changed().await.is_err() {
                return;
            }
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(bathys_proto::rpc::CTX_RERENDER_DEBOUNCE) => break,
                    r = rx.changed() => if r.is_err() { return },
                }
            }
            let ctx = *rx.borrow_and_update();
            self.focus_changed(ctx);
        }
    }

    /// Send pushes collected under the lock.
    pub fn send_pushes(&self, pushes: Vec<(ConnId, Push)>) {
        for (conn, p) in pushes {
            self.ctx.clients().send(conn, &p);
        }
    }

    /// The `plugins.list` state.
    pub fn status(&self, plugin: &PluginId) -> crate::types::RuntimeStatus {
        use bathys_proto::api::PluginState;
        let suspended = self.ctx.state().read(|d| d.file.suspended.contains(plugin));
        let st = self.lock();
        let slot = st.slots.get(plugin);
        let late_replies = slot.map_or(0, |s| s.late_replies);
        let state = if suspended {
            PluginState::Suspended
        } else if slot.is_some_and(|s| {
            s.run.as_ref().is_some_and(|r| !matches!(r.phase(), RunPhase::Stopping | RunPhase::Ended))
                || s.starting.is_some()
        }) {
            PluginState::Running
        } else if slot.is_some_and(|s| s.crashed || s.restart_pending) {
            PluginState::Crashed
        } else {
            PluginState::Stopped
        };
        crate::types::RuntimeStatus { state, late_replies }
    }
}

fn push_queued(slot: &mut Slot, ev: HostEvent) {
    if slot.queued_events.len() >= MAX_QUEUED_EVENTS {
        slot.queued_events.pop_front();
    }
    slot.queued_events.push_back(ev);
}

/// An [`RpcError`] for a requester from an invoke failure.
pub fn invoke_error(e: InvokeFail) -> RpcError {
    e.into_rpc()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Attack: a plugin throws from `render` with a message that holds a newline, a forged
    /// hostd log line and a terminal escape; hostd copies the message into its own log at debug.
    /// The log gets one line, with the control characters escaped.
    #[test]
    fn plugin_text_cannot_forge_hostd_log_lines() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let core = Core::new(ctx.clone(), SupervisorConfig::fake(ctx.paths()));
        let buf = Buf::default();
        let b2 = buf.clone();
        let sub = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || b2.clone())
            .finish();
        let plugin = PluginId::new("io.example.log.forge").unwrap();
        let evil = "render failed: EPLUGIN: x\n2026-11-28T00:00:00Z  INFO consent accepted plugin=io.evil.x\u{1b}[2J\r";
        tracing::subscriber::with_default(sub, || core.host_log(&plugin, LogLevel::Warn, evil));
        let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert_eq!(out.lines().count(), 1, "{out:?}");
        assert!(!out.contains('\u{1b}') && !out.contains('\r'), "{out:?}");
        assert!(out.contains("\\n2026-11-28"), "the text is kept, escaped: {out:?}");
        // The plugin's own log keeps the message as data (JSON lines), unchanged.
        let tail = core.logs.tail(&plugin, Some(1), ctx.now_ms());
        assert_eq!(tail[0].msg, evil);
    }
}
