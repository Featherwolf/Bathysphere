// SPDX-License-Identifier: GPL-2.0-or-later
//! A test host for Python backends in real native sandboxes (§5.1, §5.5), for this crate's tests
//! and hostd's (`#[path = "../../bathys-sandbox/tests/support/native.rs"] mod native;`, with
//! bathys-proto, bathys-sandbox, serde_json and tempfile among the dependencies).
//!
//! It finds the exec, an interpreter, the bridge and the bridge's fixture plugins, starts a backend
//! with `bathys_sandbox::spawn_backend` under a stand-in for `systemd-run`, and speaks the §5.5
//! lines, decoding each one with bathys-proto as hostd does.
//!
//! Environment:
//! - `BATHYS_PYTHON`: the interpreter (default `python3` from `PATH`).
//! - `BATHYS_SANDBOX_EXEC`: the exec (default this crate's binary, else `<target>/debug/bathys-sandbox`).
//! - `BATHYS_TEST_REQUIRE_SANDBOX=1` (CI): a machine that cannot run backends fails the tests
//!   instead of skipping them.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use bathys_proto::rpc::backend::{BackendInit, BackendToHost, HostToBackend};
use bathys_proto::rpc::broker::BackendCallParams;
use bathys_proto::rpc::codec::{decode_line, encode_line};
use bathys_proto::rpc::{ErrorCode, Outcome, RpcError};
use bathys_sandbox::native::{self, BackendSpec};
use bathys_sandbox::{probe, CgroupLimits, IsolationReport, SandboxExit, SandboxProcess, ScopeRunner, SpawnOptions};
use serde_json::Value;

/// Generous bound for any single wait.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// Repository root.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repo root")
}

/// The exec under test.
pub fn exec() -> PathBuf {
    std::env::var_os("BATHYS_SANDBOX_EXEC")
        .map(PathBuf::from)
        .or_else(|| option_env!("CARGO_BIN_EXE_bathys-sandbox").map(PathBuf::from))
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join("../debug/bathys-sandbox"))
}

/// The interpreter: `BATHYS_PYTHON`, else `python3` from `PATH`.
pub fn python() -> Option<PathBuf> {
    std::env::var_os("BATHYS_PYTHON").map(PathBuf::from).or_else(|| probe::find_in_path("python3"))
}

/// The bridge and the stand-ins.
pub fn bridge() -> PathBuf {
    repo_root().join("packages/decky/python")
}

/// One of the bridge's fixture plugins (`basic`, `legacy`).
pub fn fixture(name: &str) -> PathBuf {
    bridge().join("tests/plugins").join(name)
}

/// `BATHYS_TEST_REQUIRE_SANDBOX=1`.
pub fn required() -> bool {
    std::env::var_os("BATHYS_TEST_REQUIRE_SANDBOX").is_some_and(|v| v == "1")
}

/// Can backends run here (a working bwrap, Landlock, an interpreter)? Skips with a message, or
/// fails under `BATHYS_TEST_REQUIRE_SANDBOX=1`.
pub fn usable() -> bool {
    static R: OnceLock<Result<(), String>> = OnceLock::new();
    let r = R.get_or_init(|| {
        let bwrap = probe::find_in_path("bwrap").ok_or("bwrap not installed")?;
        let works = probe::check_bwrap(&bwrap, &exec());
        if let Some(why) = native::unavailable(&probe::probe(), &works) {
            return Err(format!("{why} ({works:?})"));
        }
        python().map(|_| ()).ok_or_else(|| "no python3".to_owned())
    });
    if let Err(e) = r {
        assert!(!required(), "Python backends cannot run here ({e}) and BATHYS_TEST_REQUIRE_SANDBOX=1");
        eprintln!("skipping the native sandbox checks: {e}");
    }
    r.is_ok()
}

/// Stands in for `systemd-run --user --scope` (CI runners and containers have no user manager):
/// runs the launch as it is, with `env`.
#[derive(Debug)]
pub struct TestScope;

impl ScopeRunner for TestScope {
    fn prefix(&self, _unit: &str, _limits: &CgroupLimits) -> Result<Vec<OsString>, String> {
        Ok(vec![probe::find_in_path("env").ok_or("env not found")?.into()])
    }
}

/// Spawn options with [`TestScope`].
pub fn options() -> SpawnOptions {
    SpawnOptions { scope: Arc::new(TestScope), ..SpawnOptions::default() }
}

/// A backend of `plugin` named after its folder, for user `deck`, with its Decky folders and a
/// home in `tmp`.
pub fn spec(plugin: &Path, tmp: &Path) -> BackendSpec {
    BackendSpec {
        exec: exec(),
        python: python().expect("an interpreter"),
        bridge: bridge(),
        package: plugin.to_path_buf(),
        name: plugin.file_name().expect("a folder").to_string_lossy().into_owned(),
        decky_dir: tmp.join("decky"),
        files: None,
        user: "deck".into(),
        home: tmp.join("home"),
        programs: Vec::new(),
        home_read: Vec::new(),
        system_read: Vec::new(),
    }
}

/// A running backend.
pub struct Backend {
    pub process: SandboxProcess,
    pub report: IsolationReport,
    stdin: Option<ChildStdin>,
    rx: Receiver<Result<BackendToHost, String>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    next_id: u64,
    /// `emit` lines so far: (event, args).
    pub emits: Vec<(String, Vec<Value>)>,
}

impl Backend {
    /// Start `spec`'s backend with `opts`, send `init` (api_version 1, version 1.2.3, author
    /// Tests) and wait for `ready`.
    pub fn start(spec: &BackendSpec, opts: &SpawnOptions) -> Backend {
        Backend::start_api(spec, opts, Some(1))
    }

    /// [`Backend::start`] with `api_version`.
    pub fn start_api(spec: &BackendSpec, opts: &SpawnOptions, api_version: Option<u32>) -> Backend {
        let child = native::spawn_backend(spec, opts).unwrap_or_else(|e| panic!("spawn_backend: {e}"));
        let (stdin, stdout, mut stderr, process, report) = child.split();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).split(b'\n') {
                let Ok(line) = line else { break };
                if tx.send(decode_line::<BackendToHost>(&line).map_err(|e| e.to_string())).is_err() {
                    return;
                }
            }
        });
        let err = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&err);
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = stderr.read(&mut buf) {
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        let mut b = Backend { process, report, stdin: Some(stdin), rx, stderr: err, next_id: 1, emits: Vec::new() };
        let init = BackendInit {
            env: spec.env("1.2.3", "Tests"),
            api_version,
            backend: "main.py".into(),
            programs: spec.programs.clone(),
            actions: BTreeMap::new(),
        };
        b.send(&HostToBackend::Init(Box::new(init)));
        while !matches!(b.next(), BackendToHost::Ready) {}
        b
    }

    /// Write one line.
    pub fn send(&mut self, m: &HostToBackend) {
        let w = self.stdin.as_mut().expect("stdin open");
        w.write_all(&encode_line(m).expect("encodes")).expect("write to the backend");
        w.flush().unwrap();
    }

    /// The next line that is not a broker call (refused with `ENOTSUP`) or an `emit` (recorded).
    pub fn next(&mut self) -> BackendToHost {
        match self.next_within(TIMEOUT) {
            Some(m) => m,
            None => panic!("no line within {TIMEOUT:?}\nstderr: {}", self.stderr()),
        }
    }

    /// [`Backend::next`], or `None` when no such line comes within `d`.
    pub fn next_within(&mut self, d: Duration) -> Option<BackendToHost> {
        let end = Instant::now() + d;
        loop {
            match self.rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(Ok(BackendToHost::Call { id, m, .. })) => {
                    let e = RpcError::new(ErrorCode::Enotsup, format!("{m} is not offered by the test host"));
                    self.send(&HostToBackend::Result { id, outcome: Outcome::Err(e) });
                }
                Ok(Ok(BackendToHost::Emit { event, args })) => self.emits.push((event, args)),
                Ok(Ok(m)) => return Some(m),
                Ok(Err(e)) => panic!("a line hostd would refuse: {e}\nstderr: {}", self.stderr()),
                Err(mpsc::RecvTimeoutError::Timeout) => return None,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("the backend closed its stdout\nstderr: {}", self.stderr())
                }
            }
        }
    }

    /// `decky.call` with positional `args`; parts are joined.
    pub fn call(&mut self, method: &str, args: Vec<Value>) -> Result<Value, RpcError> {
        self.invoke(BackendCallParams { method: method.into(), args: Some(args), kwargs: None })
    }

    /// `decky.call` with `p`.
    pub fn invoke(&mut self, p: BackendCallParams) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&HostToBackend::Invoke { id, p });
        let mut parts = String::new();
        loop {
            match self.next() {
                BackendToHost::Part { id: i, data } if i == id => parts.push_str(&data),
                BackendToHost::Reply { id: i, outcome } if i == id => {
                    return match outcome.into_result() {
                        Ok(Value::Null) if !parts.is_empty() => Ok(serde_json::from_str(&parts).expect("joined parts")),
                        r => r,
                    };
                }
                other => panic!("unexpected line {other:?}"),
            }
        }
    }

    /// Run `src`, which defines `test(plugin)`, in the `basic` fixture's `run` method.
    pub fn run(&mut self, src: &str) -> Result<Value, RpcError> {
        self.call("run", vec![Value::String(src.into())])
    }

    /// Everything on stderr after the isolation line so far.
    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned()
    }

    /// `shutdown`, then the exit.
    pub fn shutdown(mut self) -> SandboxExit {
        self.send(&HostToBackend::Shutdown { uninstall: false });
        let status = self.process.wait_timeout(TIMEOUT).unwrap().expect("the backend exits after shutdown");
        self.process.exit_kind(status)
    }
}
