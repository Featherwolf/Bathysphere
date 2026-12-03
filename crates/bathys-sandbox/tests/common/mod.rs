// SPDX-License-Identifier: GPL-2.0-or-later
//! Test host for real sandboxes: launches `bathys-sandbox` through `bathys_sandbox::spawn_with`
//! (bwrap or NoBwrap) running the real runtime.wasm from bathys-runtime and speaks the §5.2
//! protocol. Every stdout line is checked the way hostd treats the pipe: at most 1 MiB, UTF-8,
//! exactly one JSON object with a known `t`. (The sandbox is protocol-transparent; the runtime's
//! own tests decode its lines with bathys-proto.)
//!
//! Environment:
//! - `BATHYS_RUNTIME_WASM`: runtime.wasm to use (default
//!   `target/wasm32-wasip1/release-wasm/bathys-runtime.wasm`; build it with
//!   `cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm`).
//! - `BATHYS_SANDBOX_EXEC`: the exec to launch (default: this crate's freshly built binary; set
//!   it to the static musl build to test that).

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use bathys_sandbox::{
    probe, CgroupLimits, Isolation, IsolationReport, NoScope, Precompiled, SandboxExit, SandboxProcess, SandboxSpec,
    ScopeRunner, SpawnOptions,
};
use serde_json::{json, Value};
use tempfile::TempDir;

/// Generous bound for any single wait.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// Repository root.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").canonicalize().expect("repo root")
}

/// The runtime module under test.
pub fn runtime_wasm() -> PathBuf {
    let p = std::env::var_os("BATHYS_RUNTIME_WASM")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root().join("target/wasm32-wasip1/release-wasm/bathys-runtime.wasm"));
    assert!(
        p.is_file(),
        "{} is missing: build it first with `cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm` \
         (or point BATHYS_RUNTIME_WASM at a runtime.wasm)",
        p.display()
    );
    p
}

/// The exec under test.
pub fn exec() -> PathBuf {
    std::env::var_os("BATHYS_SANDBOX_EXEC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_bathys-sandbox")))
}

/// A private cache dir shared by all test binaries (precompiling in a debug build is slow).
pub fn cache_dir() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bathys-sandbox-cache");
    std::fs::create_dir_all(&d).expect("cache dir");
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).expect("chmod cache");
    d
}

/// runtime.wasm precompiled once per test binary.
pub fn precompiled() -> Precompiled {
    static P: OnceLock<Precompiled> = OnceLock::new();
    P.get_or_init(|| bathys_sandbox::precompile(&exec(), &runtime_wasm(), &cache_dir()).expect("precompile")).clone()
}

/// `BATHYS_TEST_REQUIRE_SANDBOX=1` (CI sets it): a check this machine cannot run (Full isolation
/// without a usable bwrap, NoBwrap without Landlock, the launch trace without strace) fails the test
/// instead of being skipped, so CI cannot pass without running them.
pub fn sandbox_required() -> bool {
    std::env::var_os("BATHYS_TEST_REQUIRE_SANDBOX").is_some_and(|v| v == "1")
}

/// Can Full isolation run here? (bwrap present and user namespaces allowed.)
pub fn bwrap_usable() -> bool {
    static OK: OnceLock<Result<(), String>> = OnceLock::new();
    let r = OK.get_or_init(|| match probe::find_in_path("bwrap") {
        None => Err("bwrap not installed".into()),
        Some(b) => probe::check_bwrap(&b, &exec()),
    });
    if let Err(e) = r {
        assert!(!sandbox_required(), "Full isolation cannot run here ({e}) and BATHYS_TEST_REQUIRE_SANDBOX=1");
        eprintln!("skipping Full-isolation checks: {e}");
    }
    r.is_ok()
}

/// Can NoBwrap run here?
pub fn landlock_usable() -> bool {
    let ok = probe::probe().landlock_abi.is_some();
    if !ok {
        assert!(!sandbox_required(), "Landlock is unavailable (NoBwrap cannot run) and BATHYS_TEST_REQUIRE_SANDBOX=1");
        eprintln!("skipping NoBwrap checks: Landlock unavailable");
    }
    ok
}

/// The isolation modes this machine supports.
pub fn modes() -> Vec<Isolation> {
    let mut v = Vec::new();
    if bwrap_usable() {
        v.push(Isolation::Full);
    }
    if landlock_usable() {
        v.push(Isolation::NoBwrap);
    }
    assert!(!v.is_empty(), "neither bwrap nor Landlock works here: nothing to test");
    v
}

/// The test plugin (plain `__bathys`, no SDK).
pub const PLUGIN_JS: &str = include_str!("plugin.js");

/// A manifest bathys-proto accepts.
pub fn manifest() -> Value {
    json!({
        "manifestVersion": 1,
        "id": "io.github.test.sandbox",
        "name": "Sandbox test",
        "version": "1.0.0",
        "description": "Plugin used by the bathys-sandbox tests",
        "authors": ["test"],
        "license": "MIT",
        "api": "^1.0",
        "main": "main.js",
        "contributes": { "panels": [{ "id": "main", "title": "Main" }], "commands": [{ "id": "run", "title": "Run" }] },
        "permissions": [],
    })
}

/// A package dir with the test plugin.
pub fn plugin_dir() -> TempDir {
    let d = tempfile::tempdir().expect("tempdir");
    std::fs::write(d.path().join("main.js"), PLUGIN_JS).expect("main.js");
    std::fs::write(d.path().join("manifest.json"), manifest().to_string()).expect("manifest");
    d
}

/// Options: no cgroup scope (tests that want one pass their own runner). With
/// `BATHYS_SANDBOX_STRACE=<dir>` every launch runs under `strace -f` writing to a new file in
/// `<dir>` (syscall measurement, README).
pub fn options() -> SpawnOptions {
    if let Some(dir) = std::env::var_os("BATHYS_SANDBOX_STRACE") {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let exe = std::env::current_exe().unwrap();
        let tag = exe.file_name().unwrap().to_string_lossy().into_owned();
        let file = PathBuf::from(dir).join(format!("{tag}-{}-{n}.strace", std::process::id()));
        return SpawnOptions { scope: Arc::new(StraceScope(file)), ..SpawnOptions::default() };
    }
    SpawnOptions { scope: Arc::new(NoScope), ..SpawnOptions::default() }
}

/// A plugin spec for `mode`, precompiled.
pub fn spec(mode: Isolation, dir: &Path) -> SandboxSpec {
    SandboxSpec { isolation: mode, precompiled: Some(precompiled()), ..SandboxSpec::new(dir, runtime_wasm(), exec()) }
}

/// §5.2: at most 1 MiB per line.
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// Message types the runtime may write (§5.2).
const RUNTIME_TYPES: &[&str] = &["ready", "call", "reply", "tree", "timer.set", "timer.clear", "log"];

/// Check one runtime line like hostd does; return the object.
pub fn check_line(line: &[u8]) -> Result<Value, String> {
    if line.len() > MAX_LINE_BYTES {
        return Err(format!("line of {} bytes", line.len()));
    }
    let s = std::str::from_utf8(line).map_err(|e| format!("not UTF-8: {e}"))?;
    let v: Value = serde_json::from_str(s).map_err(|e| format!("not JSON: {e}"))?;
    let t = v.get("t").and_then(Value::as_str).ok_or("not an object with a string `t`")?;
    if !RUNTIME_TYPES.contains(&t) {
        return Err(format!("unknown t {t:?}"));
    }
    Ok(v)
}

/// One stdout event.
#[derive(Debug)]
pub enum Out {
    /// A checked message.
    Msg(Value),
    /// A line bathys-proto rejected (a test failure unless expected).
    Bad(String),
    /// End of output.
    Eof,
}

/// A running sandbox with protocol helpers.
pub struct Sandbox {
    pub process: SandboxProcess,
    pub report: IsolationReport,
    stdin: Option<ChildStdin>,
    rx: Receiver<Out>,
    stderr: Arc<Mutex<Vec<u8>>>,
    /// Lines received (count, total bytes), updated by the reader thread.
    pub counters: Arc<Mutex<(u64, u64)>>,
    next_id: u64,
    pub logs: Vec<(String, String)>,
    pub pushes: Vec<Value>,
    /// Keep the package dir alive.
    _dir: Option<TempDir>,
    /// Gate for the stdout reader (tests that stall the host flip it).
    pub reading: Arc<(Mutex<bool>, std::sync::Condvar)>,
}

impl Sandbox {
    /// Launch `spec` with `opts`.
    pub fn launch(spec: &SandboxSpec, opts: &SpawnOptions, dir: Option<TempDir>) -> Sandbox {
        let child =
            bathys_sandbox::spawn_with(spec, opts).unwrap_or_else(|e| panic!("spawn {:?}: {e}", spec.isolation));
        let (stdin, stdout, mut stderr, process, report) = child.split();
        let (tx, rx) = mpsc::channel();
        let counters = Arc::new(Mutex::new((0u64, 0u64)));
        let reading = Arc::new((Mutex::new(true), std::sync::Condvar::new()));
        {
            let counters = Arc::clone(&counters);
            let reading = Arc::clone(&reading);
            std::thread::spawn(move || {
                let mut r = BufReader::with_capacity(64 * 1024, stdout);
                loop {
                    {
                        let (m, cv) = &*reading;
                        let mut go = m.lock().unwrap();
                        while !*go {
                            go = cv.wait(go).unwrap();
                        }
                    }
                    let mut line = Vec::new();
                    match (&mut r).take(MAX_LINE_BYTES as u64 + 2).read_until(b'\n', &mut line) {
                        Ok(0) => {
                            let _ = tx.send(Out::Eof);
                            return;
                        }
                        Ok(_) => {
                            if line.last() == Some(&b'\n') {
                                line.pop();
                            }
                            {
                                let mut c = counters.lock().unwrap();
                                c.0 += 1;
                                c.1 += line.len() as u64 + 1;
                            }
                            let ev = match check_line(&line) {
                                Ok(m) => Out::Msg(m),
                                Err(e) => {
                                    Out::Bad(format!("{e}: {}", String::from_utf8_lossy(&line[..line.len().min(200)])))
                                }
                            };
                            if tx.send(ev).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Out::Bad(format!("read: {e}")));
                            let _ = tx.send(Out::Eof);
                            return;
                        }
                    }
                }
            });
        }
        let err = Arc::new(Mutex::new(Vec::new()));
        {
            let err = Arc::clone(&err);
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match stderr.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            let mut e = err.lock().unwrap();
                            if e.len() < (1 << 20) {
                                e.extend_from_slice(&buf[..n]);
                            }
                        }
                    }
                }
            });
        }
        Sandbox {
            process,
            report,
            stdin: Some(stdin),
            rx,
            stderr: err,
            counters,
            next_id: 1,
            logs: Vec::new(),
            pushes: Vec::new(),
            _dir: dir,
            reading,
        }
    }

    /// Launch the test plugin in `mode` (precompiled, no scope).
    pub fn start(mode: Isolation) -> Sandbox {
        let dir = plugin_dir();
        let s = spec(mode, dir.path());
        Sandbox::launch(&s, &options(), Some(dir))
    }

    /// Write one JSON line.
    pub fn send(&mut self, v: &Value) {
        let mut line = serde_json::to_vec(v).unwrap();
        line.push(b'\n');
        let w = self.stdin.as_mut().expect("stdin open");
        w.write_all(&line).expect("write to sandbox");
        w.flush().unwrap();
    }

    /// Close stdin (end of input).
    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// Next stdout event within `timeout`.
    pub fn recv(&mut self, timeout: Duration) -> Option<Out> {
        self.rx.recv_timeout(timeout).ok()
    }

    /// Next message, recording logs and pushes; panics on a bad line or EOF.
    pub fn next_msg(&mut self, timeout: Duration) -> Value {
        match self.recv(timeout) {
            Some(Out::Msg(m)) => {
                match m["t"].as_str() {
                    Some("log") => self
                        .logs
                        .push((m["level"].as_str().unwrap_or("").into(), m["msg"].as_str().unwrap_or("").into())),
                    Some("tree") => self.pushes.push(m["tree"].clone()),
                    _ => {}
                }
                m
            }
            Some(Out::Bad(e)) => panic!("bad line from the sandbox: {e}\nstderr: {}", self.stderr()),
            Some(Out::Eof) => panic!("sandbox closed stdout\nstderr: {}", self.stderr()),
            None => panic!("no message within {timeout:?}\nstderr: {}", self.stderr()),
        }
    }

    /// Send `init` and wait for `ready`; returns the time it took.
    pub fn init(&mut self, memory_mb: u32) -> Duration {
        let t = Instant::now();
        self.send(&json!({
            "t": "init", "manifest": manifest(), "api": "1.1.0", "locale": "en",
            "layers": { "l0": true, "l1": true, "l2": false, "l3": false }, "settings": {},
            "memoryLimitMb": memory_mb,
        }));
        loop {
            if self.next_msg(TIMEOUT)["t"] == "ready" {
                return t.elapsed();
            }
        }
    }

    /// Send an invoke; return its id.
    pub fn invoke_async(&mut self, m: &str, p: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "t": "invoke", "id": id, "m": m, "p": p }));
        id
    }

    /// Invoke and wait for the reply.
    pub fn invoke(&mut self, m: &str, p: Value) -> Result<Value, (String, String)> {
        let id = self.invoke_async(m, p);
        loop {
            let m = self.next_msg(TIMEOUT);
            if m["t"] == "reply" {
                assert_eq!(m["id"], id, "reply id");
                return if m["ok"] == true {
                    Ok(m["v"].clone())
                } else {
                    Err((
                        m["e"]["code"].as_str().unwrap_or("").to_owned(),
                        m["e"]["message"].as_str().unwrap_or("").to_owned(),
                    ))
                };
            }
        }
    }

    /// `command {id}` (the test plugin's actions are command ids).
    pub fn command(&mut self, id: &str) -> Result<Value, (String, String)> {
        self.invoke("command", json!({ "id": id, "ctx": {} }))
    }

    /// Everything on stderr after the isolation line so far.
    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned()
    }

    /// Wait for exit; return the classified exit, the time waited and stderr.
    pub fn wait_exit(&mut self, timeout: Duration) -> (SandboxExit, Duration, String) {
        let t = Instant::now();
        let status = self
            .process
            .wait_timeout(timeout)
            .expect("wait")
            .unwrap_or_else(|| panic!("sandbox still running after {timeout:?}\nstderr: {}", self.stderr()));
        let waited = t.elapsed();
        // Let the stderr thread drain.
        std::thread::sleep(Duration::from_millis(50));
        (self.process.exit_kind(status), waited, self.stderr())
    }

    /// Drain stdout until EOF (or `timeout`), returning the number of messages seen.
    pub fn drain(&mut self, timeout: Duration) -> usize {
        let deadline = Instant::now() + timeout;
        let mut n = 0;
        while let Some(ev) = self.recv(deadline.saturating_duration_since(Instant::now())) {
            match ev {
                Out::Msg(_) => n += 1,
                Out::Bad(e) => panic!("bad line: {e}"),
                Out::Eof => break,
            }
        }
        n
    }

    /// Stop or resume the stdout reader (simulates a host that does not read).
    pub fn set_reading(&self, on: bool) {
        let (m, cv) = &*self.reading;
        *m.lock().unwrap() = on;
        cv.notify_all();
    }

    /// `shutdown` and expect a clean exit.
    pub fn shutdown(mut self) {
        self.send(&json!({ "t": "shutdown" }));
        let (exit, _, err) = self.wait_exit(TIMEOUT);
        assert_eq!(exit, SandboxExit::Clean, "stderr: {err}");
    }
}

/// The pid of the process actually running wasm (bwrap's grandchild under Full isolation).
pub fn sandbox_pid(launched: u32) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut todo = vec![launched];
        while let Some(p) = todo.pop() {
            if let Ok(exe) = std::fs::read_link(format!("/proc/{p}/exe")) {
                let n = exe.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if n.starts_with("bathys-sandbox") {
                    return p;
                }
            }
            if let Ok(task) = std::fs::read_dir(format!("/proc/{p}/task")) {
                for t in task.flatten() {
                    if let Ok(c) = std::fs::read_to_string(t.path().join("children")) {
                        todo.extend(c.split_whitespace().filter_map(|x| x.parse::<u32>().ok()));
                    }
                }
            }
        }
        assert!(Instant::now() < deadline, "no bathys-sandbox process under pid {launched}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `VmRSS` and `Pss` of a process in KiB.
pub fn memory_kib(pid: u32) -> (u64, u64) {
    let field = |text: &str, key: &str| {
        text.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let rollup = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    (field(&status, "VmRSS:"), field(&rollup, "Pss:"))
}

/// A scope runner that records its argv and either refuses like systemd-run without a user
/// manager or runs the command (`exec "$@"` after `--`).
#[derive(Debug)]
pub struct FakeScope {
    pub script: PathBuf,
    pub log: PathBuf,
    /// `refused()` calls.
    pub refusals: Mutex<Vec<String>>,
    _dir: TempDir,
}

impl FakeScope {
    /// `refuse`: exit 1 with systemd-run's message instead of running the command.
    pub fn new(refuse: bool) -> FakeScope {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("argv.log");
        let script = d.path().join("fake-systemd-run");
        let body = if refuse {
            "echo 'Failed to connect to bus: No medium found' >&2\nexit 1\n".to_owned()
        } else {
            "while [ \"$#\" -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n".to_owned()
        };
        std::fs::write(
            &script,
            format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\necho --- >> '{}'\n{body}", log.display(), log.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeScope { script, log, refusals: Mutex::new(Vec::new()), _dir: d }
    }

    /// Recorded argv lines.
    pub fn calls(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl ScopeRunner for FakeScope {
    fn prefix(&self, unit: &str, limits: &CgroupLimits) -> Result<Vec<std::ffi::OsString>, String> {
        let mut v = vec![self.script.clone().into_os_string()];
        v.extend(bathys_sandbox::SystemdRun::args(unit, limits));
        Ok(v)
    }
    fn refused(&self, why: &str) {
        self.refusals.lock().unwrap().push(why.to_owned());
    }
}

/// A scope runner that wraps the launch in `strace -f -o <file>` (syscall measurement).
#[derive(Debug)]
pub struct StraceScope(pub PathBuf);

impl ScopeRunner for StraceScope {
    fn prefix(&self, _unit: &str, _limits: &CgroupLimits) -> Result<Vec<std::ffi::OsString>, String> {
        let strace = probe::find_in_path("strace").ok_or("strace not installed")?;
        Ok(vec![strace.into(), "-f".into(), "-qq".into(), "-o".into(), self.0.clone().into(), "--".into()])
    }
}

/// Median of durations.
pub fn median(v: &mut [Duration]) -> Duration {
    v.sort();
    v[v.len() / 2]
}

/// A stand-in for a CPU quota: keeps `pid` off the CPU for `stopped` out of every `run + stopped`
/// (SIGSTOP, then SIGCONT) until dropped, as the CFS bandwidth controller keeps a throttled
/// cgroup off the CPU for part of every period. Wall time goes on; the process's CPU time does not.
pub struct Throttle {
    pid: libc::pid_t,
    done: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Throttle {
    /// Start throttling `pid`.
    pub fn start(pid: u32, run: Duration, stopped: Duration) -> Throttle {
        let pid = pid as libc::pid_t;
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let d = Arc::clone(&done);
        let thread = std::thread::spawn(move || {
            while !d.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(run);
                // SAFETY: plain signals to the sandbox process this test started.
                unsafe { libc::kill(pid, libc::SIGSTOP) };
                std::thread::sleep(stopped);
                unsafe { libc::kill(pid, libc::SIGCONT) };
            }
        });
        Throttle { pid, done, thread: Some(thread) }
    }

    /// Stop `pid` once for `d`, then let it run again.
    pub fn pause(pid: u32, d: Duration) {
        // SAFETY: plain signals to the sandbox process this test started.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGSTOP) };
        std::thread::sleep(d);
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGCONT) };
    }
}

impl Drop for Throttle {
    fn drop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // SAFETY: as above; the process runs again whatever happened.
        unsafe { libc::kill(self.pid, libc::SIGCONT) };
    }
}
