// SPDX-License-Identifier: GPL-2.0-or-later
//! The runtime launchers against the real runtime: `init` → `ready` → `shutdown` with the
//! native `bathys-runtime` binary and with `bathys-sandbox` + `runtime.wasm` (§5.1, §5.2).

mod harness;

use std::io::{BufRead, BufReader, Write};
use std::sync::Arc;
use std::time::Duration;

use bathys_hostd::launcher::{LaunchSpec, NativeLauncher, RuntimeLauncher, RuntimeProcess, SandboxLauncher};
use bathys_proto::layers::LayerFlags;
use bathys_proto::paths::Paths;
use bathys_proto::rpc::{codec, HostToRuntime, RuntimeToHost};
use bathys_proto::Manifest;
use serde_json::{json, Map};

const MAIN_JS: &str = r#"
globalThis.__bathys.onInvoke(async (m, p) => ({}));
"#;

fn package(root: &std::path::Path) -> (std::path::PathBuf, Manifest) {
    let dir = root.join("pkg");
    std::fs::create_dir_all(&dir).unwrap();
    let m = harness::manifest("io.example.hostd.launch", json!({}));
    std::fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
    std::fs::write(dir.join("main.js"), MAIN_JS).unwrap();
    (dir, Manifest::from_value(&m).unwrap())
}

/// Send `init`, wait for `ready`, send `shutdown`, expect a clean exit. Blocking: run it on a
/// blocking thread.
fn handshake(mut p: RuntimeProcess, manifest: Manifest, memory_mb: u32) {
    let mut init =
        HostToRuntime::init(manifest, "en", LayerFlags { l0: false, l1: true, l2: false, l3: false }, Map::new());
    if let HostToRuntime::Init(m) = &mut init {
        m.memory_limit_mb = Some(memory_mb);
    }
    p.stdin.write_all(&codec::encode_line(&init).unwrap()).unwrap();
    p.stdin.flush().unwrap();
    let mut out = BufReader::new(p.stdout);
    let mut ready = false;
    let mut line = String::new();
    while out.read_line(&mut line).unwrap() > 0 {
        let msg = bathys_proto::rpc::decode_runtime_line(line.as_bytes()).expect("protocol-clean line");
        line.clear();
        match msg {
            RuntimeToHost::Ready => {
                ready = true;
                break;
            }
            RuntimeToHost::Log { .. } => {}
            other => panic!("unexpected message before ready: {other:?}"),
        }
    }
    assert!(ready, "runtime said ready");
    p.stdin.write_all(&codec::encode_line(&HostToRuntime::Shutdown).unwrap()).unwrap();
    p.stdin.flush().unwrap();
    let status = p.child.wait().unwrap();
    assert!(status.success(), "clean exit after shutdown: {status:?} ({:?})", p.child.exit_kind(status));
}

#[tokio::test]
async fn native_runtime_handshake() {
    let d = tempfile::tempdir().unwrap();
    let paths = Paths::under(d.path());
    let (dir, m) = package(d.path());
    let l = NativeLauncher::new(harness::runtime_bin(), &paths).unwrap();
    let p = l.launch(&LaunchSpec::new(m.id.clone(), dir)).await.unwrap();
    assert!(p.isolation.is_none());
    tokio::time::timeout(Duration::from_secs(20), tokio::task::spawn_blocking(move || handshake(p, m, 64)))
        .await
        .expect("handshake in time")
        .unwrap();
}

#[tokio::test]
async fn sandboxed_runtime_handshake() {
    let d = tempfile::tempdir().unwrap();
    let (dir, m) = package(d.path());
    let files = harness::sandbox_files(&d.path().join("cache"));
    let opts = bathys_sandbox::SpawnOptions { scope: Arc::new(bathys_sandbox::NoScope), ..Default::default() };
    let l = SandboxLauncher::with_options(files, opts).unwrap();
    let p = match l.launch(&LaunchSpec::new(m.id.clone(), dir)).await {
        Ok(p) => p,
        // Fail closed is the right answer on a machine without bwrap or Landlock; say so.
        Err(bathys_hostd::launcher::LaunchError::Unavailable(why)) => {
            assert!(
                !harness::sandbox_required(),
                "no sandbox isolation here ({why}) and BATHYS_TEST_REQUIRE_SANDBOX=1"
            );
            eprintln!("SKIP: no sandbox isolation on this machine: {why}");
            return;
        }
        Err(e) => panic!("sandbox launch failed: {e}"),
    };
    let report = p.isolation.clone().expect("sandbox reports its isolation");
    assert!(report.seccomp, "{report:?}");
    tokio::time::timeout(Duration::from_secs(60), tokio::task::spawn_blocking(move || handshake(p, m, 64)))
        .await
        .expect("handshake in time")
        .unwrap();
}
