// SPDX-License-Identifier: GPL-2.0-or-later
//! One sandbox run: the §5.2 protocol driver.
//!
//! A run is one runtime process of one plugin. [`launch`] starts it through the
//! [`crate::launcher::RuntimeLauncher`], sends `init` (with `memoryLimitMb`) and waits for
//! `ready`. Then one actor task per run owns the process and reads its stdout:
//!
//! - every line is decoded strictly ([`bathys_proto::rpc::decode_runtime_line`]); a violation
//!   (bad JSON, unknown `t`, a bad envelope, an over-long line, a lone surrogate, more than 1,000
//!   active timers) kills the sandbox, writes `protocol error` to the plugin's log and counts as
//!   a crash (§4);
//! - `call`: a task per call runs [`crate::broker::Broker::call`] and writes the `result`, so
//!   calls are answered in order of completion; an id that is still pending gets `EINVAL`; a
//!   `backend.call` the broker admitted goes to the run's backend ([`super::backend`]), whose
//!   reply finishes it ([`RunShared::finish_call`]);
//! - `reply`: resolves the pending invoke, with a tree seq taken as its line is read (a `tree`
//!   read after a `render` reply is newer than the reply's tree); a reply whose invoke is no
//!   longer pending (it timed out or was never sent) is dropped and counted (`lateReplies`);
//! - `tree`: handed to the supervisor ([`super::lifecycle::Core::on_tree`]), which drops trees for
//!   instances and modals that are not open;
//! - `timer.set` / `timer.clear`: host-side one-shot timers (≤ 1,000 active, else a violation),
//!   fired as `timer` messages; they never keep a sandbox alive;
//! - `log`: to the plugin's log book (50 lines/s, 4 KiB per line).
//!
//! Host → runtime lines go through one writer task in order; a runtime that stops reading its
//! input (more than [`MAX_QUEUED_BYTES`] queued) is killed. [`RunShared::invoke`] sends an
//! `invoke` and waits for its `reply` with the §5.2 timeout, whose clock is paused while a host
//! dialog or modal of the plugin is open for the 30 s invokes. A timed-out invoke fails with
//! `ETIMEDOUT`; it is not a crash.
//!
//! When the process ends (EOF on stdout, a kill, or a requested stop), every pending invoke fails
//! and the supervisor learns why ([`super::lifecycle::Core::run_ended`]): an end it did not ask for is
//! a crash, classified from the exit status and the sandbox's stderr lines (`BATHYS-TRAP`,
//! `BATHYS-CRASH`, …). Nothing here ever logs broker params or results (§4).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio::time::{Duration, Instant};

use bathys_proto::rpc::broker::{methods::BackendCall, parse_params};
use bathys_proto::rpc::{
    decode_runtime_line, encode_line, invoke_methods, ErrorCode, HostToRuntime, Invoke, LineSplitter, LogLevel,
    Outcome, RpcError, RuntimeToHost, MAX_ACTIVE_TIMERS,
};
use bathys_sandbox::cpu::{tree_cpu_time, CpuShareGuard};
use bathys_sandbox::{parse_stderr_line, CgroupLimits, SandboxExit, StderrLine};

use super::backend::Backend;
use super::lifecycle::Core;
use crate::launcher::{LaunchError, LaunchSpec, RuntimeChild, RuntimeProcess};
use crate::types::{rpc_err, CallCtx, Locale, PluginCtx, RunId};

/// A runtime that has this much host → runtime data queued is not reading its input; it is
/// killed (counts as a crash).
pub const MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;
/// Broker calls of one run that may be pending at once; more are answered `ERATE` (the broker's
/// own limits normally answer long before).
pub const MAX_PENDING_CALLS: usize = 1024;
/// stderr lines of one run that reach the plugin's log (the rest are counted, not kept).
const MAX_STDERR_LINES: usize = 64;
/// One stderr line is cut to this many bytes.
const MAX_STDERR_LINE_BYTES: usize = 4096;
/// After stdout closes, how long the process may take to exit before it is killed (so its own
/// exit code is seen).
const EXIT_AFTER_EOF: Duration = Duration::from_secs(1);
/// How often a paused invoke clock re-checks whether the plugin still has a dialog or modal.
const PAUSE_POLL: Duration = Duration::from_millis(100);

/// Where a run is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunPhase {
    /// `init` sent, waiting for `ready` (and `activate`).
    Starting,
    /// Serving.
    Ready,
    /// A stop was requested (`deactivate`, `shutdown`, kill).
    Stopping,
    /// The process is gone.
    Ended,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEnd {
    /// The supervisor asked for it (idle stop, `stop_plugin`, shutdown): not a crash.
    pub expected: bool,
    /// Plain-words reason for the plugin's log.
    pub reason: String,
}

/// Why an invoke has no reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvokeFail {
    /// The plugin answered with an error, the invoke timed out, or it could not be sent.
    Rpc(RpcError),
    /// The run ended before the reply (`expected`: a stop the supervisor asked for).
    Gone {
        /// The end was requested.
        expected: bool,
    },
}

impl InvokeFail {
    /// The error a requester sees.
    pub fn into_rpc(self) -> RpcError {
        match self {
            InvokeFail::Rpc(e) => e,
            InvokeFail::Gone { expected: true } => rpc_err(ErrorCode::Ebusy, "the plugin is stopping; try again"),
            InvokeFail::Gone { expected: false } => rpc_err(ErrorCode::Eplugin, "the plugin stopped unexpectedly"),
        }
    }
}

/// Is the invoke clock paused now (a host dialog or modal of the plugin is open)?
pub type PauseCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// A sent invoke's reply channel and its method (some keep no sandbox running, §4).
type Waiter = (oneshot::Sender<(Outcome, u64)>, &'static str);

/// What the supervisor and the run's tasks share.
pub struct RunShared {
    /// Run id.
    pub id: RunId,
    /// The plugin context this run was started with.
    pub plugin: Arc<PluginCtx>,
    /// The `init` locale (delivered `date`/`number` formatting).
    pub locale: Locale,
    /// The plugin's Python backend (§5.5), or why it does not run here; `None` without manifest `backend`.
    pub backend: Option<Result<Arc<Backend>, String>>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    drained: Arc<Notify>,
    kill: mpsc::UnboundedSender<String>,
    pending: Mutex<HashMap<u64, Waiter>>,
    next_invoke: AtomicU64,
    pending_calls: Mutex<HashSet<u64>>,
    subscriptions: Mutex<Vec<String>>,
    phase: watch::Sender<RunPhase>,
    expected_end: AtomicBool,
    uninstall: AtomicBool,
    end: watch::Sender<Option<RunEnd>>,
    idle_since: Mutex<Option<Instant>>,
    diagnostic: Mutex<Option<String>>,
    core: std::sync::Weak<Core>,
    ready: watch::Sender<Readiness>,
}

impl std::fmt::Debug for RunShared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunShared").field("id", &self.id).field("plugin", &self.plugin.id).finish_non_exhaustive()
    }
}

/// An invoke that was sent and waits for its reply. Dropping it forgets the invoke (a reply
/// that arrives later counts as late).
pub struct PendingInvoke {
    run: Arc<RunShared>,
    id: u64,
    method: &'static str,
    rx: oneshot::Receiver<(Outcome, u64)>,
}

impl Drop for PendingInvoke {
    fn drop(&mut self) {
        self.run.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.id);
    }
}

impl PendingInvoke {
    /// Wait for the reply, at most `timeout` (counted only while `paused` says no, when given):
    /// its value and the tree seq taken as its line was read (a `tree` read after it is newer).
    pub async fn wait(mut self, timeout: Duration, paused: Option<PauseCheck>) -> Result<(Value, u64), InvokeFail> {
        let mut left = timeout;
        loop {
            let paused_now = paused.as_ref().is_some_and(|p| p());
            let step = if paused.is_some() { left.min(PAUSE_POLL) } else { left };
            let t0 = Instant::now();
            match tokio::time::timeout(step, &mut self.rx).await {
                Ok(Ok((Outcome::Ok(v), seq))) => return Ok((v, seq)),
                Ok(Ok((Outcome::Err(e), _))) => return Err(InvokeFail::Rpc(e)),
                Ok(Err(_)) => return Err(InvokeFail::Gone { expected: self.run.expected_end.load(Ordering::Acquire) }),
                Err(_) => {
                    if !paused_now {
                        left = left.saturating_sub(t0.elapsed());
                    }
                    if left.is_zero() {
                        let msg = format!("`{}` timed out after {} ms", self.method, timeout.as_millis());
                        // §5.2: a timed-out invoke is logged (it is not a crash).
                        if let Some(core) = self.run.core.upgrade() {
                            core.host_log(&self.run.plugin.id, LogLevel::Warn, &msg);
                        }
                        return Err(InvokeFail::Rpc(rpc_err(ErrorCode::Etimedout, msg)));
                    }
                }
            }
        }
    }
}

impl RunShared {
    /// Current phase.
    pub fn phase(&self) -> RunPhase {
        *self.phase.borrow()
    }

    /// A receiver for phase changes.
    pub fn watch_phase(&self) -> watch::Receiver<RunPhase> {
        self.phase.subscribe()
    }

    /// A receiver that resolves once the run ended.
    pub fn watch_end(&self) -> watch::Receiver<Option<RunEnd>> {
        self.end.subscribe()
    }

    /// Has the run ended?
    pub fn ended(&self) -> bool {
        self.end.borrow().is_some()
    }

    /// The runtime subscription set (`events.subscribe`).
    pub fn subscriptions(&self) -> Vec<String> {
        self.subscriptions.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Replace the runtime subscription set; returns the previous one.
    pub fn set_subscriptions(&self, names: Vec<String>) -> Vec<String> {
        std::mem::replace(&mut *self.subscriptions.lock().unwrap_or_else(|p| p.into_inner()), names)
    }

    /// Invokes waiting for a reply that keep the sandbox running (§4: not `backend.event` and `steam.callback`, which
    /// only the plugin's own backend and registrations cause).
    pub fn pending_invokes(&self) -> usize {
        let pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        pending
            .values()
            .filter(|(_, m)| ![invoke_methods::BACKEND_EVENT, invoke_methods::STEAM_CALLBACK].contains(m))
            .count()
    }

    /// `backend.event` invokes waiting for a reply.
    pub fn pending_events(&self) -> usize {
        let pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        pending.values().filter(|(_, m)| *m == invoke_methods::BACKEND_EVENT).count()
    }

    /// When the run became idle (the supervisor's idle-stop bookkeeping).
    pub fn idle_since(&self) -> &Mutex<Option<Instant>> {
        &self.idle_since
    }

    /// Queue one host → runtime line. `false` when the run is gone or not reading (then it is
    /// being killed).
    fn send_line(&self, line: Vec<u8>) -> bool {
        let n = line.len();
        if self.queued.fetch_add(n, Ordering::AcqRel) + n > MAX_QUEUED_BYTES {
            let _ = self.kill.send("the plugin is not reading its input".into());
            return false;
        }
        if self.out.send(line).is_err() {
            self.queued.fetch_sub(n, Ordering::AcqRel);
            return false;
        }
        true
    }

    pub(super) fn send(&self, msg: &HostToRuntime) -> bool {
        match encode_line(msg) {
            Ok(line) => self.send_line(line),
            Err(e) => {
                tracing::error!(plugin = %self.plugin.id, error = %e, "cannot encode a host message");
                false
            }
        }
    }

    /// Answer call `id` with `lines` (a large `backend.call` result's parts, §5.5) at the pace the runtime reads
    /// them: each waits until at most half of [`MAX_QUEUED_BYTES`] is queued, so the lines of other calls still fit.
    pub async fn finish_call(&self, id: u64, lines: Vec<Vec<u8>>) {
        for line in lines {
            loop {
                let drained = self.drained.notified();
                tokio::pin!(drained);
                drained.as_mut().enable();
                let room = self.queued.load(Ordering::Acquire) + line.len() <= MAX_QUEUED_BYTES / 2;
                if room || self.phase() == RunPhase::Ended {
                    break;
                }
                drained.await;
            }
            if !self.send_line(line) {
                break;
            }
        }
        self.pending_calls.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
    }

    /// Ask the actor to kill the process now (`reason` for the log; the end is unexpected unless
    /// a stop was requested before).
    pub fn kill(&self, reason: impl Into<String>) {
        let _ = self.kill.send(reason.into());
    }

    /// Send `invoke` now (lines keep their order) and return the waiter. Stopping runs accept
    /// only `deactivate`.
    pub fn send_invoke(self: &Arc<Self>, inv: &Invoke) -> Result<PendingInvoke, InvokeFail> {
        let method = inv.method();
        match self.phase() {
            RunPhase::Ended => return Err(InvokeFail::Gone { expected: self.expected_end.load(Ordering::Acquire) }),
            RunPhase::Stopping if method != bathys_proto::rpc::invoke_methods::DEACTIVATE => {
                return Err(InvokeFail::Gone { expected: self.expected_end.load(Ordering::Acquire) });
            }
            _ => {}
        }
        let id = self.next_invoke.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).insert(id, (tx, method));
        let pending = PendingInvoke { run: self.clone(), id, method, rx };
        let line = encode_line(&HostToRuntime::invoke(id, inv))
            .map_err(|_| InvokeFail::Rpc(rpc_err(ErrorCode::Einval, format!("`{method}` is too large to send"))))?;
        if !self.send_line(line) {
            return Err(InvokeFail::Gone { expected: self.expected_end.load(Ordering::Acquire) });
        }
        Ok(pending)
    }

    /// Send `invoke` and wait for its `reply` ([`PendingInvoke::wait`]).
    pub async fn invoke(
        self: &Arc<Self>,
        inv: &Invoke,
        timeout: Duration,
        paused: Option<PauseCheck>,
    ) -> Result<(Value, u64), InvokeFail> {
        self.send_invoke(inv)?.wait(timeout, paused).await
    }

    /// Request a clean stop: `deactivate` (`deactivate_timeout`), `shutdown`, then a kill after
    /// `grace`; the backend's stop follows (with `_uninstall` when `uninstall`). Returns once both processes are gone.
    pub async fn stop(self: &Arc<Self>, deactivate_timeout: Duration, grace: Duration, uninstall: bool) {
        self.expected_end.store(true, Ordering::Release);
        self.uninstall.store(uninstall, Ordering::Release);
        let mut end = self.watch_end();
        if end.borrow().is_some() {
            return;
        }
        let was_ready = self.phase() == RunPhase::Ready;
        self.phase.send_if_modified(|p| {
            let change = !matches!(*p, RunPhase::Ended | RunPhase::Stopping);
            if change {
                *p = RunPhase::Stopping;
            }
            change
        });
        if was_ready {
            if let Err(InvokeFail::Rpc(e)) = self.invoke(&Invoke::Deactivate, deactivate_timeout, None).await {
                tracing::debug!(plugin = %self.plugin.id, code = %e.code, "deactivate failed");
            }
        }
        self.send(&HostToRuntime::Shutdown);
        let waited = tokio::time::timeout(grace, async {
            while end.borrow_and_update().is_none() {
                if end.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        if waited.is_err() {
            self.kill("did not exit after shutdown");
        }
        while end.borrow_and_update().is_none() {
            if end.changed().await.is_err() {
                break;
            }
        }
    }
}

/// Why a run could not be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartFail {
    /// No sandbox on this device (fail closed): not a crash.
    Unavailable(String),
    /// The launch itself failed before a run existed: a crash the caller accounts for.
    LaunchFailed(String),
    /// The run ended during start-up: a crash already reported through
    /// [`super::lifecycle::Core::run_ended`].
    Ended(String),
}

/// What [`launch`] needs besides the core.
pub struct LaunchArgs {
    /// Run id.
    pub id: RunId,
    /// Plugin.
    pub plugin: Arc<PluginCtx>,
    /// `init` locale.
    pub locale: Locale,
    /// The `init` message (with `memoryLimitMb`).
    pub init: HostToRuntime,
    /// Wasm memory cap.
    pub memory_limit_mb: u32,
    /// `ready` must arrive within this.
    pub ready_timeout: Duration,
    /// [`RunShared::backend`].
    pub backend: Option<Result<Arc<Backend>, String>>,
}

/// Start the runtime, send `init`, and wait for `ready`. The actor keeps running afterwards;
/// the returned run is [`RunPhase::Starting`] until the caller marks it ready
/// ([`mark_ready`]) after `activate`.
pub async fn launch(core: &Arc<Core>, args: LaunchArgs) -> Result<Arc<RunShared>, StartFail> {
    let spec = LaunchSpec {
        plugin: args.plugin.id.clone(),
        package_dir: args.plugin.package_dir.clone(),
        memory_limit_mb: args.memory_limit_mb,
    };
    let process = match core.config.launcher.launch(&spec).await {
        Ok(p) => p,
        Err(LaunchError::Unavailable(m)) => return Err(StartFail::Unavailable(m)),
        Err(LaunchError::Failed(m) | LaunchError::OverQuota(m)) => return Err(StartFail::LaunchFailed(m)),
    };
    if let Some(r) = &process.isolation {
        core.note_isolation(r);
    }
    // D-NO-CGROUP-CPU: without a scope nothing else bounds the sandbox's total CPU time.
    let cpu_guard = process.isolation.as_ref().filter(|r| !r.cgroup).map(|_| {
        let percent = CgroupLimits::for_memory_limit(args.memory_limit_mb).cpu_quota_percent;
        CpuShareGuard::new(core.config.timing.cpu_window, percent)
    });
    let RuntimeProcess { stdin, stdout, stderr, child, isolation: _ } = process;
    let stdin = tokio::process::ChildStdin::from_std(stdin);
    let stdout = tokio::process::ChildStdout::from_std(stdout);
    let stderr = tokio::process::ChildStderr::from_std(stderr);
    let (Ok(stdin), Ok(stdout), Ok(stderr)) = (stdin, stdout, stderr) else {
        let mut child = child;
        let _ = child.kill();
        let _ = tokio::task::spawn_blocking(move || child.wait()).await;
        return Err(StartFail::LaunchFailed("cannot attach to the runtime's pipes".into()));
    };
    let (out_tx, out_rx) = mpsc::unbounded_channel();
    let (kill_tx, kill_rx) = mpsc::unbounded_channel();
    let queued = Arc::new(AtomicUsize::new(0));
    let drained = Arc::new(Notify::new());
    let shared = Arc::new(RunShared {
        id: args.id,
        plugin: args.plugin.clone(),
        locale: args.locale,
        backend: args.backend,
        out: out_tx,
        queued: queued.clone(),
        drained: drained.clone(),
        kill: kill_tx,
        pending: Mutex::new(HashMap::new()),
        next_invoke: AtomicU64::new(1),
        pending_calls: Mutex::new(HashSet::new()),
        subscriptions: Mutex::new(Vec::new()),
        phase: watch::channel(RunPhase::Starting).0,
        expected_end: AtomicBool::new(false),
        uninstall: AtomicBool::new(false),
        end: watch::channel(None).0,
        idle_since: Mutex::new(None),
        diagnostic: Mutex::new(None),
        core: Arc::downgrade(core),
        ready: watch::channel(Readiness::Waiting).0,
    });
    let writer = tokio::spawn(writer(stdin, out_rx, queued, drained));
    let stderr_task = tokio::spawn(stderr_reader(core.clone(), shared.clone(), stderr));
    let mut ready = shared.ready.subscribe();
    tokio::spawn(actor(core.clone(), shared.clone(), stdout, child, kill_rx, writer, stderr_task, cpu_guard));

    let init_ok = encode_line(&args.init).map(|l| shared.send_line(l)).unwrap_or(false);
    if !init_ok {
        shared.kill("could not send init");
    }
    // Only now, so the backend's events are queued after `init`, the runtime's first line (§5.2).
    if let Some(Ok(b)) = &shared.backend {
        b.attach(&shared);
    }
    let got_ready = tokio::time::timeout(args.ready_timeout, async {
        loop {
            match *ready.borrow_and_update() {
                Readiness::Ready => return true,
                Readiness::Ended => return false,
                Readiness::Waiting => {}
            }
            if ready.changed().await.is_err() {
                return false;
            }
        }
    })
    .await;
    match got_ready {
        Ok(true) => Ok(shared),
        Ok(false) => Err(StartFail::Ended(shared.end_reason().unwrap_or_else(|| "exited before ready".into()))),
        Err(_) => {
            shared.kill(format!("no `ready` within {} ms", args.ready_timeout.as_millis()));
            let mut end = shared.watch_end();
            while end.borrow_and_update().is_none() {
                if end.changed().await.is_err() {
                    break;
                }
            }
            Err(StartFail::Ended(shared.end_reason().unwrap_or_else(|| "no `ready`".into())))
        }
    }
}

/// `ready` was received / the run ended before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Readiness {
    Waiting,
    Ready,
    Ended,
}

impl RunShared {
    /// The end reason once ended.
    pub fn end_reason(&self) -> Option<String> {
        self.end.borrow().as_ref().map(|e| e.reason.clone())
    }
}

/// Mark a started run ready (after `activate`); `false` when it already ended or is stopping.
pub fn mark_ready(run: &RunShared) -> bool {
    run.phase.send_if_modified(|p| {
        if *p == RunPhase::Starting {
            *p = RunPhase::Ready;
            true
        } else {
            false
        }
    })
}

/// Write queued lines in order; `drained` is told whenever bytes left the queue.
pub(super) async fn writer(
    mut stdin: tokio::process::ChildStdin,
    mut rx: mpsc::UnboundedReceiver<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    drained: Arc<Notify>,
) {
    while let Some(line) = rx.recv().await {
        let n = line.len();
        let r = stdin.write_all(&line).await;
        queued.fetch_sub(n, Ordering::AcqRel);
        drained.notify_waiters();
        if r.is_err() {
            break;
        }
        if rx.is_empty() && stdin.flush().await.is_err() {
            break;
        }
    }
}

async fn stderr_reader(core: Arc<Core>, run: Arc<RunShared>, mut stderr: tokio::process::ChildStderr) {
    let mut buf = vec![0u8; 8192];
    let mut line = Vec::new();
    let mut skipping = false;
    let mut kept = 0usize;
    let mut extra = 0u64;
    loop {
        let n = match stderr.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &buf[..n] {
            if b == b'\n' {
                if !skipping || !line.is_empty() {
                    handle_stderr_line(&core, &run, &line, &mut kept, &mut extra);
                }
                line.clear();
                skipping = false;
            } else if line.len() < MAX_STDERR_LINE_BYTES {
                line.push(b);
            } else {
                skipping = true;
            }
        }
    }
    if !line.is_empty() {
        handle_stderr_line(&core, &run, &line, &mut kept, &mut extra);
    }
    if extra > 0 {
        core.host_log(
            &run.plugin.id,
            LogLevel::Warn,
            &format!("{extra} more diagnostic lines from the sandbox were not kept"),
        );
    }
}

fn handle_stderr_line(core: &Core, run: &RunShared, line: &[u8], kept: &mut usize, extra: &mut u64) {
    let text = String::from_utf8_lossy(line);
    let text = text.trim_end_matches('\r');
    let diag = match parse_stderr_line(text) {
        StderrLine::Trap { kind, message } => Some(format!("trap: {kind}: {message}")),
        StderrLine::Crash { kind, message } => Some(format!("runtime crash: {kind}: {message}")),
        StderrLine::Error { kind, message } => Some(format!("sandbox error: {kind}: {message}")),
        StderrLine::IsolationFailed(r) => Some(format!("isolation failed: {r}")),
        StderrLine::Malformed(_) | StderrLine::Isolation(_) | StderrLine::Other(_) => None,
    };
    if let Some(d) = &diag {
        *run.diagnostic.lock().unwrap_or_else(|p| p.into_inner()) = Some(super::logs::cut(d, 512).to_owned());
    }
    if *kept >= MAX_STDERR_LINES {
        *extra += 1;
        return;
    }
    *kept += 1;
    let level = if diag.is_some() { LogLevel::Error } else { LogLevel::Warn };
    core.host_log(&run.plugin.id, level, &format!("sandbox: {text}"));
}

/// Host-side timers of one run (§5.2): one-shot, at most [`MAX_ACTIVE_TIMERS`] active.
#[derive(Debug, Default)]
struct Timers {
    by_deadline: BTreeMap<(Instant, u64), u64>,
    by_id: HashMap<u64, (Instant, u64)>,
    seq: u64,
}

impl Timers {
    /// Arm (or re-arm) `id`; `false` when that would make more than 1,000 active timers.
    fn set(&mut self, id: u64, ms: u64) -> bool {
        if let Some(k) = self.by_id.remove(&id) {
            self.by_deadline.remove(&k);
        } else if self.by_id.len() >= MAX_ACTIVE_TIMERS {
            return false;
        }
        self.seq += 1;
        let k = (Instant::now() + Duration::from_millis(ms), self.seq);
        self.by_deadline.insert(k, id);
        self.by_id.insert(id, k);
        true
    }

    fn clear(&mut self, id: u64) {
        if let Some(k) = self.by_id.remove(&id) {
            self.by_deadline.remove(&k);
        }
    }

    fn next(&self) -> Option<Instant> {
        self.by_deadline.keys().next().map(|k| k.0)
    }

    fn due(&mut self, now: Instant) -> Vec<u64> {
        let mut out = Vec::new();
        while let Some((&k, &id)) = self.by_deadline.iter().next() {
            if k.0 > now {
                break;
            }
            self.by_deadline.remove(&k);
            self.by_id.remove(&id);
            out.push(id);
        }
        out
    }
}

enum Flow {
    Continue,
    Kill(String),
}

#[allow(clippy::too_many_arguments)]
async fn actor(
    core: Arc<Core>,
    run: Arc<RunShared>,
    mut stdout: tokio::process::ChildStdout,
    mut child: Box<dyn RuntimeChild>,
    mut kill_rx: mpsc::UnboundedReceiver<String>,
    writer: tokio::task::JoinHandle<()>,
    stderr_task: tokio::task::JoinHandle<()>,
    mut cpu_guard: Option<CpuShareGuard>,
) {
    let mut splitter = LineSplitter::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut timers = Timers::default();
    let mut idle = tokio::time::interval(core.config.timing.idle_check);
    idle.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut cpu_tick = tokio::time::interval(core.config.timing.cpu_check);
    cpu_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut eof = false;
    let reason: String = 'run: loop {
        let next_timer = timers.next();
        tokio::select! {
            biased;
            k = kill_rx.recv() => {
                break 'run k.unwrap_or_else(|| "stopped".into());
            }
            r = stdout.read(&mut buf) => {
                let n = match r {
                    Ok(0) | Err(_) => { eof = true; break 'run "the runtime closed its output".into(); }
                    Ok(n) => n,
                };
                splitter.push(&buf[..n]);
                while let Some(line) = splitter.next_line() {
                    let flow = match line {
                        Ok(l) => handle_line(&core, &run, &mut timers, &l),
                        Err(e) => Flow::Kill(format!("protocol error: {e}")),
                    };
                    if let Flow::Kill(why) = flow {
                        break 'run why;
                    }
                }
            }
            _ = sleep_until_opt(next_timer), if next_timer.is_some() => {
                for id in timers.due(Instant::now()) {
                    if !run.send(&HostToRuntime::Timer { id }) {
                        break;
                    }
                }
            }
            _ = idle.tick() => {
                core.idle_tick(&run).await;
            }
            _ = cpu_tick.tick(), if cpu_guard.is_some() => {
                if let Some(why) = cpu_guard.as_mut().and_then(|g| over_cpu_share(g, child.id())) {
                    break 'run why;
                }
            }
        }
    };
    let expected = run.expected_end.load(Ordering::Acquire);
    // Nothing more will be answered: every pending invoke fails now, before waiting for the
    // process and its stderr (a lingering child can keep the pipes open for a while).
    run.pending.lock().unwrap_or_else(|p| p.into_inner()).clear();
    run.phase.send_if_modified(|p| {
        let change = *p != RunPhase::Stopping;
        if change {
            *p = RunPhase::Stopping;
        }
        change
    });
    // Let a process that closed its output exit on its own first, so its exit code is seen.
    let mut status: Option<ExitStatus> = None;
    if eof {
        let deadline = Instant::now() + EXIT_AFTER_EOF;
        loop {
            match child.try_wait() {
                Ok(Some(s)) => {
                    status = Some(s);
                    break;
                }
                Ok(None) if Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(10)).await,
                _ => break,
            }
        }
    }
    if status.is_none() {
        let _ = child.kill();
    }
    let (child, waited) = match tokio::task::spawn_blocking(move || {
        let s = child.wait();
        (child, s)
    })
    .await
    {
        Ok((c, s)) => (Some(c), s.ok()),
        Err(_) => (None, None),
    };
    let status = status.or(waited);
    writer.abort();
    let _ = tokio::time::timeout(Duration::from_millis(500), stderr_task).await;
    let exit = match (&child, status) {
        (Some(c), Some(s)) => Some(c.exit_kind(s)),
        _ => None,
    };
    drop(child);
    let diag = run.diagnostic.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let reason = describe_end(&reason, exit, diag.as_deref(), expected);
    // Every pending invoke fails now (their senders drop).
    run.pending.lock().unwrap_or_else(|p| p.into_inner()).clear();
    run.phase.send_replace(RunPhase::Ended);
    run.drained.notify_waiters();
    // §5.5: the backend stops with its runtime, before a new run may start.
    if let Some(Ok(b)) = &run.backend {
        b.stop(run.uninstall.load(Ordering::Acquire), &core.config.timing).await;
    }
    let end = RunEnd { expected, reason };
    // The supervisor learns first (slot cleared, crash counted, backoff set), then everyone
    // waiting for this run, so a waiter never sees a gone run without its backoff.
    core.run_ended(&run, end.clone()).await;
    run.end.send_replace(Some(end));
    run.ready.send_if_modified(|r| {
        let waiting = *r == Readiness::Waiting;
        if waiting {
            *r = Readiness::Ended;
        }
        waiting
    });
}

/// Sample the CPU time of the sandbox `pid` (and its descendants) into `guard`; the end reason
/// once it used more than its share (§5.1, D-NO-CGROUP-CPU). An unreadable sample (the process
/// is exiting) is skipped: its end shows on stdout.
fn over_cpu_share(guard: &mut CpuShareGuard, pid: u32) -> Option<String> {
    let cpu = tree_cpu_time(pid).ok()?;
    guard.sample(std::time::Instant::now(), cpu).map(|o| format!("the sandbox {o}"))
}

async fn sleep_until_opt(t: Option<Instant>) {
    match t {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

fn describe_end(why: &str, exit: Option<SandboxExit>, diag: Option<&str>, expected: bool) -> String {
    let exit = match exit {
        None => "exit status unknown".to_owned(),
        Some(SandboxExit::Clean) => "exit 0".to_owned(),
        Some(SandboxExit::Trap) => "trapped".to_owned(),
        Some(SandboxExit::Runtime(c)) => format!("runtime exit {c}{}", runtime_exit_meaning(c)),
        // The seccomp filter kills with SIGSYS, and abort() in the exec ends the same way (tgkill
        // is not allowed, so SIGABRT cannot be raised): the signal alone does not tell them apart.
        Some(SandboxExit::Signal(31)) => "SIGSYS (seccomp violation or abort)".to_owned(),
        Some(SandboxExit::Signal(9)) if !expected && why == "the runtime closed its output" => {
            "killed (SIGKILL; out of memory?)".to_owned()
        }
        Some(SandboxExit::Signal(s)) => format!("signal {s}"),
        Some(other) => format!("{other:?}").to_lowercase(),
    };
    match diag {
        Some(d) => format!("{why} ({exit}; {d})"),
        None => format!("{why} ({exit})"),
    }
}

fn runtime_exit_meaning(code: i32) -> &'static str {
    match code {
        2 => ": usage",
        3 => ": bad init",
        4 => ": main.js failed to load",
        5 => ": out of memory",
        6 => ": internal error",
        _ => "",
    }
}

fn handle_line(core: &Arc<Core>, run: &Arc<RunShared>, timers: &mut Timers, line: &[u8]) -> Flow {
    let msg = match decode_runtime_line(line) {
        Ok(m) => m,
        Err(e) => return Flow::Kill(e.to_string()),
    };
    match msg {
        RuntimeToHost::Ready => {
            let first = run.ready.send_if_modified(|r| {
                let first = *r == Readiness::Waiting;
                if first {
                    *r = Readiness::Ready;
                }
                first
            });
            if !first {
                core.host_log(&run.plugin.id, LogLevel::Warn, "the runtime said `ready` twice");
            }
        }
        RuntimeToHost::Call { id, m, p } => call(core, run, id, m, p),
        RuntimeToHost::Reply { id, outcome } => {
            let tx = run.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
            match tx {
                Some((tx, _)) => {
                    let _ = tx.send((outcome, core.next_tree_seq()));
                }
                None => core.late_reply(&run.plugin.id),
            }
        }
        RuntimeToHost::Tree { surface, id, inst, tree } => core.on_tree(run, surface, id, inst, tree),
        RuntimeToHost::TimerSet { id, ms } => {
            if !timers.set(id, ms) {
                return Flow::Kill(format!("protocol error: more than {MAX_ACTIVE_TIMERS} active timers"));
            }
        }
        RuntimeToHost::TimerClear { id } => timers.clear(id),
        RuntimeToHost::Log { level, msg } => core.plugin_log(&run.plugin.id, level, &msg),
    }
    Flow::Continue
}

fn call(core: &Arc<Core>, run: &Arc<RunShared>, id: u64, method: String, p: Value) {
    let refused = {
        let mut pending = run.pending_calls.lock().unwrap_or_else(|p| p.into_inner());
        if pending.contains(&id) {
            Some(rpc_err(ErrorCode::Einval, format!("call id {id} is already pending")))
        } else if pending.len() >= MAX_PENDING_CALLS {
            Some(rpc_err(ErrorCode::Erate, "too many calls in flight"))
        } else {
            pending.insert(id);
            None
        }
    };
    if let Some(e) = refused {
        run.send(&HostToRuntime::Result { id, outcome: Outcome::Err(e) });
        return;
    }
    let core = core.clone();
    let run = run.clone();
    tokio::spawn(async move {
        let cctx = CallCtx { plugin: run.plugin.clone(), run: run.id, call_id: id };
        let mut r = core.ctx.svc().broker.call(&cctx, &method, &p).await;
        // §5.5: the broker admitted a `backend.call`; it goes to the backend, whose reply finishes it.
        if r.is_ok() && method == "backend.call" {
            r = match (&run.backend, parse_params::<BackendCall>(&p)) {
                (Some(Ok(b)), Ok(params)) => match b.forward(id, params) {
                    Ok(()) => return,
                    Err(e) => Err(e),
                },
                (Some(Err(why)), _) => Err(rpc_err(ErrorCode::Enotsup, why.clone())),
                (_, Err(e)) => Err(e),
                (None, _) => Err(rpc_err(ErrorCode::Eperm, "`backend.call` needs manifest `backend`")),
            };
        }
        drop(p);
        let msg = HostToRuntime::Result { id, outcome: Outcome::from(r) };
        let line = encode_line(&msg).or_else(|_| {
            encode_line(&HostToRuntime::result_err(
                id,
                ErrorCode::Einternal,
                "the result is larger than one protocol line",
            ))
        });
        run.pending_calls.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        if let Ok(line) = line {
            run.send_line(line);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn timers_fire_in_deadline_order_and_cap() {
        let mut t = Timers::default();
        assert!(t.set(1, 50));
        assert!(t.set(2, 10));
        assert!(t.set(3, 10));
        assert!(t.set(1, 5), "re-arming replaces");
        t.clear(3);
        tokio::time::advance(Duration::from_millis(20)).await;
        assert_eq!(t.due(Instant::now()), vec![1, 2]);
        assert!(t.next().is_none());
        for id in 0..MAX_ACTIVE_TIMERS as u64 {
            assert!(t.set(id, 1000));
        }
        assert!(!t.set(5000, 1), "the 1,001st active timer is refused");
        assert!(t.set(7, 1), "re-arming an active one is fine");
    }

    #[test]
    fn end_descriptions() {
        assert_eq!(
            describe_end(
                "the runtime closed its output",
                Some(SandboxExit::Runtime(4)),
                Some("runtime crash: load: x"),
                false
            ),
            "the runtime closed its output (runtime exit 4: main.js failed to load; runtime crash: load: x)"
        );
        assert_eq!(
            describe_end("stopped", Some(SandboxExit::Signal(31)), None, false),
            "stopped (SIGSYS (seccomp violation or abort))"
        );
    }
}
