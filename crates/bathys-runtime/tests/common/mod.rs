// SPDX-License-Identifier: MIT
//! A fake host for the runtime: spawns the `bathys-runtime` binary, writes host messages with
//! `bathys_proto` encoders and decodes every runtime line strictly with `bathys_proto` (1 MiB
//! limit, UTF-8, known message shapes), so any line the runtime writes that a real host would
//! reject fails the test.
//!
//! Broker calls are answered by scripted responders; timers are kept host-side on a virtual
//! clock and fired on request in deadline order (ties in the order they were set).

#![allow(dead_code)]

pub mod flows;

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bathys_proto::layers::LayerFlags;
use bathys_proto::manifest::Surface;
use bathys_proto::rpc::{
    decode_line, encode_line, CodecError, ErrorCode, HostToRuntime, LineReader, LogLevel, Outcome, RpcError,
    RuntimeToHost, MAX_LINE_BYTES,
};
use bathys_proto::Manifest;
use serde_json::{json, Map, Value};
use tempfile::TempDir;

/// The runtime binary under test.
pub const BIN: &str = env!("CARGO_BIN_EXE_bathys-runtime");

/// Upper bound for any single wait (generous for debug builds under load).
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// Directory of the checked-in SDK bundles.
pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

/// Repository root.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// A package directory containing `main.js` (and nothing else).
pub fn plugin(main_js: &str) -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("main.js"), main_js).expect("write main.js");
    dir
}

/// A package directory with a copy of a checked-in bundle as `main.js`.
pub fn fixture_plugin(name: &str) -> TempDir {
    let src = fixtures_dir().join(name).join("main.js");
    let js = std::fs::read_to_string(&src).unwrap_or_else(|e| panic!("{}: {e}", src.display()));
    plugin(&js)
}

/// A manifest that bathys-proto accepts, with the given contributions and permissions.
pub fn manifest_json(contributes: Value, permissions: &[&str]) -> Value {
    json!({
        "manifestVersion": 1,
        "id": "io.github.test.runtime",
        "name": "Runtime test",
        "version": "1.0.0",
        "description": "Plugin used by the bathys-runtime tests",
        "authors": ["test"],
        "license": "MIT",
        "api": "^1.0",
        "main": "main.js",
        "contributes": contributes,
        "permissions": permissions,
    })
}

/// The default test manifest: one panel, `storage`.
pub fn default_manifest() -> Value {
    manifest_json(json!({ "panels": [{ "id": "main", "title": "Main" }] }), &["storage"])
}

/// `init` built with bathys-proto's own constructor (validated manifest).
pub fn init_msg(manifest: &Value, settings: Value) -> HostToRuntime {
    let m = Manifest::parse(&manifest.to_string())
        .unwrap_or_else(|e| panic!("test manifest rejected by bathys-proto: {e:?}"));
    let settings = match settings {
        Value::Object(o) => o,
        _ => Map::new(),
    };
    HostToRuntime::init(m, "en", LayerFlags { l0: true, l1: true, l2: false, l3: false }, settings)
}

enum Event {
    Line(Vec<u8>),
    Bad(String),
    Eof,
}

type Responder = Box<dyn FnMut(&Value) -> Outcome + Send>;

/// A recorded broker call.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// Call id.
    pub id: u64,
    /// Method.
    pub m: String,
    /// Params.
    pub p: Value,
}

/// A pushed tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Push {
    /// Surface.
    pub surface: Surface,
    /// Contribution id (or modal id).
    pub id: String,
    /// Surface instance (`None` for modals).
    pub inst: Option<u64>,
    /// The tree.
    pub tree: Value,
}

#[derive(Debug, Clone)]
struct HostTimer {
    id: u64,
    deadline: u64,
    seq: u64,
}

/// The fake host with its runtime child process.
pub struct Host {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Event>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_thread: Option<std::thread::JoinHandle<()>>,
    _dir: Option<TempDir>,
    eof: bool,
    /// Every message received, in order.
    pub messages: Vec<RuntimeToHost>,
    /// Every raw line received (without `\n`), decoded or not.
    pub raw: Vec<Vec<u8>>,
    /// Broker calls, in order.
    pub calls: Vec<Call>,
    /// Pushed trees, in order.
    pub pushes: Vec<Push>,
    /// Log lines, in order.
    pub logs: Vec<(LogLevel, String)>,
    responders: HashMap<String, Responder>,
    /// Calls without a responder are answered with EINVAL (`false`) or left pending (`true`).
    pub hold_unanswered: bool,
    /// Unanswered calls (when `hold_unanswered`).
    pub held: Vec<Call>,
    timers: Vec<HostTimer>,
    timer_seq: u64,
    /// Virtual time in ms.
    pub now: u64,
    /// Timer ids fired so far, in order.
    pub fired: Vec<u64>,
    /// Every `timer.set` (id, ms) and `timer.clear` (id, None), in order.
    pub timer_log: Vec<(u64, Option<u64>)>,
    next_invoke: u64,
    sync_seq: u64,
    /// Surface instances by (surface, id, appid for game-page sections), as hostd keeps them.
    instances: HashMap<(String, String, Option<u64>), u64>,
    /// Fill in `inst` for `render`, `ui.event` and `surface.closed` of non-modal surfaces when a
    /// test leaves it out (hostd always sends it, §5.2).
    pub auto_inst: bool,
    /// Keep lines bathys-proto cannot decode (v1.1 additions it lacks) in `undecoded` instead of
    /// failing.
    pub lenient: bool,
    /// Lines kept by `lenient`.
    pub undecoded: Vec<Value>,
}

impl Host {
    /// Spawn the runtime on `dir` (kept alive for the lifetime of the host).
    pub fn spawn(dir: TempDir) -> Host {
        let path = dir.path().to_path_buf();
        Host::spawn_args(&["--plugin-dir", path.to_str().expect("utf-8 path")], Some(dir))
    }

    /// Spawn with explicit arguments.
    pub fn spawn_args(args: &[&str], dir: Option<TempDir>) -> Host {
        let mut cmd = Command::new(BIN);
        cmd.args(args);
        Host::spawn_command(cmd, dir)
    }

    /// Spawn `runtime.wasm` under Node's WASI (tests/wasm-host.mjs) on `dir`.
    pub fn spawn_wasm(node: &Path, wasm: &Path, dir: TempDir) -> Host {
        let mut cmd = Command::new(node);
        cmd.arg("--no-warnings")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("wasm-host.mjs"))
            .arg(wasm)
            .arg(dir.path());
        Host::spawn_command(cmd, Some(dir))
    }

    /// Spawn any command speaking the runtime protocol.
    pub fn spawn_command(mut cmd: Command, dir: Option<TempDir>) -> Host {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear()
            .spawn()
            .expect("spawn bathys-runtime");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = LineReader::new(BufReader::new(stdout));
            loop {
                match r.read_line() {
                    Ok(Some(line)) => {
                        if tx.send(Event::Line(line)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {
                        let _ = tx.send(Event::Eof);
                        return;
                    }
                    Err(CodecError::LineTooLong { max }) => {
                        let _ = tx.send(Event::Bad(format!("runtime wrote a line over {max} bytes")));
                    }
                    Err(e) => {
                        let _ = tx.send(Event::Bad(format!("reading stdout: {e}")));
                        return;
                    }
                }
            }
        });
        let mut stderr_pipe = child.stderr.take().expect("stderr");
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let sink = stderr.clone();
        let stderr_thread = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stderr_pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        let stdin = child.stdin.take();
        Host {
            child,
            stdin,
            rx,
            stderr,
            stderr_thread: Some(stderr_thread),
            _dir: dir,
            eof: false,
            messages: Vec::new(),
            raw: Vec::new(),
            calls: Vec::new(),
            pushes: Vec::new(),
            logs: Vec::new(),
            responders: HashMap::new(),
            hold_unanswered: false,
            held: Vec::new(),
            timers: Vec::new(),
            timer_seq: 0,
            now: 0,
            fired: Vec::new(),
            timer_log: Vec::new(),
            next_invoke: 1,
            sync_seq: 0,
            lenient: false,
            undecoded: Vec::new(),
            instances: HashMap::new(),
            auto_inst: true,
        }
    }

    /// Spawn on a package with `main_js`, send `init` with the default manifest and wait for `ready`.
    pub fn ready(main_js: &str) -> Host {
        let mut h = Host::spawn(plugin(main_js));
        h.send(&init_msg(&default_manifest(), json!({})));
        h.wait_ready();
        h
    }

    // ---- sending --------------------------------------------------------------------------

    /// Send a message encoded by bathys-proto.
    pub fn send(&mut self, msg: &HostToRuntime) {
        let line = encode_line(msg).expect("encode");
        self.send_raw(&line);
    }

    /// Send raw bytes (a `\n` is appended when missing).
    pub fn send_raw(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(bytes).expect("write to runtime");
        if !bytes.ends_with(b"\n") {
            stdin.write_all(b"\n").expect("write to runtime");
        }
        stdin.flush().expect("flush");
    }

    /// Send a JSON value as one line.
    pub fn send_json(&mut self, v: &Value) {
        self.send_raw(serde_json::to_string(v).unwrap().as_bytes());
    }

    /// Close the runtime's stdin (EOF).
    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    // ---- receiving ------------------------------------------------------------------------

    /// Next message (raw), or `None` at EOF. Panics on timeout or on a line bathys-proto rejects.
    pub fn recv(&mut self) -> Option<RuntimeToHost> {
        loop {
            if self.eof {
                return None;
            }
            if let Some(msg) = self.recv_one() {
                return Some(msg);
            }
        }
    }

    /// One line: `None` at EOF or for a line kept in `undecoded` (lenient mode).
    fn recv_one(&mut self) -> Option<RuntimeToHost> {
        let deadline = Instant::now() + TIMEOUT;
        let ev = match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(ev) => ev,
            Err(RecvTimeoutError::Timeout) => {
                panic!("timed out waiting for the runtime; stderr:\n{}", self.stderr_text())
            }
            Err(RecvTimeoutError::Disconnected) => Event::Eof,
        };
        let line = match ev {
            Event::Line(l) => l,
            Event::Bad(why) => panic!("{why}"),
            Event::Eof => {
                self.eof = true;
                return None;
            }
        };
        assert!(line.len() <= MAX_LINE_BYTES);
        let msg: RuntimeToHost = match decode_line(&line) {
            Ok(m) => m,
            Err(e) if self.lenient => {
                // Valid JSON from a protocol revision this bathys-proto does not know yet.
                let v: Value = serde_json::from_slice(&line).unwrap_or_else(|_| panic!("not JSON ({e})"));
                self.raw.push(line);
                self.undecoded.push(v);
                return None;
            }
            Err(e) => panic!(
                "bathys-proto rejects a runtime line ({e}): {}",
                String::from_utf8_lossy(&line[..line.len().min(400)])
            ),
        };
        self.raw.push(line);
        self.record(&msg);
        self.messages.push(msg.clone());
        Some(msg)
    }

    fn record(&mut self, msg: &RuntimeToHost) {
        match msg {
            RuntimeToHost::Log { level, msg } => self.logs.push((*level, msg.clone())),
            RuntimeToHost::Tree { surface, id, inst, tree } => {
                self.pushes.push(Push { surface: *surface, id: id.clone(), inst: *inst, tree: tree.clone() })
            }
            RuntimeToHost::TimerSet { id, ms } => {
                self.timer_log.push((*id, Some(*ms)));
                self.timers.retain(|t| t.id != *id);
                self.timer_seq += 1;
                self.timers.push(HostTimer { id: *id, deadline: self.now + ms, seq: self.timer_seq });
            }
            RuntimeToHost::TimerClear { id } => {
                self.timer_log.push((*id, None));
                self.timers.retain(|t| t.id != *id);
            }
            _ => {}
        }
    }

    /// Answer a call with the scripted responder (EINVAL when there is none, unless holding).
    fn answer(&mut self, id: u64, m: &str, p: &Value) {
        let call = Call { id, m: m.to_owned(), p: p.clone() };
        self.calls.push(call.clone());
        let outcome = match self.responders.get_mut(m) {
            Some(r) => r(p),
            None if self.hold_unanswered => {
                self.held.push(call);
                return;
            }
            None => Outcome::Err(RpcError::new(ErrorCode::Einval, format!("no responder for {m}"))),
        };
        self.send(&HostToRuntime::Result { id, outcome });
    }

    /// Receive until `pred` matches, answering calls on the way. Panics at EOF.
    pub fn until(&mut self, what: &str, mut pred: impl FnMut(&RuntimeToHost) -> bool) -> RuntimeToHost {
        loop {
            let Some(msg) = self.recv() else {
                panic!(
                    "runtime exited while waiting for {what}; stderr:\n{}\nlogs: {:#?}",
                    self.stderr_text(),
                    self.logs
                )
            };
            if pred(&msg) {
                return msg;
            }
            if let RuntimeToHost::Call { id, m, p } = &msg {
                let (id, m, p) = (*id, m.clone(), p.clone());
                self.answer(id, &m, &p);
            }
        }
    }

    /// Wait for `ready` (answering calls made while main.js evaluates).
    pub fn wait_ready(&mut self) {
        self.until("ready", |m| matches!(m, RuntimeToHost::Ready));
    }

    /// Script the answer to a broker method.
    pub fn respond(&mut self, method: &str, f: impl FnMut(&Value) -> Outcome + Send + 'static) {
        self.responders.insert(method.to_owned(), Box::new(f));
    }

    /// Script a fixed successful answer.
    pub fn respond_value(&mut self, method: &str, v: Value) {
        self.respond(method, move |_| Outcome::Ok(v.clone()));
    }

    /// Send an invoke and wait for its reply (answering calls meanwhile).
    pub fn invoke(&mut self, m: &str, p: Value) -> Outcome {
        let p = self.with_inst(m, p);
        let id = self.next_invoke;
        self.next_invoke += 1;
        self.send(&HostToRuntime::Invoke { id, m: m.to_owned(), p });
        match self.until(
            &format!("reply {id} to {m}"),
            |msg| matches!(msg, RuntimeToHost::Reply { id: rid, .. } if *rid == id),
        ) {
            RuntimeToHost::Reply { outcome, .. } => outcome,
            _ => unreachable!(),
        }
    }

    /// [`Host::invoke`] that must succeed.
    pub fn invoke_ok(&mut self, m: &str, p: Value) -> Value {
        match self.invoke(m, p.clone()) {
            Outcome::Ok(v) => v,
            Outcome::Err(e) => panic!("invoke {m} {p} failed: {e}; logs: {:#?}", self.logs),
        }
    }

    /// The instance hostd would use for (surface, id, ctx.appid); new ones count up from 1.
    pub fn instance(&mut self, surface: &str, id: &str, appid: Option<u64>) -> u64 {
        let appid = if surface == "gamePageSection" { appid } else { None };
        let next = self.instances.len() as u64 + 1;
        *self.instances.entry((surface.to_owned(), id.to_owned(), appid)).or_insert(next)
    }

    fn with_inst(&mut self, m: &str, mut p: Value) -> Value {
        if !self.auto_inst || !matches!(m, "render" | "ui.event" | "surface.closed") {
            return p;
        }
        let Some(o) = p.as_object() else { return p };
        let (Some(surface), Some(id)) = (o.get("surface").and_then(Value::as_str), o.get("id").and_then(Value::as_str))
        else {
            return p;
        };
        if surface == "modal" || o.contains_key("inst") {
            return p;
        }
        let appid = o.get("ctx").and_then(|c| c.get("appid")).and_then(Value::as_u64);
        let inst = self.instance(surface, id, appid);
        p.as_object_mut().expect("object").insert("inst".into(), inst.into());
        p
    }

    /// [`Host::invoke`] that must fail; returns the error.
    pub fn invoke_err(&mut self, m: &str, p: Value) -> RpcError {
        match self.invoke(m, p) {
            Outcome::Err(e) => e,
            Outcome::Ok(v) => panic!("invoke {m} should fail, got {v}"),
        }
    }

    /// Wait until the runtime has processed everything sent so far (and drained its jobs):
    /// sends an unknown message type and waits for the warning about it.
    pub fn sync(&mut self) {
        self.sync_seq += 1;
        let tag = format!("test-sync-{}", self.sync_seq);
        self.send_json(&json!({ "t": tag }));
        let needle = format!("{tag:?}");
        self.until(&tag, |m| matches!(m, RuntimeToHost::Log { level: LogLevel::Warn, msg } if msg.contains(&needle)));
        self.logs.pop();
    }

    // ---- timers ---------------------------------------------------------------------------

    /// Armed timer ids in firing order.
    pub fn armed(&self) -> Vec<u64> {
        let mut t = self.timers.clone();
        t.sort_by_key(|t| (t.deadline, t.seq));
        t.into_iter().map(|t| t.id).collect()
    }

    /// Fire the earliest armed timer (advancing the virtual clock); returns its id.
    pub fn fire_next(&mut self) -> Option<u64> {
        let mut t = self.timers.clone();
        t.sort_by_key(|t| (t.deadline, t.seq));
        let first = t.first()?.clone();
        self.timers.retain(|x| x.id != first.id);
        self.now = self.now.max(first.deadline);
        self.fired.push(first.id);
        self.send(&HostToRuntime::Timer { id: first.id });
        Some(first.id)
    }

    /// Fire timers (and sync after each) until none is armed or `max` fired.
    pub fn run_timers(&mut self, max: usize) -> usize {
        let mut n = 0;
        while n < max && self.fire_next().is_some() {
            n += 1;
            self.sync();
        }
        n
    }

    // ---- logs and exit --------------------------------------------------------------------

    /// Log messages at `level`.
    pub fn logs_at(&self, level: LogLevel) -> Vec<String> {
        self.logs.iter().filter(|(l, _)| *l == level).map(|(_, m)| m.clone()).collect()
    }

    /// Warnings and errors (the runtime's own start-up debug line is not included).
    pub fn problems(&self) -> Vec<String> {
        self.logs.iter().filter(|(l, _)| *l >= LogLevel::Warn).map(|(l, m)| format!("{l:?}: {m}")).collect()
    }

    /// Everything the runtime wrote to stderr so far.
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned()
    }

    /// Every line received so far, as JSON.
    pub fn raw_json(&self) -> Vec<Value> {
        self.raw.iter().map(|l| serde_json::from_slice(l).expect("runtime lines are JSON")).collect()
    }

    /// Read the remaining output and wait for the process to exit; returns its status.
    pub fn wait_exit(&mut self) -> ExitStatus {
        while self.recv().is_some() {}
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(st) = self.child.try_wait().expect("try_wait") {
                if let Some(t) = self.stderr_thread.take() {
                    let _ = t.join();
                }
                return st;
            }
            assert!(Instant::now() < deadline, "runtime did not exit");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Send `shutdown`, wait for exit, and require exit code 0.
    pub fn shutdown(mut self) -> Host {
        self.send(&HostToRuntime::Shutdown);
        let st = self.wait_exit();
        assert_eq!(st.code(), Some(0), "exit status {st:?}; stderr:\n{}", self.stderr_text());
        self
    }

    /// The child's pid.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Depth-first search for the first node of `type`.
pub fn find_type<'a>(tree: &'a Value, ty: &str) -> Option<&'a Value> {
    find(tree, &|n| n.get("type").and_then(Value::as_str) == Some(ty))
}

/// Depth-first search for the node with `key`.
pub fn find_key<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    find(tree, &|n| n.get("key").and_then(Value::as_str) == Some(key))
}

fn find<'a>(tree: &'a Value, pred: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
    if pred(tree) {
        return Some(tree);
    }
    tree.get("children")?.as_array()?.iter().find_map(|c| find(c, pred))
}
