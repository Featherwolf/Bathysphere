// SPDX-License-Identifier: GPL-2.0-or-later
//! End-to-end support (`tests/e2e_*.rs`): the build outputs a real install needs, plugins built
//! from `tests/fixtures/e2e/<name>/` with the SDK and esbuild and packed as `.bpk` by
//! bathys-store's writer, a host with production components where a test can have them (the
//! real installed-plugin store, the real sandbox with `runtime.wasm`, the 1 s consent input
//! delay, the production supervisor timings) and test doubles only where the machine has nothing
//! real (Steam's files, hardware, the network: a local TLS server signed by a per-test CA), and
//! helpers for trees, pushes, processes and measurements.
//!
//! Build outputs: unless `BATHYS_E2E_PREBUILT` is set, the first test of a binary runs
//! `cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm`,
//! `cargo build -p bathys-media --target wasm32-wasip1 --release` (the profiles
//! `installer/release/artifacts.tsv` ships them with) and
//! `cargo build -p bathys-sandbox --release --target x86_64-unknown-linux-musl` (the static build
//! §2 ships; `--release` for the host target when the musl target is not installed) into this
//! workspace's target directory, so the tests always run the current sources. With
//! `BATHYS_E2E_PREBUILT` the outputs must exist (`BATHYS_TEST_SANDBOX`,
//! `BATHYS_TEST_RUNTIME_WASM` and `BATHYS_TEST_MEDIA_WASM` override their paths;
//! `BATHYS_E2E_HOSTD` runs another `bathys-hostd` binary in `tests/e2e_daemon.rs`, e.g. a release
//! build for memory numbers). Plugins need `npm ci` at the repository root (esbuild and
//! `@bathysphere/sdk` with its `dist/`).

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use bathys_hostd::broker::net::{EgressConfig, StaticResolver};
use bathys_hostd::launcher::{SandboxFiles, SandboxLauncher};
use bathys_hostd::registry::real_store::RealStore;
use bathys_proto::api::Push;

use crate::harness::{Client, HarnessBuilder};

// ---------------------------------------------------------------------------------------------
// Build outputs
// ---------------------------------------------------------------------------------------------

/// The repository root.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repository root")
}

/// The workspace target directory of this test binary (`target/<profile>/deps/<test>`).
pub fn target_dir() -> PathBuf {
    crate::harness::profile_dir().parent().expect("target dir").to_owned()
}

/// What a real install puts under `$prefix`.
#[derive(Debug, Clone)]
pub struct Artifacts {
    /// `bathys-sandbox` (static musl build when available).
    pub sandbox: PathBuf,
    /// `runtime.wasm` (release-wasm profile).
    pub runtime_wasm: PathBuf,
    /// `media.wasm` (release profile, as shipped).
    pub media_wasm: PathBuf,
    /// The `bathys-hostd` binary cargo built for these tests.
    pub hostd: PathBuf,
}

const MUSL: &str = "x86_64-unknown-linux-musl";

fn cargo(args: &[&str]) -> Result<(), String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut child = Command::new(&cargo)
        .args(args)
        .arg("--manifest-path")
        .arg(repo_root().join("Cargo.toml"))
        .arg("--target-dir")
        .arg(target_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    let mut err = child.stderr.take().expect("piped stderr");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut err, &mut s);
        s
    });
    let deadline = Instant::now() + Duration::from_secs(1800);
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            return Err(format!("`cargo {}` did not finish within 30 min", args.join(" ")));
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let stderr = reader.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(format!("`cargo {}` failed ({status}):\n{stderr}", args.join(" ")))
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

/// The build outputs, built once per test binary (see the module docs).
pub fn artifacts() -> &'static Artifacts {
    static A: OnceLock<Artifacts> = OnceLock::new();
    A.get_or_init(|| {
        let t = target_dir();
        let runtime_dir = t.join("wasm32-wasip1/release-wasm");
        let media_dir = t.join("wasm32-wasip1/release");
        let musl = t.join(MUSL).join("release/bathys-sandbox");
        let host = t.join("release/bathys-sandbox");
        let mut sandbox = if musl.is_file() { musl.clone() } else { host.clone() };
        if std::env::var_os("BATHYS_E2E_PREBUILT").is_none() {
            let started = Instant::now();
            // The profiles a release ships them with (installer/release/artifacts.tsv).
            cargo(&["build", "-p", "bathys-runtime", "--target", "wasm32-wasip1", "--profile", "release-wasm"])
                .unwrap_or_else(|e| panic!("{e}"));
            cargo(&["build", "-p", "bathys-media", "--target", "wasm32-wasip1", "--release"])
                .unwrap_or_else(|e| panic!("{e}"));
            sandbox = match cargo(&["build", "-p", "bathys-sandbox", "--release", "--target", MUSL]) {
                Ok(()) => musl,
                Err(e) => {
                    eprintln!("NOTE: no static musl build of bathys-sandbox ({e}); using the host target");
                    cargo(&["build", "-p", "bathys-sandbox", "--release"]).unwrap_or_else(|e| panic!("{e}"));
                    host
                }
            };
            eprintln!("e2e: build outputs up to date in {:.1} s", started.elapsed().as_secs_f64());
        }
        let a = Artifacts {
            sandbox: env_path("BATHYS_TEST_SANDBOX").unwrap_or(sandbox),
            runtime_wasm: env_path("BATHYS_TEST_RUNTIME_WASM")
                .unwrap_or_else(|| runtime_dir.join("bathys-runtime.wasm")),
            media_wasm: env_path("BATHYS_TEST_MEDIA_WASM").unwrap_or_else(|| media_dir.join("bathys-media.wasm")),
            hostd: env_path("BATHYS_E2E_HOSTD").unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_bathys-hostd"))),
        };
        for p in [&a.sandbox, &a.runtime_wasm, &a.media_wasm, &a.hostd] {
            assert!(p.is_file(), "build output {} is missing (see tests/e2e_support/mod.rs)", p.display());
        }
        a
    })
}

/// The precompiled-module cache the in-process e2e hosts share (a fresh `BATHYS_HOME` would
/// otherwise compile runtime.wasm again for every test).
pub fn module_cache() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("e2e-sandbox-modules")
}

// ---------------------------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------------------------

/// The fixture directory of plugin `name`.
pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/e2e").join(name)
}

/// A built plugin: its package directory and its packed `.bpk`.
#[derive(Debug, Clone)]
pub struct BuiltPlugin {
    /// The plugin id.
    pub id: String,
    /// The package directory (`manifest.json`, `main.js`, `README.md`, `LICENSE`).
    pub dir: PathBuf,
    /// The `.bpk`.
    pub bpk: PathBuf,
    /// SHA-256 of the `.bpk`, lowercase hex.
    pub sha256: String,
}

/// Build fixture `name` into `out`: `src/main.tsx` (or `src/main.js`) bundled with esbuild the
/// way `bathys-plugin build` bundles (one ES2023 module, `@bathysphere/sdk` for JSX), the
/// manifest, README and LICENSE copied, then packed with bathys-store's deterministic writer.
pub fn build_plugin(name: &str, out: &Path) -> BuiltPlugin {
    let src = fixture(name);
    let dir = out.join(format!("{name}-pkg"));
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["manifest.json", "README.md", "LICENSE"] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap_or_else(|e| panic!("{name}/{f}: {e}"));
    }
    let entry = ["src/main.tsx", "src/main.ts", "src/main.js"]
        .iter()
        .map(|e| src.join(e))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("fixture {name} has no src/main.*"));
    let esbuild = repo_root().join("node_modules/.bin/esbuild");
    assert!(esbuild.exists(), "{} is missing: run `npm ci` at the repository root", esbuild.display());
    let sdk = repo_root().join("node_modules/@bathysphere/sdk/dist/index.js");
    assert!(sdk.is_file(), "{} is missing: run `npm ci` and `npm run build -w @bathysphere/sdk`", sdk.display());
    let out_js = dir.join("main.js");
    let o = Command::new(&esbuild)
        .arg(&entry)
        .args([
            "--bundle",
            "--format=esm",
            "--platform=neutral",
            "--target=es2023",
            "--main-fields=module,main",
            "--conditions=module",
            "--resolve-extensions=.tsx,.ts,.jsx,.js,.mjs,.json",
            "--jsx=automatic",
            "--jsx-import-source=@bathysphere/sdk",
            "--charset=utf8",
            "--tree-shaking=true",
            "--log-level=warning",
        ])
        .arg(format!("--outfile={}", out_js.display()))
        .current_dir(&src)
        .output()
        .expect("run esbuild");
    assert!(o.status.success(), "esbuild failed for {name}: {}", String::from_utf8_lossy(&o.stderr));
    pack(dir, out)
}

/// Build fork fixture `name` as a Decky fork is built (§5.6, §9.3): a copy of `tests/fixtures/e2e/<name>/` built with
/// `bathys-plugin build --decky` (the frontend bundled with @bathysphere/decky, the backend's files copied), then its
/// `dist/` packed with bathys-store's deterministic writer.
pub fn build_fork(name: &str, out: &Path) -> BuiltPlugin {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
            match e.file_type().unwrap().is_dir() {
                true => copy(&e.path(), &to.join(e.file_name())),
                false => drop(std::fs::copy(e.path(), to.join(e.file_name())).unwrap()),
            }
        }
    }
    let src = out.join(format!("{name}-src"));
    copy(&fixture(name), &src);
    let cli = repo_root().join("packages/plugin-cli/bin/bathys-plugin.js");
    let o = Command::new("node").arg(cli).args(["build", "--decky"]).current_dir(&src).output().expect("run node");
    let log = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(
        o.status.success(),
        "`bathys-plugin build --decky` failed for {name} (run `npm ci` at the repository root):\n{log}"
    );
    pack(src.join("dist"), out)
}

/// Pack the package directory `dir` into `out`.
fn pack(dir: PathBuf, out: &Path) -> BuiltPlugin {
    let manifest: Value = serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let id = manifest["id"].as_str().unwrap().to_owned();
    let version = manifest["version"].as_str().unwrap().to_owned();
    let bytes = bathys_store::package::write::pack_dir(&dir).unwrap_or_else(|e| panic!("pack {id}: {e}"));
    let bpk = out.join(format!("{id}-{version}.bpk"));
    std::fs::write(&bpk, &bytes).unwrap();
    BuiltPlugin { id, dir, bpk, sha256: hex::encode(Sha256::digest(&bytes)) }
}

// ---------------------------------------------------------------------------------------------
// A local TLS site with a per-test CA (net.fetch)
// ---------------------------------------------------------------------------------------------

/// One request the site answered.
#[derive(Debug, Clone)]
pub struct Seen {
    /// TLS SNI.
    pub sni: Option<String>,
    /// Method.
    pub method: String,
    /// Request target.
    pub target: String,
    /// Headers, names lowercased, in order.
    pub headers: Vec<(String, String)>,
}

impl Seen {
    /// Every value of header `name`.
    pub fn header(&self, name: &str) -> Vec<String> {
        self.headers.iter().filter(|(n, _)| n == name).map(|(_, v)| v.clone()).collect()
    }
}

/// An HTTPS server on 127.0.0.1 with a certificate for `names`, signed by a CA made for this test.
pub struct TlsSite {
    /// Its port.
    pub port: u16,
    /// The CA certificate hostd must trust.
    pub ca_der: rustls::pki_types::CertificateDer<'static>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl TlsSite {
    /// Serve `body` as `text/plain` (status 200) for every request.
    pub async fn start(names: &[&str], body: &'static str) -> TlsSite {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name.push(rcgen::DnType::CommonName, "Bathysphere e2e test CA");
        let ca_cert = ca.self_signed(&ca_key).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let params = rcgen::CertificateParams::new(names.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>()).unwrap();
        let cert = params.signed_by(&key, &ca_cert, &ca_key).unwrap();
        let der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
        let mut cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], der)
            .unwrap();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let acceptor = acceptor.clone();
                let seen = seen2.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else { return };
                    let sni = tls.get_ref().1.server_name().map(str::to_owned);
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let end = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i;
                        }
                        match tls.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&tmp[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let mut lines = head.split("\r\n");
                    let mut first = lines.next().unwrap_or_default().split(' ');
                    let method = first.next().unwrap_or_default().to_owned();
                    let target = first.next().unwrap_or_default().to_owned();
                    let headers = lines
                        .filter_map(|l| l.split_once(':'))
                        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                        .collect();
                    seen.lock().unwrap().push(Seen { sni, method, target, headers });
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nSet-Cookie: s=1\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tls.write_all(reply.as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        TlsSite { port, ca_der: ca_cert.der().clone(), seen }
    }

    /// Every request so far.
    pub fn hits(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// hostd's egress for this site: `hosts` resolve to 127.0.0.1 (the one non-public address
    /// allowed), the site's port stands for 443, and only this test's CA is trusted.
    pub fn egress(&self, hosts: &[&str]) -> EgressConfig {
        let resolver = Arc::new(StaticResolver::default());
        for h in hosts {
            resolver.set(h, vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]);
        }
        EgressConfig::for_tests(resolver, vec![self.ca_der.clone()], self.port, vec![IpAddr::V4(Ipv4Addr::LOCALHOST)])
    }
}

// ---------------------------------------------------------------------------------------------
// The host
// ---------------------------------------------------------------------------------------------

/// A host under a fresh `BATHYS_HOME` with the production pieces a test can run: the real
/// installed-plugin store (bathys-store), the real sandbox (bwrap or Landlock, seccomp, no
/// cgroup scope: there is no user systemd here) with `runtime.wasm` from [`artifacts`], the 1 s
/// consent input delay and the production supervisor timings; Steam is the fixture root and
/// hardware the in-memory fakes. `egress`: `net.fetch` to a [`TlsSite`] (default: no network).
pub fn host(egress: Option<EgressConfig>) -> HarnessBuilder {
    scoped_host(egress, Arc::new(bathys_sandbox::NoScope))
}

/// [`host`] that runs Python backends (§5.5): the test interpreter, the repository's bridge, and
/// [`crate::harness::TestScope`] where a backend needs a cgroup scope.
pub fn backend_host(egress: Option<EgressConfig>) -> HarnessBuilder {
    scoped_host(egress, Arc::new(crate::harness::TestScope))
}

fn scoped_host(egress: Option<EgressConfig>, scope: Arc<dyn bathys_sandbox::ScopeRunner>) -> HarnessBuilder {
    let a = artifacts().clone();
    HarnessBuilder::new().fake_steam().configure(move |cfg| {
        cfg.registry.store = Arc::new(RealStore::open(&cfg.paths).expect("open the installed-plugin store"));
        cfg.registry.consent_input_delay = bathys_hostd::consent::INPUT_DELAY;
        let files = SandboxFiles {
            exec: a.sandbox.clone(),
            runtime_wasm: a.runtime_wasm.clone(),
            cache_dir: module_cache(),
            bwrap: bathys_sandbox::probe::find_in_path("bwrap"),
            python: crate::harness::python(),
            bridge: repo_root().join("packages/decky/python"),
        };
        let opts = bathys_sandbox::SpawnOptions { scope, ..Default::default() };
        cfg.supervisor.launcher = Arc::new(SandboxLauncher::with_options(files, opts).expect("sandbox launcher"));
        if let Some(e) = egress {
            cfg.broker.egress = e;
        }
    })
}

/// Install `p` as a local package through the API the way Home does: `install.start {source:
/// "file"}`, then `consent.answer` after the 1 s input delay. Developer mode must be on.
pub async fn install(c: &mut Client, p: &BuiltPlugin) -> Value {
    let req = c
        .request("install.start", serde_json::json!({"source": "file", "path": p.bpk.display().to_string()}))
        .await
        .unwrap_or_else(|e| panic!("install.start {}: {e:?}", p.id));
    assert_eq!(req["plugin"]["id"], p.id.as_str());
    tokio::time::sleep(bathys_hostd::consent::INPUT_DELAY + Duration::from_millis(100)).await;
    c.request("consent.answer", serde_json::json!({"consentId": req["consentId"], "accept": true}))
        .await
        .unwrap_or_else(|e| panic!("consent.answer {}: {e:?}", p.id));
    req
}

/// `surface.open` of `plugin`'s panel `main`: `(inst, tree)`.
pub async fn open_panel(c: &mut Client, plugin: &str) -> (u64, Value) {
    let r = c
        .request("surface.open", serde_json::json!({"plugin": plugin, "surface": "panel", "id": "main", "ctx": {}}))
        .await
        .unwrap_or_else(|e| panic!("surface.open {plugin}: {e:?}"));
    (r["inst"].as_u64().unwrap(), r["tree"].clone())
}

/// `ui.event` on the button `key` of `tree` (an open `panel/main` instance of `plugin`).
pub async fn click(
    c: &mut Client,
    plugin: &str,
    inst: u64,
    tree: &Value,
    key: &str,
) -> Result<Value, bathys_hostd::types::RpcError> {
    let h = handler(tree, key);
    c.request(
        "ui.event",
        serde_json::json!({"plugin": plugin, "surface": "panel", "id": "main", "inst": inst, "handler": h}),
    )
    .await
}

// ---------------------------------------------------------------------------------------------
// Trees and pushes
// ---------------------------------------------------------------------------------------------

/// The node with `key` anywhere in `tree`.
pub fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"].as_array()?.iter().find_map(|c| node(c, key))
}

/// The `text` of the node with `key` (`""` when absent).
pub fn text(tree: &Value, key: &str) -> String {
    node(tree, key).and_then(|n| n["text"].as_str()).unwrap_or_default().to_owned()
}

/// The `onClick` handler of the button with `key`.
pub fn handler(tree: &Value, key: &str) -> String {
    node(tree, key)
        .and_then(|n| n["onClick"].as_str())
        .unwrap_or_else(|| panic!("no button {key} in {tree}"))
        .to_owned()
}

/// Is `tree` hostd's error card (§6.3: the plugin's name, an "Error" badge and the first error)?
pub fn is_error_card(tree: &Value) -> bool {
    let c = &tree["children"];
    c[0]["type"] == "badge" && c[0]["text"] == "Error" && c[1]["type"] == "text"
}

/// The message of an error card.
pub fn error_card_message(tree: &Value) -> String {
    tree["children"][1]["text"].as_str().unwrap_or_default().to_owned()
}

/// The text of a host status card (crash, suspension, stop: a panel with one callout).
pub fn status_card_text(tree: &Value) -> Option<String> {
    let c = tree["children"].as_array()?;
    (c.len() == 1 && c[0]["type"] == "callout").then(|| c[0]["text"].as_str().unwrap_or_default().to_owned())
}

/// A client that keeps every push it read while waiting for another one.
pub struct Pushes {
    /// Pushes read and not yet taken.
    pub kept: Vec<Push>,
}

impl Pushes {
    /// Nothing kept.
    pub fn new() -> Pushes {
        Pushes { kept: Vec::new() }
    }

    /// The first push (kept or new) for which `f` holds, or `None` after `timeout`.
    pub async fn take(&mut self, c: &mut Client, timeout: Duration, f: impl Fn(&Push) -> bool) -> Option<Push> {
        if let Some(i) = self.kept.iter().position(&f) {
            return Some(self.kept.remove(i));
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let p = c.next_push(left).await?;
            if f(&p) {
                return Some(p);
            }
            self.kept.push(p);
        }
    }

    /// The next `surface.tree` push of `plugin` whose tree satisfies `f`; panics after `timeout`
    /// naming `what`.
    pub async fn tree(
        &mut self,
        c: &mut Client,
        plugin: &str,
        timeout: Duration,
        what: &str,
        f: impl Fn(&Value) -> bool,
    ) -> Value {
        let p = self
            .take(c, timeout, |p| p.ev == "surface.tree" && p.p["plugin"] == plugin && f(&p.p["tree"]))
            .await
            .unwrap_or_else(|| panic!("no surface.tree push with {what} within {timeout:?}"));
        p.p["tree"].clone()
    }

    /// Drop the kept `surface.tree` pushes (older trees).
    pub fn forget_trees(&mut self) {
        self.kept.retain(|p| p.ev != "surface.tree");
    }
}

impl Default for Pushes {
    fn default() -> Self {
        Pushes::new()
    }
}

// ---------------------------------------------------------------------------------------------
// Processes and measurements
// ---------------------------------------------------------------------------------------------

/// One process below this one.
#[derive(Debug, Clone)]
pub struct Proc {
    /// Pid.
    pub pid: u32,
    /// Parent pid.
    pub ppid: u32,
    /// `comm`.
    pub comm: String,
    /// `VmRSS` in KiB.
    pub rss_kib: u64,
    /// `RssAnon` in KiB (private memory; shared file pages excluded).
    pub anon_kib: u64,
}

fn status_kib(status: &str, field: &str) -> u64 {
    status
        .lines()
        .find_map(|l| l.strip_prefix(field))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}

/// Every live process whose ancestry includes `root`.
pub fn descendants(root: u32) -> Vec<Proc> {
    let mut all = BTreeMap::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let Some(close) = stat.rfind(')') else { continue };
        let comm = stat[stat.find('(').map_or(0, |i| i + 1)..close].to_owned();
        let ppid: u32 = stat[close + 2..].split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        all.insert(
            pid,
            Proc { pid, ppid, comm, rss_kib: status_kib(&status, "VmRSS:"), anon_kib: status_kib(&status, "RssAnon:") },
        );
    }
    let mut out = Vec::new();
    for p in all.values() {
        let mut up = p.ppid;
        let mut hops = 0;
        while up != 0 && up != root && hops < 64 {
            up = all.get(&up).map_or(0, |q| q.ppid);
            hops += 1;
        }
        if up == root && p.pid != root {
            out.push(p.clone());
        }
    }
    out
}

/// The sandboxes below this process (`bathys-sandbox` processes; bwrap's own are listed apart).
pub fn sandboxes() -> (Vec<Proc>, Vec<Proc>) {
    let d = descendants(std::process::id());
    let sb = d.iter().filter(|p| p.comm.starts_with("bathys-sandbox")).cloned().collect();
    let bw = d.into_iter().filter(|p| p.comm == "bwrap").collect();
    (sb, bw)
}

/// Record a measurement: printed (`MEASURE …`, visible with `--nocapture`) and appended to
/// `<target>/tmp/e2e-measurements.txt`.
pub fn measure(line: &str) {
    eprintln!("MEASURE {line}");
    let p = Path::new(env!("CARGO_TARGET_TMPDIR")).join("e2e-measurements.txt");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes());
    }
}

/// Milliseconds since `t`.
pub fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}
