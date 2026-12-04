// SPDX-License-Identifier: GPL-2.0-or-later
//! A plugin's Python backend (§5.5): the native sandbox a run of a plugin with manifest `backend` starts beside its
//! runtime, and the lines between them.
//!
//! [`Backend::launch`] starts it through the launcher (`bathys-sandbox --native`, §5.1) and sends `init`; the run waits
//! for its `ready` ([`Backend::ready`], §4: 10 s, else a crash). One actor task reads its stdout, each line decoded
//! strictly (a violation ends it):
//! - `call`: a broker call, checked against the plugin's own grants like the runtime's (a task per call); a backend's
//!   own `backend.call` is `EPERM`;
//! - `part` and `reply`: the answer to a `decky.call` invoke ([`Backend::forward`]), written to the runtime as the
//!   result of the `backend.call` that carried it, in parts of its own when the value is over the inline rule, at
//!   the pace the runtime reads (so the backend waits instead of hostd holding its replies). At most
//!   [`MAX_PARTS_BYTES`] of one backend's parts are held at a time; past that the reply fails with `EQUOTA`;
//! - `emit`: the invoke `backend.event` to the runtime while it runs (else dropped), which keeps no sandbox running.
//!
//! Its stderr lines go to the plugin's log at level warn, under §5.2's limits. Every `quota_check` (10 s) its Decky
//! folders are summed: over their quota, or not summable twice in a row, it is stopped and its plugin suspended. The
//! run stops it once its runtime is gone ([`Backend::stop`]: `shutdown`, with `uninstall` when the plugin is
//! uninstalled, then a kill when `_unload` and `_uninstall` have had their 2 s each and the exit grace); an end the run
//! did not ask for ends the run as a crash (§4), and every call still waiting fails.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, watch, Notify};
use tokio::time::Duration;

use bathys_proto::rpc::backend::{BackendInit, BackendToHost, HostToBackend};
use bathys_proto::rpc::broker::BackendCallParams;
use bathys_proto::rpc::{
    decode_line, encode_line, BackendEventParams, ErrorCode, HostToRuntime, Invoke, LineSplitter, LogLevel, Outcome,
    RpcError, MAX_INLINE_PAYLOAD_BYTES, MAX_PARTS_BYTES,
};
use bathys_sandbox::native::{decky_usage, landlock_gaps, QUOTA_BYTES, QUOTA_ENTRIES};
use bathys_sandbox::BackendSpec;

use super::lifecycle::{Core, OVER_QUOTA};
use super::run::{writer, RunShared, MAX_PENDING_CALLS, MAX_QUEUED_BYTES};
use super::Timing;
use crate::launcher::{LaunchError, RuntimeChild, RuntimeProcess};
use crate::types::{rpc_err, CallCtx, Permission, PluginCtx, RpcResult, RunId};

/// One stderr line is cut to this many bytes (the plugin log cuts to 4 KiB as well).
const MAX_STDERR_LINE_BYTES: usize = 4096;
/// `backend.event` invokes of a run that may wait for the frontend's reply; a backend's emits past them are dropped
/// (§5.5), each with a line in the plugin's log (under §5.2's limits).
const MAX_PENDING_EVENTS: usize = 64;
/// The backend's stderr hostd reads in a second; a backend that writes more waits on its output (§5.5).
const MAX_STDERR_BYTES_PER_SECOND: usize = 64 * 1024;

/// A running backend.
pub struct Backend {
    run_id: RunId,
    plugin: Arc<PluginCtx>,
    run: OnceLock<Weak<RunShared>>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    kill: mpsc::UnboundedSender<String>,
    /// `decky.call` invokes waiting for their reply: invoke id → the runtime's `backend.call` id. `None` once the
    /// backend is gone.
    calls: Mutex<Option<HashMap<u64, u64>>>,
    next_invoke: AtomicU64,
    /// The backend's broker calls not yet answered.
    pending_calls: Mutex<HashSet<u64>>,
    /// Its three Decky folders on the host (§5.5 Files).
    dirs: Vec<PathBuf>,
    stopping: AtomicBool,
    /// `Some(true)` once `ready`, `Some(false)` when it ended before.
    ready: watch::Sender<Option<bool>>,
    gone: watch::Sender<bool>,
}

impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backend").field("plugin", &self.plugin.id).finish_non_exhaustive()
    }
}

/// `<name>` and `api_version` (§5.5 Files, Lifecycle): `plugin.json`'s, else the manifest's name and none.
fn decky_identity(package: &Path, name: &str) -> Result<(String, Option<u32>), String> {
    let json: Value = match crate::util::fs::read_limited(&package.join("plugin.json"), 64 * 1024) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("plugin.json: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(e) => return Err(format!("plugin.json: {e}")),
    };
    let name = json.get("name").map_or(Some(name), Value::as_str).ok_or("plugin.json: `name` is not text")?;
    let api_version = match json.get("api_version") {
        None => None,
        Some(v) => Some(v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("plugin.json: bad `api_version`")?),
    };
    Ok((name.to_owned(), api_version))
}

impl Backend {
    /// Start `plugin`'s backend for run `run_id` and send `init` (§5.5 Lifecycle). The declared reads are bound only
    /// with their permission, and `files/` with `files.plugin`.
    pub async fn launch(core: &Arc<Core>, run_id: RunId, plugin: &Arc<PluginCtx>) -> Result<Arc<Backend>, LaunchError> {
        let m = &plugin.manifest;
        let paths = core.ctx.paths();
        let (name, api_version) = decky_identity(&plugin.package_dir, &m.name).map_err(LaunchError::Unavailable)?;
        let granted = |p, v: &Vec<String>| if plugin.has(p) { v.clone() } else { Vec::new() };
        let spec = BackendSpec {
            exec: Default::default(),
            python: Default::default(),
            bridge: Default::default(),
            package: plugin.package_dir.clone(),
            name,
            decky_dir: paths.plugin_data_dir(&plugin.id).join("decky"),
            files: plugin.has(Permission::FilesPlugin).then(|| paths.plugin_files_dir(&plugin.id)),
            user: core.config.user.clone(),
            home: core.config.home.clone(),
            programs: m.programs.clone(),
            home_read: granted(Permission::FsHomeRead, &m.home_read),
            system_read: granted(Permission::FsSystemRead, &m.system_read),
        };
        // §5.5: the bodies the bridge's shims saved and a backend that is gone left behind (it stopped while hostd
        // fetched them) go before the next one starts.
        if let Some(files) = &spec.files {
            let _ = crate::registry::data::remove_tree(&files.join("fetched"));
        }
        let dirs = spec.decky_dirs().map(|(host, _)| host).into();
        let init = BackendInit {
            env: spec.env(&m.version.to_string(), &m.authors.join(", ")),
            api_version,
            backend: m.backend.clone().unwrap_or_default(),
            programs: m.programs.clone(),
            actions: crate::broker::actions::commands(m),
        };
        let RuntimeProcess { stdin, stdout, stderr, child, isolation } =
            core.config.launcher.launch_backend(spec).await?;
        // §5.1: health names the Landlock rules a backend's sandbox lacks, until the next backend starts.
        core.note_backends(isolation.and_then(|r| r.landlock_abi).and_then(landlock_gaps));
        let pipes = (
            tokio::process::ChildStdin::from_std(stdin),
            tokio::process::ChildStdout::from_std(stdout),
            tokio::process::ChildStderr::from_std(stderr),
        );
        let (Ok(stdin), Ok(stdout), Ok(stderr)) = pipes else {
            let mut child = child;
            let _ = child.kill();
            let _ = tokio::task::spawn_blocking(move || child.wait()).await;
            return Err(LaunchError::Failed("cannot attach to the backend's pipes".into()));
        };
        let (out, out_rx) = mpsc::unbounded_channel();
        let (kill, kill_rx) = mpsc::unbounded_channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let b = Arc::new(Backend {
            run_id,
            plugin: plugin.clone(),
            run: OnceLock::new(),
            out,
            queued: queued.clone(),
            kill,
            calls: Mutex::new(Some(HashMap::new())),
            next_invoke: AtomicU64::new(1),
            pending_calls: Mutex::new(HashSet::new()),
            dirs,
            stopping: AtomicBool::new(false),
            ready: watch::channel(None).0,
            gone: watch::channel(false).0,
        });
        let writer = tokio::spawn(writer(stdin, out_rx, queued, Arc::new(Notify::new())));
        tokio::spawn(stderr_lines(core.clone(), plugin.clone(), stderr));
        tokio::spawn(b.clone().actor(core.clone(), stdout, child, kill_rx, writer));
        if !encode_line(&HostToBackend::Init(Box::new(init))).is_ok_and(|l| b.send_line(l)) {
            b.kill("could not send init");
        }
        Ok(b)
    }

    /// The run whose results and events this backend's lines become.
    pub fn attach(&self, run: &Arc<RunShared>) {
        let _ = self.run.set(Arc::downgrade(run));
    }

    /// Wait for `ready` at most `timeout`; why not, when it does not come.
    pub async fn ready(&self, timeout: Duration) -> Result<(), String> {
        let mut rx = self.ready.subscribe();
        let ready = tokio::time::timeout(timeout, rx.wait_for(Option::is_some))
            .await
            .map(|r| r.is_ok_and(|r| *r == Some(true)));
        match ready {
            Ok(true) => Ok(()),
            Ok(false) => Err("the backend stopped before `ready`".into()),
            Err(_) => Err(format!("no `ready` from the backend within {} ms", timeout.as_millis())),
        }
    }

    fn send_line(&self, line: Vec<u8>) -> bool {
        let n = line.len();
        if self.queued.fetch_add(n, Ordering::AcqRel) + n > MAX_QUEUED_BYTES {
            self.kill("the backend is not reading its input");
            return false;
        }
        self.out.send(line).is_ok()
    }

    fn kill(&self, why: &str) {
        let _ = self.kill.send(why.to_owned());
    }

    /// What a call the backend can no longer answer fails with: `ETIMEDOUT` when the run stopped it (§4), else
    /// `EPLUGIN`.
    fn gone_error(&self) -> RpcError {
        match self.stopping.load(Ordering::Acquire) {
            true => rpc_err(ErrorCode::Etimedout, "the plugin stopped before its backend answered"),
            false => rpc_err(ErrorCode::Eplugin, "the plugin's backend stopped unexpectedly"),
        }
    }

    /// Send the runtime's `backend.call` `call` to the backend as `decky.call` (no timeout, §5.5); its reply finishes
    /// the call.
    pub fn forward(&self, call: u64, p: BackendCallParams) -> RpcResult<()> {
        let id = self.next_invoke.fetch_add(1, Ordering::Relaxed);
        let line = encode_line(&HostToBackend::Invoke { id, p })
            .map_err(|_| rpc_err(ErrorCode::Equota, "the params are over the inline payload rule"))?;
        let calls = || self.calls.lock().unwrap_or_else(|p| p.into_inner());
        match calls().as_mut() {
            Some(c) => c.insert(id, call),
            None => return Err(self.gone_error()),
        };
        // Not sent: answered here, unless the backend's end took the call and answers it.
        if !self.send_line(line) && calls().as_mut().and_then(|c| c.remove(&id)).is_some() {
            return Err(self.gone_error());
        }
        Ok(())
    }

    /// Stop it (`shutdown`, with `uninstall`), killing it once its hooks' time and `timing.exit_grace` are over.
    pub async fn stop(&self, uninstall: bool, timing: &Timing) {
        self.stopping.store(true, Ordering::Release);
        self.send_line(encode_line(&HostToBackend::Shutdown { uninstall }).expect("a short line"));
        let hooks = timing.deactivate_timeout * if uninstall { 2 } else { 1 };
        let mut gone = self.gone.subscribe();
        if tokio::time::timeout(hooks + timing.exit_grace, gone.wait_for(|g| *g)).await.is_err() {
            self.kill("did not exit after shutdown");
            let _ = gone.wait_for(|g| *g).await;
        }
    }

    async fn actor(
        self: Arc<Self>,
        core: Arc<Core>,
        mut stdout: tokio::process::ChildStdout,
        mut child: Box<dyn RuntimeChild>,
        mut kill_rx: mpsc::UnboundedReceiver<String>,
        writer: tokio::task::JoinHandle<()>,
    ) {
        let mut splitter = LineSplitter::new();
        let mut buf = vec![0u8; 64 * 1024];
        // Parts by invoke id; `None` once over the limit.
        let mut parts: HashMap<u64, Option<String>> = HashMap::new();
        let mut quota = tokio::time::interval(core.config.timing.quota_check);
        let mut over_quota = None;
        let why: String = 'run: loop {
            tokio::select! {
                biased;
                k = kill_rx.recv() => break 'run k.unwrap_or_else(|| "stopped".into()),
                _ = quota.tick() => {
                    // §5.5: summed again every `quota_check`; a sum that fails twice counts as over (fail closed).
                    let dirs = self.dirs.clone();
                    let usage = move || decky_usage(&dirs).or_else(|_| decky_usage(&dirs));
                    let over = match tokio::task::spawn_blocking(usage).await {
                        Ok(Ok((bytes, entries))) if bytes <= QUOTA_BYTES && entries <= QUOTA_ENTRIES => continue,
                        Ok(Ok((bytes, entries))) => format!("its Decky folders hold {bytes} bytes in {entries} entries"),
                        Ok(Err(e)) => format!("its Decky folders cannot be summed: {e}"),
                        Err(e) => format!("its Decky folders cannot be summed: {e}"),
                    };
                    over_quota = Some(over.clone());
                    break 'run over;
                }
                r = stdout.read(&mut buf) => {
                    let n = match r {
                        Ok(0) | Err(_) => break 'run "the backend closed its output".into(),
                        Ok(n) => n,
                    };
                    splitter.push(&buf[..n]);
                    while let Some(line) = splitter.next_line() {
                        let msg = match line.map_err(|e| e.to_string()).and_then(|l| decode_line(&l).map_err(|e| e.to_string())) {
                            Ok(m) => m,
                            Err(e) => break 'run format!("protocol error: {e}"),
                        };
                        if let Err(e) = self.handle(&core, msg, &mut parts).await {
                            break 'run format!("protocol error: {e}");
                        }
                    }
                }
            }
        };
        let _ = child.kill();
        let exit = tokio::task::spawn_blocking(move || {
            let status = child.wait();
            status.map(|s| child.exit_kind(s))
        })
        .await;
        writer.abort();
        let calls = self.calls.lock().unwrap_or_else(|p| p.into_inner()).take().unwrap_or_default();
        self.ready.send_if_modified(|r| {
            let waiting = r.is_none();
            if waiting {
                *r = Some(false);
            }
            waiting
        });
        let run = self.run.get().and_then(Weak::upgrade);
        if let Some(run) = &run {
            for call in calls.into_values() {
                run.finish_call(call, result_lines(call, Err(self.gone_error()))).await;
            }
        }
        if let Some(over) = over_quota {
            // §5.5: the plugin stays off until the user turns it on again (its stop waits for this end, so it runs apart).
            core.host_log(&self.plugin.id, LogLevel::Error, &format!("the backend was stopped: {over}"));
            let (core, plugin) = (core.clone(), self.plugin.id.clone());
            tokio::spawn(async move { core.suspend(&plugin, OVER_QUOTA).await });
        } else if !self.stopping.load(Ordering::Acquire) {
            let exit = exit.ok().and_then(Result::ok).map_or("exit status unknown".into(), |e| format!("{e:?}"));
            let why = format!("the backend stopped unexpectedly: {why} ({})", exit.to_lowercase());
            match run {
                Some(run) => run.kill(why),
                None => core.host_log(&self.plugin.id, LogLevel::Error, &why),
            }
        }
        self.gone.send_replace(true);
    }

    /// One line of the backend; `Err` is a protocol violation.
    async fn handle(
        self: &Arc<Self>,
        core: &Arc<Core>,
        msg: BackendToHost,
        parts: &mut HashMap<u64, Option<String>>,
    ) -> Result<(), String> {
        let pending = |id: &u64| {
            self.calls.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|c| c.contains_key(id))
        };
        match msg {
            BackendToHost::Ready => {
                self.ready.send_replace(Some(true));
            }
            BackendToHost::Call { id, m, p } => self.call(core, id, m, p),
            BackendToHost::Part { id, data } => {
                if !pending(&id) {
                    return Err(format!("a part for invoke {id}, which is not pending"));
                }
                let held: usize = parts.values().flatten().map(String::len).sum();
                let text = parts.entry(id).or_insert_with(|| Some(String::new()));
                match text {
                    Some(t) if held + data.len() <= MAX_PARTS_BYTES => t.push_str(&data),
                    _ => *text = None,
                }
            }
            BackendToHost::Reply { id, outcome } => {
                let call = self.calls.lock().unwrap_or_else(|p| p.into_inner()).as_mut().and_then(|c| c.remove(&id));
                let joined = parts.remove(&id);
                let Some(call) = call else {
                    core.late_reply(&self.plugin.id);
                    return Ok(());
                };
                let r = match (joined, outcome) {
                    (Some(None), _) => {
                        Err(rpc_err(ErrorCode::Equota, format!("the reply is over {MAX_PARTS_BYTES} bytes")))
                    }
                    (Some(Some(text)), Outcome::Ok(Value::Null)) => Ok(Reply::Text(text)),
                    (_, Outcome::Ok(v)) => Ok(Reply::Value(v)),
                    (_, Outcome::Err(e)) => Err(e),
                };
                if let Some(run) = self.run.get().and_then(Weak::upgrade) {
                    run.finish_call(call, result_lines(call, r)).await;
                }
            }
            BackendToHost::Emit { event, args } => match self.run.get().and_then(Weak::upgrade) {
                Some(run) if run.pending_events() >= MAX_PENDING_EVENTS => {
                    let why = format!("backend.event `{event}` dropped: {MAX_PENDING_EVENTS} wait for the frontend");
                    core.plugin_log(&self.plugin.id, LogLevel::Warn, &why);
                }
                Some(run) => {
                    let what = format!("backend.event `{event}`");
                    core.send_logged(&run, &Invoke::BackendEvent(BackendEventParams { event, args }), &what);
                }
                None => {}
            },
        }
        Ok(())
    }

    /// A broker call of the backend, answered in order of completion (as the runtime's, §5.5 Calls).
    fn call(self: &Arc<Self>, core: &Arc<Core>, id: u64, method: String, p: Value) {
        let refused = {
            let mut pending = self.pending_calls.lock().unwrap_or_else(|p| p.into_inner());
            if pending.contains(&id) {
                Some(rpc_err(ErrorCode::Einval, format!("call id {id} is already pending")))
            } else if pending.len() >= MAX_PENDING_CALLS {
                Some(rpc_err(ErrorCode::Erate, "too many calls in flight"))
            } else if method == "backend.call" {
                Some(rpc_err(ErrorCode::Eperm, "a backend does not call itself"))
            } else {
                pending.insert(id);
                None
            }
        };
        let answer = move |b: &Backend, r: RpcResult<Value>| {
            let line = encode_line(&HostToBackend::Result { id, outcome: Outcome::from(r) }).or_else(|_| {
                let e = rpc_err(ErrorCode::Einternal, "the result is larger than one protocol line");
                encode_line(&HostToBackend::Result { id, outcome: Outcome::Err(e) })
            });
            if let Ok(line) = line {
                b.send_line(line);
            }
        };
        if let Some(e) = refused {
            return answer(self, Err(e));
        }
        let me = self.clone();
        let core = core.clone();
        let cctx = CallCtx { plugin: self.plugin.clone(), run: self.run_id, call_id: id };
        tokio::spawn(async move {
            let r = core.ctx.svc().broker.call(&cctx, &method, &p).await;
            me.pending_calls.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
            answer(&me, r);
        });
    }
}

/// A backend's answer to `decky.call`: a value from its `reply` line, or the joined text of its parts.
enum Reply {
    Value(Value),
    Text(String),
}

/// The lines of the runtime's result for call `id` (§5.5): the value inline when its JSON text keeps to the inline
/// rule, else part lines whose `data`, joined, is that text (each line's `data` at most 768 KiB encoded), then the
/// result with `"v":null`.
fn result_lines(id: u64, r: RpcResult<Reply>) -> Vec<Vec<u8>> {
    let line = |outcome| {
        encode_line(&HostToRuntime::Result { id, outcome }).unwrap_or_else(|_| {
            encode_line(&HostToRuntime::result_err(id, ErrorCode::Einternal, "the error is larger than one line"))
                .expect("a short line")
        })
    };
    let text = match r {
        Ok(Reply::Text(t)) => t,
        Ok(Reply::Value(v)) => match serde_json::to_string(&v) {
            Ok(t) if t.len() > MAX_INLINE_PAYLOAD_BYTES => t,
            _ => return vec![line(Outcome::Ok(v))],
        },
        Err(e) => return vec![line(Outcome::Err(e))],
    };
    let mut lines = Vec::new();
    let (mut start, mut size) = (0, 0);
    let mut part = |data: &str| {
        lines.push(encode_line(&HostToRuntime::Part { id, data: data.to_owned() }).expect("a part fits a line"));
    };
    for (i, c) in text.char_indices() {
        // The bytes `c` takes in a JSON string.
        let n = match c {
            '"' | '\\' | '\u{8}' | '\t' | '\n' | '\u{c}' | '\r' => 2,
            c if c < ' ' => 6,
            c => c.len_utf8(),
        };
        if size + n > MAX_INLINE_PAYLOAD_BYTES {
            part(&text[start..i]);
            (start, size) = (i, 0);
        }
        size += n;
    }
    part(&text[start..]);
    lines.push(line(Outcome::Ok(Value::Null)));
    lines
}

/// The backend's stderr, line by line, into the plugin's log (§5.5: at level warn, §5.2's limits), at most
/// [`MAX_STDERR_BYTES_PER_SECOND`] a second: past that, stderr is not read until the second is over.
async fn stderr_lines(core: Arc<Core>, plugin: Arc<PluginCtx>, mut stderr: tokio::process::ChildStderr) {
    let mut buf = vec![0u8; 8192];
    let mut line = Vec::new();
    let (mut second, mut read) = (tokio::time::Instant::now(), 0);
    while let Ok(n @ 1..) = stderr.read(&mut buf).await {
        for &b in &buf[..n] {
            if b == b'\n' {
                core.plugin_log(&plugin.id, LogLevel::Warn, String::from_utf8_lossy(&line).trim_end_matches('\r'));
                line.clear();
            } else if line.len() < MAX_STDERR_LINE_BYTES {
                line.push(b);
            }
        }
        read += n;
        if read >= MAX_STDERR_BYTES_PER_SECOND {
            tokio::time::sleep_until(second + Duration::from_secs(1)).await;
        }
        if second.elapsed() >= Duration::from_secs(1) {
            (second, read) = (tokio::time::Instant::now(), 0);
        }
    }
    if !line.is_empty() {
        core.plugin_log(&plugin.id, LogLevel::Warn, &String::from_utf8_lossy(&line));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bathys_proto::rpc::decode_line;

    fn decode(lines: &[Vec<u8>]) -> Vec<HostToRuntime> {
        lines.iter().map(|l| decode_line(l).unwrap()).collect()
    }

    /// A small value goes inline; a large one in parts whose data joins to its JSON text, each line within the inline
    /// rule however much of the text JSON escapes, then the result with `"v":null`.
    #[test]
    fn a_large_result_goes_in_parts_within_the_inline_rule() {
        assert_eq!(
            decode(&result_lines(7, Ok(Reply::Value(serde_json::json!([1]))))),
            [HostToRuntime::result_ok(7, serde_json::json!([1]))]
        );
        for unit in ["a", "\"", "\u{1}", "é"] {
            let text = serde_json::to_string(&unit.repeat(400_000)).unwrap();
            let lines = result_lines(7, Ok(Reply::Text(text.clone())));
            let msgs = decode(&lines);
            assert_eq!(msgs.last(), Some(&HostToRuntime::result_ok(7, Value::Null)));
            let mut joined = String::new();
            for (line, msg) in lines.iter().zip(&msgs[..msgs.len() - 1]) {
                let HostToRuntime::Part { id: 7, data } = msg else { panic!("{msg:?}") };
                assert!(line.len() <= MAX_INLINE_PAYLOAD_BYTES + 64, "{unit:?}: a line of {}", line.len());
                joined.push_str(data);
            }
            assert_eq!(joined, text, "{unit:?}");
        }
    }

    #[test]
    fn plugin_json_names_the_backend() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(decky_identity(d.path(), "Notes").unwrap(), ("Notes".into(), None));
        std::fs::write(
            d.path().join("plugin.json"),
            r#"{"name": "Battery Notes", "api_version": 1, "flags": ["root"]}"#,
        )
        .unwrap();
        assert_eq!(decky_identity(d.path(), "Notes").unwrap(), ("Battery Notes".into(), Some(1)));
        for bad in [r#"{"name": 1}"#, r#"{"api_version": -1}"#, "not json"] {
            std::fs::write(d.path().join("plugin.json"), bad).unwrap();
            assert!(decky_identity(d.path(), "Notes").is_err(), "{bad}");
        }
    }
}
