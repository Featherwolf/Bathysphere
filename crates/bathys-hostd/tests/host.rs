// SPDX-License-Identifier: GPL-2.0-or-later
//! Host-level integration tests of the architect-owned parts: start and shutdown, the unix
//! socket, hello and access classes, settings, `state.json`, safe mode, `runs.json`, and the
//! harness's own install helper. These hold whatever the module implementations do.

mod harness;

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::Duration;

use bathys_hostd::types::{ClientKind, ErrorCode};
use bathys_hostd::ShutdownReason;
use harness::{assert_code, manifest, Harness, HarnessBuilder};
use serde_json::json;

#[tokio::test]
async fn socket_is_private() {
    let h = Harness::start().await;
    let sock = h.paths.socket_path();
    assert_eq!(std::fs::metadata(&sock).unwrap().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(sock.parent().unwrap()).unwrap().mode() & 0o777, 0o700);
    h.shutdown().await;
    assert!(!sock.exists(), "socket removed at shutdown");
}

#[tokio::test]
async fn hello_rules() {
    let h = Harness::start().await;
    let mut c = h.connect_raw().await;
    assert_code(c.request("plugins.list", json!({})).await, ErrorCode::Eperm);
    assert_code(c.request("hello", json!({"client": "cli"})).await, ErrorCode::Einval);
    assert_code(c.request("hello", json!({"client": "cli", "version": "1", "extra": 1})).await, ErrorCode::Einval);
    c.hello(ClientKind::Home).await.unwrap();
    assert_code(c.request("hello", json!({"client": "cli", "version": "1"})).await, ErrorCode::Einval);
    assert_code(c.request("no.such.op", json!({})).await, ErrorCode::Einval);
    assert_code(c.request("plugins.list", json!([])).await, ErrorCode::Einval);
    // A web client on the unix socket is not trusted.
    let mut w = h.connect_raw().await;
    assert!(!w.hello(ClientKind::Web).await.unwrap().trusted);
    assert_code(w.request("consent.pending", json!({})).await, ErrorCode::Eperm);
    // homeAppid only from Home.
    let mut x = h.connect_raw().await;
    assert_code(x.request("hello", json!({"client": "cli", "version": "1", "homeAppid": 5})).await, ErrorCode::Einval);
    h.shutdown().await;
}

#[tokio::test]
async fn malformed_frames() {
    let h = Harness::start().await;
    let mut c = h.connect(ClientKind::Cli).await;
    // A readable id with a bad envelope gets EINVAL and the session goes on.
    c.send_text(r#"{"id":7,"op":"plugins.list","p":{},"x":1}"#).await;
    assert_code(c.response(7).await, ErrorCode::Einval);
    assert_eq!(c.request("plugins.list", json!({})).await.unwrap(), json!([]));
    // No id at all: the session ends.
    c.send_text("not json").await;
    assert!(c.closed_within(Duration::from_secs(5)).await);
    h.shutdown().await;
}

#[tokio::test]
async fn settings_need_a_trusted_client_and_persist() {
    let h = Harness::start().await;
    let mut cli = h.connect(ClientKind::Cli).await;
    let mut web = h.connect(ClientKind::Web).await;
    let s = cli.request("settings.get", json!({})).await.unwrap();
    assert_eq!(s["developerMode"], json!(false));
    assert!(s.get("rollout.installSeed").is_none(), "the seed never leaves hostd");
    assert_code(web.request("settings.set", json!({"key": "developerMode", "value": true})).await, ErrorCode::Eperm);
    web.request("settings.set", json!({"key": "autoUpdate", "value": false})).await.unwrap();
    cli.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    assert_code(cli.request("settings.set", json!({"key": "layers.l3", "value": true})).await, ErrorCode::Einval);
    let state: serde_json::Value = serde_json::from_slice(&std::fs::read(h.paths.state_file()).unwrap()).unwrap();
    assert_eq!(state["settings"]["developerMode"], json!(true));
    assert_eq!(state["settings"]["autoUpdate"], json!(false));
    assert_eq!(std::fs::metadata(h.paths.state_file()).unwrap().permissions().mode() & 0o777, 0o600);
    h.shutdown().await;
}

#[tokio::test]
async fn installed_plugin_is_listed_with_grants() {
    let h = Harness::start().await;
    let m = manifest(
        "io.example.hostd.listed",
        json!({"permissions": ["storage", "notifications"], "contributes": {"panels": [{"id": "main", "title": "Main"}]}}),
    );
    let dir = h.write_plugin("listed", &m, "export {}", &[]);
    let id = h.install_dir_with(&dir, Some(vec![bathys_hostd::types::Permission::Storage]), true).await;
    let mut c = h.connect(ClientKind::Home).await;
    let list = c.request("plugins.list", json!({})).await.unwrap();
    bathys_proto::api::normalize_result("plugins.list", &list).expect("plugins.list result matches the §8.2 shape");
    let e = &list[0];
    assert_eq!(e["id"], json!(id.as_str()));
    assert_eq!(e["enabled"], json!(true));
    assert_eq!(e["state"], json!("stopped"));
    assert_eq!(e["source"], json!("file"));
    assert_eq!(e["robustness"], json!("outsideSteam"));
    assert_eq!(e["permissions"], json!(["storage", "notifications"]));
    assert_eq!(e["granted"], json!(["storage"]));
    assert_eq!(e["surfaces"][0]["status"], json!("works"));
    // Plugin settings ops reach ctx; unknown plugins are ENOENT.
    assert_eq!(c.request("plugin.settings.get", json!({"id": id.as_str()})).await.unwrap(), json!({}));
    assert_code(c.request("plugin.settings.get", json!({"id": "io.example.hostd.none"})).await, ErrorCode::Enoent);
    h.shutdown().await;
}

#[tokio::test]
async fn health_has_the_spec_shape() {
    let h = HarnessBuilder::new().safe_mode().start().await;
    let mut c = h.connect(ClientKind::Cli).await;
    let v = c.request("health", json!({})).await.unwrap();
    bathys_proto::api::normalize_result("health", &v).expect("health result matches the §8.2 shape");
    assert_eq!(v["safeMode"], json!(true));
    assert_eq!(v["layers"]["l2"]["state"], json!("off"));
    h.shutdown().await;
}

#[tokio::test]
async fn safe_mode_is_sticky_until_cleared() {
    let h = HarnessBuilder::new().safe_mode().start().await;
    assert!(h.ctx().safe_mode().on());
    assert!(h.paths.safe_mode_file().exists());
    let (_, root) = h.stop().await;
    // A new host on the same home without --safe is still in safe mode.
    let h2 = HarnessBuilder::reuse(root).start().await;
    assert!(h2.ctx().safe_mode().on());
    bathys_hostd::runs::clear_safe_mode_file(&h2.paths.safe_mode_file()).unwrap();
    let (_, root) = h2.stop().await;
    // Cleared by a trusted client (here: directly): the next start is normal.
    let h3 = HarnessBuilder::reuse(root).start().await;
    assert!(!h3.ctx().safe_mode().on());
    h3.shutdown().await;
}

#[tokio::test]
async fn clean_exit_is_recorded_and_a_second_host_is_refused() {
    let h = Harness::start().await;
    let paths = h.paths.clone();
    // A second host on the same BATHYS_HOME must not take over the live socket.
    let second =
        HarnessBuilder::new().configure(|c| *c = bathys_hostd::HostConfig::fake(paths.clone())).try_start().await;
    assert!(second.is_err(), "a live socket refuses a second host");
    let (reason, _root) = h.stop().await;
    assert_eq!(reason, ShutdownReason::Requested);
    let runs: bathys_hostd::runs::Runs = serde_json::from_slice(&std::fs::read(paths.runs_file()).unwrap()).unwrap();
    // The refused second start is recorded too (it never got a clean exit); ours did.
    assert!(runs.runs.iter().any(|r| r.clean_exit.is_some()), "{runs:?}");
}

#[tokio::test]
async fn shutdown_requested_from_inside_is_seen_by_wait() {
    let h = Harness::start().await;
    h.ctx().request_shutdown(ShutdownReason::Restart);
    assert_eq!(h.shutdown().await, ShutdownReason::Restart);
}

#[tokio::test]
async fn catalog_provider_revocations_reach_hardware() {
    use bathys_hostd::hardware::HardwareBackends;
    use bathys_hostd::registry::fake_store::FakeStore;
    use bathys_hostd::registry::CatalogSnapshot;
    use bathys_proto::rpc::broker::ProviderState;
    use bathys_proto::store::ProviderRevocation;

    // §4 "Revocation": the cached catalog's `providers` apply at start, before hardware uses a
    // provider: the registry hands them to M5, which stops using that Hw1 provider version.
    let b = HarnessBuilder::new();
    let store = FakeStore::new(b.paths().clone());
    store.set_catalog(CatalogSnapshot {
        catalog: bathys_proto::store::Catalog { catalog_version: 1, plugins: vec![] },
        revocations: bathys_proto::store::Revocations {
            revoked: vec![],
            providers: vec![ProviderRevocation {
                name: "fake-hw".into(),
                versions: semver::VersionReq::parse("<2.0.0").unwrap(),
                reason: "reverts its fan limits".into(),
            }],
        },
        targets: vec![],
        fetched_at_ms: 0,
    });
    let s2 = store.clone();
    let h = b
        .configure(move |cfg| {
            cfg.registry.store = std::sync::Arc::new(s2);
            if let HardwareBackends::Fake { hw1, .. } = &mut cfg.hardware.backends {
                *hw1 = Some(bathys_system::hw1::FakeHw1::oxp3());
            }
        })
        .start()
        .await;
    let provider = h.ctx().svc().hardware.state().await.unwrap().provider.expect("the provider is seen");
    assert_eq!(provider.state, ProviderState::Revoked);
    let mut c = h.connect(ClientKind::Home).await;
    let st = c.request("hardware.state", json!({})).await.unwrap();
    assert_eq!(st["provider"]["state"], "revoked", "{st}");
    h.shutdown().await;
}
