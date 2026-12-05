// SPDX-License-Identifier: GPL-2.0-or-later
//! Integration harness: a whole host in-process under `BATHYS_HOME=<tempdir>` with fake
//! backends, plus a WebSocket client over the unix socket.
//!
//! ```ignore
//! mod harness;
//! use harness::{Harness, HarnessBuilder};
//!
//! let h = HarnessBuilder::new().native_runtime().fake_steam().start().await;
//! let id = h.install_dir(&h.write_plugin("hello", manifest_json, "export {}")).await;
//! let mut c = h.connect(ClientKind::Home).await;          // hello done, trusted
//! let v = c.request("plugins.list", json!({})).await.unwrap();
//! h.shutdown().await;
//! ```
//!
//! What is fake: the store ([`FakeStore`], unpacked package directories instead of `.bpk`),
//! Steam (a copy of bathys-steam's synthetic fixture home at `<root>/home`, an empty
//! `<root>/proc`, no commands ever run), hardware (bathys-system's in-memory fakes; a private
//! `dbus-daemon` with [`PrivateBus`] where a test needs the D-Bus clients), the wall clock
//! (system time unless a test sets one in [`HarnessBuilder::configure`]). What is real: every
//! hostd module, `state.json`, the unix socket with its peer-credential check, the WebSocket,
//! and — when chosen — the plugin runtime: [`HarnessBuilder::native_runtime`] (the native
//! `bathys-runtime` binary, fast, no isolation) or [`HarnessBuilder::sandbox`] (the real
//! `bathys-sandbox` + `runtime.wasm`, no cgroup scope).
//!
//! Module engineers adjust their own config through [`HarnessBuilder::configure`] instead of
//! editing this file; add a helper here only when several modules need it.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use bathys_hostd::launcher::{NativeLauncher, SandboxFiles, SandboxLauncher};
use bathys_hostd::registry::fake_store::{make_writable, FakeStore};
use bathys_hostd::registry::StoreBackend;
use bathys_hostd::types::{ClientKind, ErrorCode, Permission, PluginId, RpcError};
use bathys_hostd::{Host, HostConfig, HostCtx, HostHandle, ShutdownReason};
use bathys_proto::api::{HelloResult, Push, ServerMessage};
use bathys_proto::paths::Paths;

/// How long a request may take before the harness fails the test.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------------------------
// Locating build outputs
// ---------------------------------------------------------------------------------------------

/// `target/<profile>` of this test binary (`target/debug/deps/<test>` → `target/debug`).
pub fn profile_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("current_exe");
    exe.parent().and_then(Path::parent).expect("test binary is in target/<profile>/deps").to_owned()
}

/// The native runtime binary: `BATHYS_TEST_RUNTIME_BIN`, else `target/<profile>/bathys-runtime`.
/// Panics with the build command when it is missing.
pub fn runtime_bin() -> PathBuf {
    let p = std::env::var_os("BATHYS_TEST_RUNTIME_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| profile_dir().join("bathys-runtime"));
    assert!(p.is_file(), "native runtime {} not found; build it with `cargo build -p bathys-runtime`", p.display());
    p
}

/// `BATHYS_TEST_REQUIRE_SANDBOX=1` (CI sets it): a sandbox or media worker that cannot run on
/// this machine fails the test instead of skipping it.
pub fn sandbox_required() -> bool {
    std::env::var_os("BATHYS_TEST_REQUIRE_SANDBOX").is_some_and(|v| v == "1")
}

/// The sandbox exec and runtime module: `BATHYS_TEST_SANDBOX` / `BATHYS_TEST_RUNTIME_WASM`, else
/// `target/<profile>/bathys-sandbox` and `target/wasm32-wasip1/release-wasm/bathys-runtime.wasm`.
/// Panics with the build commands when either is missing.
pub fn sandbox_files(cache_dir: &Path) -> SandboxFiles {
    let exec = std::env::var_os("BATHYS_TEST_SANDBOX")
        .map(PathBuf::from)
        .unwrap_or_else(|| profile_dir().join("bathys-sandbox"));
    let wasm = std::env::var_os("BATHYS_TEST_RUNTIME_WASM").map(PathBuf::from).unwrap_or_else(|| {
        profile_dir().parent().expect("target dir").join("wasm32-wasip1/release-wasm/bathys-runtime.wasm")
    });
    assert!(exec.is_file(), "sandbox exec {} not found; build it with `cargo build -p bathys-sandbox`", exec.display());
    assert!(
        wasm.is_file(),
        "runtime.wasm {} not found; build it with `cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm`",
        wasm.display()
    );
    SandboxFiles {
        exec,
        runtime_wasm: wasm,
        cache_dir: cache_dir.to_owned(),
        bwrap: bathys_sandbox::probe::find_in_path("bwrap"),
        python: python(),
        bridge: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/decky/python"),
    }
}

/// The Python backends' interpreter in tests: `BATHYS_PYTHON`, else `python3` from `PATH` (§2; the pinned CPython is
/// a release build's).
pub fn python() -> PathBuf {
    std::env::var_os("BATHYS_PYTHON")
        .map(PathBuf::from)
        .or_else(|| bathys_sandbox::probe::find_in_path("python3"))
        .unwrap_or_else(|| PathBuf::from("/nonexistent/python3"))
}

/// Stands in for `systemd-run --user --scope`, which CI runners and containers lack and a backend needs (§5.1):
/// runs the launch as it is.
#[derive(Debug)]
pub struct TestScope;

impl bathys_sandbox::ScopeRunner for TestScope {
    fn prefix(&self, _unit: &str, _limits: &bathys_sandbox::CgroupLimits) -> Result<Vec<std::ffi::OsString>, String> {
        Ok(vec![bathys_sandbox::probe::find_in_path("env").ok_or("env not found")?.into()])
    }
}

/// Can Python backends run here (bwrap, Landlock, an interpreter)? Skips with a message, or fails under
/// `BATHYS_TEST_REQUIRE_SANDBOX=1`.
pub fn backends_usable() -> bool {
    let bwrap = bathys_sandbox::probe::find_in_path("bwrap");
    let works = bwrap.map_or(Err("bwrap not installed".into()), |b| {
        bathys_sandbox::probe::check_bwrap(&b, &sandbox_files(&shared_module_cache()).exec)
    });
    let why = bathys_sandbox::native::unavailable(&bathys_sandbox::probe::probe(), &works)
        .map(str::to_owned)
        .or_else(|| (!python().is_file()).then(|| "no python3".to_owned()));
    if let Some(why) = &why {
        assert!(!sandbox_required(), "Python backends cannot run here ({why}) and BATHYS_TEST_REQUIRE_SANDBOX=1");
        eprintln!("SKIP: Python backends cannot run here: {why}");
    }
    why.is_none()
}

/// One precompiled-module cache for every test (`<target>/tmp/hostd-sandbox-modules`, 0700).
/// bathys-sandbox writes each entry atomically (temp file and rename), and the launcher
/// verifies the module's hash before every use, so concurrent hosts can share it.
pub fn shared_module_cache() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("hostd-sandbox-modules")
}

// ---------------------------------------------------------------------------------------------
// Fake Steam root
// ---------------------------------------------------------------------------------------------

/// A copy of bathys-steam's synthetic fixture home (`crates/bathys-steam/tests/fixtures`): a
/// native Steam root at `<home>/.local/share/Steam` (symlinked from `.steam/steam` and
/// `.steam/root`), a second library at `<base>/lib2`, users, shortcuts and app manifests.
#[derive(Debug, Clone)]
pub struct FakeSteam {
    /// The user's home (`<base>/home`, where `SteamConfig::fake` looks).
    pub home: PathBuf,
    /// The Steam root.
    pub root: PathBuf,
    /// The second library folder.
    pub lib2: PathBuf,
}

fn copy_tree(from: &Path, to: &Path, subst: &[(&str, String)]) {
    fs::create_dir_all(to).unwrap();
    for ent in fs::read_dir(from).unwrap() {
        let ent = ent.unwrap();
        let dest = to.join(ent.file_name());
        let ty = ent.file_type().unwrap();
        let name = ent.file_name().to_string_lossy().into_owned();
        if ty.is_dir() {
            copy_tree(&ent.path(), &dest, subst);
        } else if (name.ends_with(".vdf") && name != "shortcuts.vdf") || name.ends_with(".acf") {
            let mut text = fs::read_to_string(ent.path()).unwrap();
            for (k, v) in subst {
                text = text.replace(k, v);
            }
            fs::write(&dest, text).unwrap();
        } else {
            fs::copy(ent.path(), &dest).unwrap();
        }
    }
}

impl FakeSteam {
    /// Install the fixture under `base` (`base/home`, `base/lib2`, empty `base/proc` and
    /// `base/system`).
    pub fn install(base: &Path) -> FakeSteam {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bathys-steam/tests/fixtures");
        let home = base.join("home");
        let lib2 = base.join("lib2");
        let subst = vec![
            ("@HOME@", home.display().to_string()),
            ("@LIB2@", lib2.display().to_string()),
            ("@MISSING@", base.join("sdcard-not-inserted").display().to_string()),
        ];
        copy_tree(&fixtures.join("home"), &home, &subst);
        copy_tree(&fixtures.join("lib2"), &lib2, &subst);
        let root = home.join(".local/share/Steam");
        fs::create_dir_all(root.join("steamapps/common")).unwrap();
        symlink(&root, home.join(".steam/steam")).unwrap();
        symlink(&root, home.join(".steam/root")).unwrap();
        for d in ["proc", "system"] {
            fs::create_dir_all(base.join(d)).unwrap();
        }
        FakeSteam { home, root, lib2 }
    }
}

// ---------------------------------------------------------------------------------------------
// Private D-Bus
// ---------------------------------------------------------------------------------------------

/// A private `dbus-daemon --session` for tests that run bathys-system's real clients against
/// `bathys_system::bus_fakes` (use its address in `HardwareBackends::Buses`). Killed on drop.
pub struct PrivateBus {
    child: Child,
    /// The bus address.
    pub address: String,
}

impl PrivateBus {
    /// Start a bus, or `None` (with a note on stderr) when `dbus-daemon` is not installed.
    pub fn start() -> Option<PrivateBus> {
        use std::io::{BufRead, BufReader};
        let mut child = match Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("SKIP: cannot run dbus-daemon: {e}");
                return None;
            }
        };
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("piped stdout")).read_line(&mut line).expect("bus address");
        let address = line.trim().to_owned();
        assert!(!address.is_empty(), "dbus-daemon printed no address");
        Some(PrivateBus { child, address })
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------------------------
// Builder and harness
// ---------------------------------------------------------------------------------------------

/// Builds a [`Harness`].
pub struct HarnessBuilder {
    root: tempfile::TempDir,
    config: HostConfig,
    store: FakeStore,
    fake_steam: bool,
}

impl Default for HarnessBuilder {
    fn default() -> Self {
        HarnessBuilder::new()
    }
}

impl HarnessBuilder {
    /// A fresh `BATHYS_HOME` with every backend fake and no runtime launcher (launches are
    /// refused until [`HarnessBuilder::native_runtime`] or [`HarnessBuilder::sandbox`]).
    pub fn new() -> HarnessBuilder {
        HarnessBuilder::reuse(tempfile::Builder::new().prefix("bathys-hostd-test-").tempdir().expect("tempdir"))
    }

    /// A builder over an existing `BATHYS_HOME` (from [`Harness::stop`]): a restarted host
    /// sees the same state, installed plugins and `runs.json`.
    pub fn reuse(root: tempfile::TempDir) -> HarnessBuilder {
        let paths = Paths::under(root.path());
        let store = FakeStore::new(paths.clone());
        let mut config = HostConfig::fake(paths);
        config.registry.store = Arc::new(store.clone());
        HarnessBuilder { root, config, store, fake_steam: false }
    }

    /// The paths the host will use.
    pub fn paths(&self) -> &Paths {
        &self.config.paths
    }

    /// The `BATHYS_HOME` directory.
    pub fn root(&self) -> &Path {
        self.root.path()
    }

    /// Run plugins with the native `bathys-runtime` binary (no isolation; tests only).
    pub fn native_runtime(mut self) -> HarnessBuilder {
        let l = NativeLauncher::new(runtime_bin(), &self.config.paths).expect("native launcher");
        self.config.supervisor.launcher = Arc::new(l);
        self
    }

    /// Run plugins in the real sandbox (`bathys-sandbox` + `runtime.wasm`), without a cgroup
    /// scope (no user systemd in CI). The precompiled module cache is shared by every test
    /// ([`shared_module_cache`]): compiling runtime.wasm with a debug build of wasmtime takes
    /// longer than [`REQUEST_TIMEOUT`].
    pub fn sandbox(mut self) -> HarnessBuilder {
        let files = sandbox_files(&shared_module_cache());
        let opts = bathys_sandbox::SpawnOptions { scope: Arc::new(bathys_sandbox::NoScope), ..Default::default() };
        self.config.supervisor.launcher =
            Arc::new(SandboxLauncher::with_options(files, opts).expect("sandbox launcher"));
        self
    }

    /// [`HarnessBuilder::sandbox`] with Python backends (§5.5): the test interpreter ([`python`]), the repository's
    /// bridge and [`TestScope`] in place of a cgroup scope.
    pub fn backends(mut self) -> HarnessBuilder {
        let files = sandbox_files(&shared_module_cache());
        let opts = bathys_sandbox::SpawnOptions { scope: Arc::new(TestScope), ..Default::default() };
        self.config.supervisor.launcher =
            Arc::new(SandboxLauncher::with_options(files, opts).expect("sandbox launcher"));
        self
    }

    /// Put a fake Steam root at `<root>/home` ([`FakeSteam`]).
    pub fn fake_steam(mut self) -> HarnessBuilder {
        self.fake_steam = true;
        self
    }

    /// Start with `--safe`.
    pub fn safe_mode(mut self) -> HarnessBuilder {
        self.config.safe = true;
        self
    }

    /// Change anything in the host configuration (a module's own config, the clock, …).
    pub fn configure(mut self, f: impl FnOnce(&mut HostConfig)) -> HarnessBuilder {
        f(&mut self.config);
        self
    }

    /// Start the host; panics if it does not start.
    pub async fn start(self) -> Harness {
        self.try_start().await.unwrap_or_else(|(e, _)| panic!("host did not start: {e}"))
    }

    /// Start the host, returning the error (and the builder's directory) if it does not start.
    pub async fn try_start(self) -> Result<Harness, (bathys_hostd::StartError, tempfile::TempDir)> {
        let steam = self.fake_steam.then(|| FakeSteam::install(self.root.path()));
        let paths = self.config.paths.clone();
        match Host::start(self.config).await {
            Ok(handle) => Ok(Harness { handle: Some(handle), paths, store: self.store, steam, root: Some(self.root) }),
            Err(e) => Err((e, self.root)),
        }
    }
}

/// A running host.
pub struct Harness {
    handle: Option<HostHandle>,
    /// Its paths.
    pub paths: Paths,
    /// The fake store (shared with the registry).
    pub store: FakeStore,
    /// The fake Steam root, if requested.
    pub steam: Option<FakeSteam>,
    root: Option<tempfile::TempDir>,
}

impl Harness {
    /// A host with the default builder.
    pub async fn start() -> Harness {
        HarnessBuilder::new().start().await
    }

    /// The host context (services, state, bus).
    pub fn ctx(&self) -> &HostCtx {
        self.handle.as_ref().expect("running").ctx()
    }

    /// The `BATHYS_HOME` directory.
    pub fn root(&self) -> &Path {
        self.root.as_ref().expect("root").path()
    }

    /// A WebSocket client over the unix socket that has said `hello` as `kind`.
    pub async fn connect(&self, kind: ClientKind) -> Client {
        let mut c = self.connect_raw().await;
        c.hello(kind).await.expect("hello");
        c
    }

    /// A WebSocket client over the unix socket, before `hello`.
    pub async fn connect_raw(&self) -> Client {
        Client::connect(&self.paths.socket_path()).await
    }

    /// Write an unpacked package directory `<root>/src/<name>/` with `manifest` and
    /// `main.js` (plus any extra `(path, bytes)` files) and return it.
    pub fn write_plugin(&self, name: &str, manifest: &Value, main_js: &str, extra: &[(&str, &[u8])]) -> PathBuf {
        let dir = self.root().join("src").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("manifest.json"), serde_json::to_vec_pretty(manifest).unwrap()).unwrap();
        fs::write(dir.join("main.js"), main_js).unwrap();
        for (p, bytes) in extra {
            let f = dir.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, bytes).unwrap();
        }
        dir
    }

    /// Install an unpacked package directory as a local package, grant every permission it
    /// requests and enable it, bypassing the consent prompt (tests of other modules; the
    /// consent flow is tested through the API). Returns the plugin id.
    pub async fn install_dir(&self, dir: &Path) -> PluginId {
        self.install_dir_with(dir, None, true).await
    }

    /// [`Harness::install_dir`] with explicit grants (`None`: everything requested) and enabled
    /// state.
    pub async fn install_dir_with(&self, dir: &Path, granted: Option<Vec<Permission>>, enabled: bool) -> PluginId {
        let staged = self.store.open_file(dir).await.expect("open package dir");
        let m = staged.manifest.clone();
        self.store.install(&staged).await.expect("install");
        self.store.set_current(&m.id, &m.version).await.expect("set current");
        let granted = granted.unwrap_or_else(|| m.permissions.clone());
        self.ctx()
            .state()
            .update(|d| {
                d.set_consent(&m.id, &m.version, granted);
                d.file.consented_api.insert(m.id.clone(), bathys_proto::HOST_API_VERSION_STR.into());
                d.set_enabled(&m.id, enabled);
                Ok(())
            })
            .expect("write state");
        self.ctx().svc().registry.reload().await.expect("registry reload");
        m.id.clone()
    }

    /// Shut the host down cleanly (the temp dir is removed afterwards).
    pub async fn shutdown(self) -> ShutdownReason {
        self.stop().await.0
    }

    /// Shut the host down cleanly and keep its `BATHYS_HOME` for [`HarnessBuilder::reuse`].
    pub async fn stop(mut self) -> (ShutdownReason, tempfile::TempDir) {
        let handle = self.handle.take().expect("running");
        let reason = handle.shutdown().await;
        (reason, self.root.take().expect("root"))
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        // Installed versions are read-only; make them removable so the temp dir is deleted.
        let _ = make_writable(&self.paths.plugins_dir());
    }
}

/// A minimal valid manifest for tests (`id` must be reverse-DNS with three labels).
pub fn manifest(id: &str, extra: Value) -> Value {
    let mut m = json!({
        "manifestVersion": 1,
        "id": id,
        "name": "Test Plugin",
        "version": "1.0.0",
        "description": "A plugin for hostd integration tests.",
        "api": "^1.1",
    });
    if let (Value::Object(m), Value::Object(e)) = (&mut m, extra) {
        m.extend(e);
    }
    m
}

// ---------------------------------------------------------------------------------------------
// WebSocket client
// ---------------------------------------------------------------------------------------------

/// A §8.2 client over the unix socket.
pub struct Client {
    ws: WebSocketStream<UnixStream>,
    next_id: u64,
    pushes: VecDeque<Push>,
}

impl Client {
    /// Connect and upgrade (no `hello`).
    pub async fn connect(socket: &Path) -> Client {
        let stream = UnixStream::connect(socket).await.unwrap_or_else(|e| panic!("connect {}: {e}", socket.display()));
        let (ws, _resp) =
            tokio_tungstenite::client_async("ws://localhost/api/ws", stream).await.expect("WebSocket upgrade");
        Client { ws, next_id: 1, pushes: VecDeque::new() }
    }

    /// Send `hello {client, version}`.
    pub async fn hello(&mut self, kind: ClientKind) -> Result<HelloResult, RpcError> {
        let client = serde_json::to_value(kind).unwrap();
        let v = self.request("hello", json!({ "client": client, "version": "test" })).await?;
        Ok(serde_json::from_value(v).expect("hello result"))
    }

    /// Send a raw text frame.
    pub async fn send_text(&mut self, text: &str) {
        self.ws.send(Message::text(text.to_owned())).await.expect("send");
    }

    /// Send `{id, op, p}` and wait for its response (pushes that arrive meanwhile are kept for
    /// [`Client::next_push`]). Panics after [`REQUEST_TIMEOUT`] or if the connection closes.
    pub async fn request(&mut self, op: &str, p: Value) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send_text(&json!({ "id": id, "op": op, "p": p }).to_string()).await;
        self.response(id).await
    }

    /// Wait for the response with `id`.
    pub async fn response(&mut self, id: u64) -> Result<Value, RpcError> {
        let deadline = tokio::time::Instant::now() + REQUEST_TIMEOUT;
        loop {
            let msg = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .unwrap_or_else(|_| panic!("no response to request {id} within {REQUEST_TIMEOUT:?}"));
            let Some(Ok(Message::Text(t))) = msg else {
                panic!("connection ended while waiting for request {id}: {msg:?}");
            };
            match serde_json::from_str::<ServerMessage>(t.as_str())
                .unwrap_or_else(|e| panic!("bad server message {t}: {e}"))
            {
                ServerMessage::Response(r) if r.id == id => return r.outcome.into_result(),
                ServerMessage::Response(_) => {}
                ServerMessage::Push(p) => self.pushes.push_back(p),
            }
        }
    }

    /// The next push (buffered first), or `None` after `timeout`.
    pub async fn next_push(&mut self, timeout: Duration) -> Option<Push> {
        if let Some(p) = self.pushes.pop_front() {
            return Some(p);
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return None,
                Ok(Some(Ok(Message::Text(t)))) => match serde_json::from_str::<ServerMessage>(t.as_str()) {
                    Ok(ServerMessage::Push(p)) => return Some(p),
                    Ok(ServerMessage::Response(_)) => {}
                    Err(e) => panic!("bad server message {t}: {e}"),
                },
                Ok(Some(Ok(_))) => {}
                Ok(other) => panic!("connection ended while waiting for a push: {other:?}"),
            }
        }
    }

    /// The next push named `ev`, skipping others, or `None` after `timeout`.
    pub async fn push_named(&mut self, ev: &str, timeout: Duration) -> Option<Push> {
        if let Some(i) = self.pushes.iter().position(|p| p.ev == ev) {
            return self.pushes.remove(i);
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            match self.next_push(left).await {
                Some(p) if p.ev == ev => return Some(p),
                Some(_) => {}
                None => return None,
            }
        }
    }

    /// Does the server close the connection within `timeout`?
    pub async fn closed_within(&mut self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return false,
                Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => return true,
                Ok(Some(Ok(_))) => {}
            }
        }
    }
}

/// Assert an error code.
#[track_caller]
pub fn assert_code(r: Result<Value, RpcError>, code: ErrorCode) -> RpcError {
    match r {
        Err(e) if e.code == code => e,
        other => panic!("expected {code}, got {other:?}"),
    }
}
