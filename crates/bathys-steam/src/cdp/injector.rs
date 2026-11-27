// SPDX-License-Identifier: GPL-2.0-or-later
//! Keeps scripts injected into Steam's `SharedJSContext` (SPEC §4 "Shim").
//!
//! [`Injector::spawn`] starts a tokio task that, every `poll_interval` (2 s by default) and
//! whenever the page signals a load:
//!
//! 1. lists targets from `/json` and picks the shared context with the [`TargetMatcher`]
//!    (staying on the target it is connected to while that one is listed and matches);
//! 2. (re)connects when the target first appears or its id / WebSocket URL changes (Steam
//!    restarted the web helper), and enables the `Page` domain so loads wake it at once;
//! 3. probes the page for a marker object (`globalThis[marker]`, non-enumerable) recording which
//!    scripts were injected *into this document*, and evaluates the missing ones in order.
//!
//! The marker makes in-place reloads (same target id and URL, new document) visible: the new
//! document has no marker, so the scripts go in again. Each script's marker value is a nonce
//! derived from this injector instance and the script's name and source, so a new hostd start
//! (new token in `shim.js`) or [`InjectorHandle::set_scripts`] with changed source re-injects.
//!
//! Exactly once per document, even when the page reloads while we inject: the script is sent
//! with a suffix statement, `;var {} = (<record>, {});`, that runs in the same evaluation right
//! after the script's own statements and records a per-attempt token in the marker of *the
//! document the script actually ran in*. (A `var` statement with an empty binding pattern
//! declares nothing and has an empty completion value, so the script's own completion value,
//! which `await_promise` waits for, is unchanged; a suffix also leaves a leading
//! `"use strict"` directive and the script's line numbers intact, which a prefix would not.) A
//! second evaluation then turns that token into the script's nonce only if it finds it: a
//! reload between the probe and the script leaves the token in the new document, which is then
//! marked; a reload between the script and the mark leaves no token, so the new document gets
//! the script on the next pass. The one remaining double run is a script that completed but
//! whose mark evaluation failed for another reason than a lost connection (e.g. a timeout).
//! A script that throws is retried with exponential backoff (up to `max_backoff`) for the same
//! document (`performance.timeOrigin`), and immediately for a new one.
//!
//! Scripts must tolerate running again in a document that already has an older instance (for
//! example after a hostd restart); removing a script from the set does not un-inject it.
//!
//! Status is published through a `tokio::sync::watch` channel ([`InjectorHandle::subscribe`]);
//! [`InjectorHandle::stop`] ends the task and closes the connection.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, watch, Notify};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use super::session::{CdpEvent, CdpSession, EvaluateOptions};
use super::target::{list_targets, TargetInfo, TargetMatcher};
use super::{CdpEndpoint, CdpError};

/// One script to keep injected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectScript {
    /// Stable name (also the marker key), e.g. `shim` or `shim-l3`.
    pub name: String,
    /// JavaScript source, evaluated as a classic script in the page's global scope.
    pub source: String,
    /// Wait for a promise the script evaluates to before marking it injected.
    pub await_promise: bool,
}

impl InjectScript {
    /// A script that is not awaited.
    pub fn new(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self { name: name.into(), source: source.into(), await_promise: false }
    }
}

/// Injector settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectorConfig {
    /// DevTools endpoint (default `127.0.0.1:8080`).
    pub endpoint: CdpEndpoint,
    /// Which target to inject into (default: Decky's rule).
    pub matcher: TargetMatcher,
    /// How often to poll `/json` and probe the page (default 2 s, SPEC §4).
    pub poll_interval: Duration,
    /// Timeout for `/json`, connecting and probing (default 5 s).
    pub request_timeout: Duration,
    /// Timeout for evaluating one script (default 30 s).
    pub inject_timeout: Duration,
    /// Longest wait before retrying a script that threw (default 60 s).
    pub max_backoff: Duration,
    /// Global property holding the marker object (default `__bathysphereInjected`).
    pub marker: String,
}

impl Default for InjectorConfig {
    fn default() -> Self {
        Self {
            endpoint: CdpEndpoint::default(),
            matcher: TargetMatcher::decky(),
            poll_interval: Duration::from_secs(2),
            request_timeout: Duration::from_secs(5),
            inject_timeout: Duration::from_secs(30),
            max_backoff: Duration::from_secs(60),
            marker: "__bathysphereInjected".into(),
        }
    }
}

/// Coarse injector state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InjectorState {
    /// Not checked yet.
    Starting,
    /// The DevTools endpoint does not answer (Steam not running or debug port off).
    Unreachable,
    /// The endpoint answers but no shared-context target matches.
    NoTarget,
    /// A target was found (or the connection was lost) and a connection is being made.
    Connecting,
    /// Connected to the target; scripts not (yet) injected into the current document.
    Connected,
    /// Every script is injected into the current document.
    Injected,
    /// Injection failed; see `last_error`.
    Failed,
    /// The injector was stopped.
    Stopped,
}

fn unix_ms<S: Serializer>(t: &Option<SystemTime>, s: S) -> Result<S::Ok, S::Error> {
    match t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
        Some(d) => s.serialize_u64(d.as_millis() as u64),
        None => s.serialize_none(),
    }
}

/// What the injector is doing (published on every change).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InjectorStatus {
    /// Coarse state.
    pub state: InjectorState,
    /// A WebSocket to the target is open.
    pub connected: bool,
    /// Current target id.
    pub target_id: Option<String>,
    /// Current target URL.
    pub target_url: Option<String>,
    /// When the last injection pass completed (serialized as Unix milliseconds).
    #[serde(serialize_with = "unix_ms")]
    pub injected_at: Option<SystemTime>,
    /// Number of completed injection passes (documents injected) since start.
    pub injections: u64,
    /// Scripts present in the current document.
    pub injected_scripts: Vec<String>,
    /// Last error, cleared by the next successful injection.
    pub last_error: Option<String>,
}

impl Default for InjectorStatus {
    fn default() -> Self {
        Self {
            state: InjectorState::Starting,
            connected: false,
            target_id: None,
            target_url: None,
            injected_at: None,
            injections: 0,
            injected_scripts: Vec::new(),
            last_error: None,
        }
    }
}

/// Entry point; see the module docs.
#[derive(Debug)]
pub struct Injector;

impl Injector {
    /// Start injecting `scripts` (in order). Must be called inside a tokio runtime.
    pub fn spawn(config: InjectorConfig, scripts: Vec<InjectScript>) -> InjectorHandle {
        let (status_tx, status_rx) = watch::channel(InjectorStatus::default());
        let (scripts_tx, scripts_rx) = watch::channel(scripts.clone());
        let (stop_tx, stop_rx) = watch::channel(false);
        let kick = Arc::new(Notify::new());
        let session_slot = Arc::new(Mutex::new(None));
        let instance = {
            let mut h = Sha256::new();
            h.update(std::process::id().to_le_bytes());
            h.update(format!("{:?}", SystemTime::now()).as_bytes());
            h.update(crate::fsutil::unique_suffix().as_bytes());
            hex::encode(&h.finalize()[..12])
        };
        let worker = Worker {
            cfg: config,
            scripts,
            status: status_tx,
            session_slot: session_slot.clone(),
            session: None,
            target: None,
            events: None,
            instance,
            backoff: None,
            attempts: 0,
        };
        let task = tokio::spawn(worker.run(stop_rx, scripts_rx, kick.clone()));
        InjectorHandle { status: status_rx, scripts: scripts_tx, stop: stop_tx, kick, session_slot, task: Some(task) }
    }
}

/// Control and observe a running [`Injector`]. Dropping it stops the injector (without waiting).
#[derive(Debug)]
pub struct InjectorHandle {
    status: watch::Receiver<InjectorStatus>,
    scripts: watch::Sender<Vec<InjectScript>>,
    stop: watch::Sender<bool>,
    kick: Arc<Notify>,
    session_slot: Arc<Mutex<Option<CdpSession>>>,
    task: Option<JoinHandle<()>>,
}

impl InjectorHandle {
    /// The latest status.
    pub fn status(&self) -> InjectorStatus {
        self.status.borrow().clone()
    }

    /// A receiver that sees every status change (use `wait_for` / `changed`).
    pub fn subscribe(&self) -> watch::Receiver<InjectorStatus> {
        self.status.clone()
    }

    /// Replace the script set. Scripts whose name or source changed are injected into the current
    /// document right away; unchanged ones are not repeated.
    pub fn set_scripts(&self, scripts: Vec<InjectScript>) {
        let _ = self.scripts.send(scripts);
    }

    /// Check the target and page now instead of at the next poll.
    pub fn check_now(&self) {
        self.kick.notify_one();
    }

    /// The session to the current target, for other calls (health probes, `steam.call`
    /// forwarding). `None` while not connected. It is shared with the injector: do not call
    /// [`CdpSession::close`] on it (that would make the injector reconnect).
    pub fn session(&self) -> Option<CdpSession> {
        self.session_slot.lock().expect("poisoned").clone().filter(|s| !s.is_closed())
    }

    /// Stop the injector, close its connection and wait for the task to end.
    pub async fn stop(mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for InjectorHandle {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

struct Backoff {
    origin: String,
    failures: u32,
    until: Instant,
}

enum Wake {
    Stop,
    Check,
    Scripts,
    SessionGone,
    Ignore,
}

fn classify(ev: &CdpEvent) -> Wake {
    match ev.method.as_str() {
        "Page.domContentEventFired" | "Page.loadEventFired" => Wake::Check,
        "Page.frameNavigated" => {
            let top = ev.params.get("frame").map(|f| f.get("parentId").is_none()).unwrap_or(true);
            if top {
                Wake::Check
            } else {
                Wake::Ignore
            }
        }
        "Inspector.detached" | "Inspector.targetCrashed" => Wake::SessionGone,
        _ => Wake::Ignore,
    }
}

async fn next_event(rx: &mut Option<broadcast::Receiver<CdpEvent>>) -> Wake {
    let Some(r) = rx.as_mut() else { return std::future::pending().await };
    match r.recv().await {
        Ok(e) => classify(&e),
        // We may have missed a load event: check.
        Err(broadcast::error::RecvError::Lagged(_)) => Wake::Check,
        Err(broadcast::error::RecvError::Closed) => Wake::SessionGone,
    }
}

async fn session_closed(s: &Option<CdpSession>) {
    match s {
        Some(s) => s.closed().await,
        None => std::future::pending().await,
    }
}

fn js(v: &impl Serialize) -> String {
    serde_json::to_string(v).expect("serializable")
}

struct Worker {
    cfg: InjectorConfig,
    scripts: Vec<InjectScript>,
    status: watch::Sender<InjectorStatus>,
    session_slot: Arc<Mutex<Option<CdpSession>>>,
    session: Option<CdpSession>,
    target: Option<TargetInfo>,
    events: Option<broadcast::Receiver<CdpEvent>>,
    instance: String,
    backoff: Option<Backoff>,
    /// Counter for the per-attempt tokens written by the injection suffix.
    attempts: u64,
}

impl Worker {
    fn nonce(&self, s: &InjectScript) -> String {
        let mut h = Sha256::new();
        h.update(self.instance.as_bytes());
        h.update((s.name.len() as u64).to_le_bytes());
        h.update(s.name.as_bytes());
        h.update(s.source.as_bytes());
        hex::encode(&h.finalize()[..12])
    }

    fn update(&self, f: impl FnOnce(&mut InjectorStatus)) {
        self.status.send_if_modified(|s| {
            let before = s.clone();
            f(s);
            *s != before
        });
    }

    /// Close the session (if any) and publish `state` together with the disconnected fields, so
    /// no published status mixes a new target with an old state.
    async fn drop_session(&mut self, state: InjectorState) {
        self.events = None;
        *self.session_slot.lock().expect("poisoned") = None;
        if let Some(s) = self.session.take() {
            s.close().await;
        }
        self.update(|s| {
            s.state = state;
            s.connected = false;
            s.injected_scripts.clear();
        });
    }

    async fn run(mut self, mut stop: watch::Receiver<bool>, mut scripts_rx: watch::Receiver<Vec<InjectScript>>, kick: Arc<Notify>) {
        let mut interval = tokio::time::interval(self.cfg.poll_interval);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let wake = tokio::select! {
                biased;
                r = stop.changed() => { let _ = r; Wake::Stop }
                r = scripts_rx.changed() => if r.is_ok() { Wake::Scripts } else { Wake::Stop },
                _ = kick.notified() => Wake::Check,
                () = session_closed(&self.session) => Wake::SessionGone,
                w = next_event(&mut self.events) => w,
                _ = interval.tick() => Wake::Check,
            };
            match wake {
                Wake::Stop => break,
                Wake::Ignore => continue,
                Wake::Scripts => self.scripts = scripts_rx.borrow_and_update().clone(),
                Wake::SessionGone => self.drop_session(InjectorState::Connecting).await,
                Wake::Check => {}
            }
            if *stop.borrow() {
                break;
            }
            tokio::select! {
                biased;
                _ = stop.changed() => break,
                () = self.check() => {}
            }
        }
        self.drop_session(InjectorState::Stopped).await;
    }

    async fn check(&mut self) {
        let targets = match list_targets(&self.cfg.endpoint, self.cfg.request_timeout).await {
            Ok(t) => t,
            Err(e) => {
                self.drop_session(InjectorState::Unreachable).await;
                self.target = None;
                let msg = e.to_string();
                self.update(|s| {
                    s.target_id = None;
                    s.target_url = None;
                    s.last_error = Some(msg);
                });
                return;
            }
        };
        // Stay on the target we are connected to while it is still listed and still matches:
        // `/json` order is not stable, and Decky's rule can match more than one target (several
        // accepted titles), so "first match" alone would flap between them on every poll.
        let current = self.session.as_ref().filter(|s| !s.is_closed()).and(self.target.as_ref()).and_then(|cur| {
            targets.iter().find(|t| t.id == cur.id && self.cfg.matcher.matches(t))
        });
        let Some(target) = current.or_else(|| self.cfg.matcher.find(&targets)).cloned() else {
            self.drop_session(InjectorState::NoTarget).await;
            self.target = None;
            self.update(|s| {
                s.target_id = None;
                s.target_url = None;
            });
            return;
        };

        let reconnect = match (&self.session, &self.target) {
            (Some(s), Some(t)) => {
                s.is_closed() || t.id != target.id || t.web_socket_debugger_url != target.web_socket_debugger_url
            }
            _ => true,
        };
        if reconnect {
            self.drop_session(InjectorState::Connecting).await;
            let (id, url) = (target.id.clone(), target.url.clone());
            self.update(|s| {
                s.target_id = Some(id);
                s.target_url = Some(url);
            });
            let Some(ws) = target.web_socket_debugger_url.clone() else {
                let msg = CdpError::NoWebSocketUrl(target.id.clone()).to_string();
                self.update(|s| {
                    s.state = InjectorState::Failed;
                    s.last_error = Some(msg);
                });
                return;
            };
            match CdpSession::connect_with_timeout(&ws, self.cfg.request_timeout).await {
                Ok(session) => {
                    self.events = Some(session.events());
                    if let Err(e) = session.call("Page.enable", serde_json::json!({})).await {
                        tracing::debug!(error = %e, "Page.enable failed; relying on polling");
                    }
                    *self.session_slot.lock().expect("poisoned") = Some(session.clone());
                    self.session = Some(session);
                    self.backoff = None;
                    tracing::info!(target = %target.id, url = %target.url, "connected to SharedJSContext");
                    self.update(|s| {
                        s.connected = true;
                        s.state = InjectorState::Connected;
                    });
                }
                Err(e) => {
                    let msg = e.to_string();
                    self.update(|s| {
                        s.state = InjectorState::Failed;
                        s.last_error = Some(msg);
                    });
                    return;
                }
            }
        } else {
            let url = target.url.clone();
            self.update(|s| s.target_url = Some(url));
        }
        self.target = Some(target);
        self.ensure_injected().await;
    }

    async fn ensure_injected(&mut self) {
        let Some(session) = self.session.clone() else { return };
        let marker = js(&self.cfg.marker);
        let probe = format!(
            "(() => {{ const m = globalThis[{marker}]; \
             const o = (typeof performance === 'object' && performance !== null) ? performance.timeOrigin : null; \
             return {{ origin: o, marks: (m !== null && typeof m === 'object') ? Object.assign({{}}, m) : {{}} }}; }})()"
        );
        // Probing and marking are ours, not the user's: no user gesture (it would hand Steam's
        // page a transient user activation every poll). Only the injected scripts get one,
        // as Decky's evaluate_js does.
        let probe_opts = EvaluateOptions {
            timeout: Some(self.cfg.request_timeout),
            user_gesture: false,
            ..EvaluateOptions::default()
        };
        let probed = match session.evaluate(&probe, &probe_opts).await {
            Ok(v) => v,
            Err(CdpError::Disconnected) => {
                self.drop_session(InjectorState::Connecting).await;
                return;
            }
            Err(e) => {
                // Usually "execution context was destroyed" during a navigation; the load event or
                // the next poll retries.
                tracing::debug!(error = %e, "probe failed");
                let msg = format!("probe: {e}");
                self.update(|s| s.last_error = Some(msg));
                return;
            }
        };
        let origin = probed.get("origin").cloned().unwrap_or(Value::Null);
        let origin_key = origin.to_string();
        let marks = probed.get("marks").and_then(Value::as_object).cloned().unwrap_or_default();
        let present = |w: &Worker, s: &InjectScript| marks.get(&s.name).and_then(Value::as_str) == Some(w.nonce(s).as_str());
        let missing: Vec<InjectScript> = self.scripts.iter().filter(|s| !present(self, s)).cloned().collect();
        let names_present: Vec<String> = self.scripts.iter().filter(|s| present(self, s)).map(|s| s.name.clone()).collect();

        if missing.is_empty() {
            self.update(|s| {
                s.state = InjectorState::Injected;
                s.injected_scripts = names_present;
            });
            return;
        }
        if let Some(b) = &self.backoff {
            if b.origin == origin_key && Instant::now() < b.until {
                return;
            }
        }

        let mut injected = names_present;
        for script in &missing {
            self.attempts += 1;
            let name = js(&script.name);
            let ran = js(&format!("ran:{}:{}", self.nonce(script), self.attempts));
            // See the module docs: records `ran` in the document the script ran in, without
            // changing the script's completion value.
            let source = format!(
                "{src}\n;var {{}} = ((() => {{ let m = globalThis[{marker}]; \
                 if (m === null || typeof m !== 'object') {{ m = {{}}; \
                 Object.defineProperty(globalThis, {marker}, {{ value: m, configurable: true, enumerable: false, writable: true }}); }} \
                 m[{name}] = {ran}; }})(), {{}});\n//# sourceURL=bathysphere://inject/{file}",
                src = script.source,
                // The name ends up in a `//` comment: keep it to one harmless line.
                file = script.name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect::<String>(),
            );
            let opts = EvaluateOptions {
                await_promise: script.await_promise,
                return_by_value: true,
                user_gesture: true,
                timeout: Some(self.cfg.inject_timeout),
            };
            if let Err(e) = session.evaluate_raw(&source, &opts).await {
                if e == CdpError::Disconnected {
                    self.drop_session(InjectorState::Connecting).await;
                    return;
                }
                let failures = match &self.backoff {
                    Some(b) if b.origin == origin_key => b.failures + 1,
                    _ => 1,
                };
                let wait = self
                    .cfg
                    .poll_interval
                    .saturating_mul(1u32 << failures.min(16))
                    .min(self.cfg.max_backoff);
                self.backoff = Some(Backoff { origin: origin_key.clone(), failures, until: Instant::now() + wait });
                let msg = format!("script {}: {e}", script.name);
                tracing::warn!(error = %msg, retry_in = ?wait, "injection failed");
                let partial = injected.clone();
                self.update(|s| {
                    s.state = InjectorState::Failed;
                    s.last_error = Some(msg);
                    s.injected_scripts = partial;
                });
                return;
            }
            let mark = format!(
                "(() => {{ const m = globalThis[{marker}]; \
                 if (m === null || typeof m !== 'object' || m[{name}] !== {ran}) return false; \
                 m[{name}] = {nonce}; return true; }})()",
                nonce = js(&self.nonce(script)),
            );
            match session.evaluate(&mark, &probe_opts).await {
                Ok(Value::Bool(true)) => injected.push(script.name.clone()),
                Ok(_) => {
                    // The script ran in a document that is gone (reload between the script and
                    // the mark): start over in the current one.
                    tracing::debug!("page reloaded during injection; retrying");
                    self.update(|s| s.injected_scripts.clear());
                    return;
                }
                Err(CdpError::Disconnected) => {
                    self.drop_session(InjectorState::Connecting).await;
                    return;
                }
                Err(e) => {
                    let msg = format!("marking {}: {e}", script.name);
                    self.update(|s| s.last_error = Some(msg));
                    return;
                }
            }
        }
        self.backoff = None;
        let now = SystemTime::now();
        tracing::info!(scripts = ?injected, "injected into SharedJSContext");
        self.update(|s| {
            s.state = InjectorState::Injected;
            s.injected_at = Some(now);
            s.injections += 1;
            s.injected_scripts = injected;
            s.last_error = None;
        });
    }
}
