// SPDX-License-Identifier: GPL-2.0-or-later
//! End to end, one plugin's whole life on a host with production components (see
//! `tests/e2e_support`): the plugin is written against `@bathysphere/sdk`, bundled with esbuild
//! and packed as a `.bpk` by bathys-store; hostd runs it in the real sandbox (`runtime.wasm` in
//! `bathys-sandbox`) and installs it into the real installed-plugin store.
//!
//! Over the unix-socket WebSocket a trusted Home client: refuses a local install until
//! `developerMode` is on, starts it (`install.start {source: "file"}`), sees the consent request
//! (pushed and returned, with the `.bpk`'s SHA-256), has an answer inside the 1 s input delay
//! refused and accepts after it; opens the panel, clicks a button and receives the new tree;
//! uses storage (the counter survives sandbox restarts) and `net.fetch` to its declared host
//! (a local TLS server with a test CA: SNI, Host, User-Agent, no cookies); sees a toast push;
//! disables and enables the plugin; crashes it twice with a runaway loop and sees the 1 s and
//! then 5 s backoff before the panel comes back; and uninstalls it (data kept). Timings and the
//! sandbox's memory are recorded with `MEASURE` lines.

mod e2e_support;
mod harness;

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use bathys_hostd::types::ClientKind;
use e2e_support::{
    artifacts, build_plugin, handler, measure, ms, node, sandboxes, status_card_text, text, Pushes, TlsSite,
};
use harness::{assert_code, Client};

const ID: &str = "io.github.featherwolf.e2e.hello";
const PUSH: Duration = Duration::from_secs(20);

async fn state_of(c: &mut Client) -> (bool, String) {
    let list = c.request("plugins.list", json!({})).await.unwrap();
    let e = list.as_array().unwrap().iter().find(|e| e["id"] == ID).unwrap_or_else(|| panic!("{ID} not in {list}"));
    (e["enabled"].as_bool().unwrap(), e["state"].as_str().unwrap().to_owned())
}

async fn click(c: &mut Client, inst: u64, tree: &Value, key: &str) -> Result<Value, bathys_hostd::types::RpcError> {
    let h = handler(tree, key);
    c.request("ui.event", json!({"plugin": ID, "surface": "panel", "id": "main", "inst": inst, "handler": h})).await
}

async fn open(c: &mut Client) -> (u64, Value) {
    let r =
        c.request("surface.open", json!({"plugin": ID, "surface": "panel", "id": "main", "ctx": {}})).await.unwrap();
    (r["inst"].as_u64().unwrap(), r["tree"].clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn install_use_crash_and_uninstall_a_real_plugin() {
    let a = artifacts();
    let out = tempfile::tempdir().unwrap();
    let t = Instant::now();
    let plugin = build_plugin("hello", out.path());
    measure(&format!("plugin_build_ms={:.0} bpk_bytes={}", ms(t), std::fs::metadata(&plugin.bpk).unwrap().len()));
    let main_js = std::fs::read_to_string(plugin.dir.join("main.js")).unwrap();
    assert!(main_js.contains("definePlugin") || main_js.contains("__bathys"), "the SDK is bundled in");
    assert!(!main_js.contains("import "), "one module with no imports");

    let site = TlsSite::start(&["api.example.com"], "hello").await;
    let t = Instant::now();
    let h = e2e_support::host(Some(site.egress(&["api.example.com"]))).start().await;
    measure(&format!("host_start_inprocess_ms={:.0}", ms(t)));
    let mut home = h.connect(ClientKind::Home).await;
    let mut pushes = Pushes::new();
    let bpk = plugin.bpk.display().to_string();

    // A local package needs developer mode (§4).
    let e = assert_code(
        home.request("install.start", json!({"source": "file", "path": bpk})).await,
        bathys_hostd::types::ErrorCode::Eperm,
    );
    assert!(e.message.to_lowercase().contains("developer"), "{e:?}");
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();

    // install.start returns the consent request and pushes it to trusted clients.
    let t = Instant::now();
    let req = home.request("install.start", json!({"source": "file", "path": bpk})).await.unwrap();
    assert_eq!(req["plugin"]["id"], ID);
    assert_eq!(req["plugin"]["name"], "E2E Hello");
    assert_eq!(req["source"], "file");
    assert_eq!(req["sha256"], json!(plugin.sha256), "the prompt shows the package's SHA-256");
    assert_eq!(req["permissions"], json!(["storage", "network", "notifications"]));
    assert_eq!(
        req["network"],
        json!([{"host": "api.example.com", "reason": "Fetch a greeting for the end-to-end test"}])
    );
    assert_eq!(req["robustness"], "outsideSteam");
    let consent_id = req["consentId"].as_str().unwrap().to_owned();
    let pushed = pushes.take(&mut home, PUSH, |p| p.ev == "consent.request").await.expect("consent.request push");
    assert_eq!(pushed.p["consentId"], json!(consent_id));
    // Nothing is installed or granted before the answer.
    assert!(home.request("plugins.list", json!({})).await.unwrap().as_array().unwrap().is_empty());
    // An accept inside the 1 s input delay is refused; the request stays pending.
    assert_code(
        home.request("consent.answer", json!({"consentId": consent_id, "accept": true})).await,
        bathys_hostd::types::ErrorCode::Ebusy,
    );
    assert_eq!(home.request("consent.pending", json!({})).await.unwrap().as_array().unwrap().len(), 1);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    home.request("consent.answer", json!({"consentId": consent_id, "accept": true})).await.unwrap();
    measure(&format!("install_ms_including_1s_consent_delay={:.0}", ms(t)));
    assert_eq!(state_of(&mut home).await, (true, "stopped".to_owned()), "installed, enabled, not started yet");
    let current = h.paths.plugins_dir().join(ID).join("current");
    assert_eq!(std::fs::read_link(&current).unwrap(), std::path::Path::new("1.0.0"));
    assert!(h.paths.plugins_dir().join(ID).join("1.0.0/main.js").is_file(), "extracted by bathys-store");

    // Open the panel: the sandbox starts lazily.
    let t = Instant::now();
    let (inst, tree) = open(&mut home).await;
    measure(&format!("first_surface_open_ms={:.0} (sandbox start, init, activate, render)", ms(t)));
    assert_eq!(text(&tree, "clicks"), "clicks 0");
    assert_eq!(text(&tree, "starts"), "starts 1");
    assert_eq!(state_of(&mut home).await.1, "running");
    let (sb, bw) = sandboxes();
    assert_eq!(sb.len(), 1, "one sandbox process for the plugin: {sb:?}");
    measure(&format!(
        "sandbox_rss_kib={} sandbox_anon_kib={} bwrap_rss_kib={} (plugin idle after first render)",
        sb[0].rss_kib,
        sb[0].anon_kib,
        bw.iter().map(|p| p.rss_kib).sum::<u64>()
    ));
    let health = home.request("health", json!({})).await.unwrap();
    assert!(health["isolation"]["seccomp"].as_bool().unwrap(), "seccomp is on: {}", health["isolation"]);
    assert!(
        health["isolation"]["bwrap"].as_bool().unwrap() || health["isolation"]["landlock_abi"].is_number(),
        "bwrap or Landlock: {}",
        health["isolation"]
    );
    measure(&format!("isolation={}", health["isolation"]));

    // Click: the SDK handles the event, stores the counter and the new tree is pushed.
    let mut tree = tree;
    let mut latencies = Vec::new();
    for n in 1..=5 {
        let t = Instant::now();
        assert_eq!(click(&mut home, inst, &tree, "click").await.unwrap(), json!({}));
        let want = format!("clicks {n}");
        tree = pushes.tree(&mut home, ID, PUSH, &want, |t| text(t, "clicks") == want).await;
        latencies.push(ms(t));
    }
    latencies.sort_by(f64::total_cmp);
    measure(&format!("click_to_tree_ms median={:.1} max={:.1} (5 clicks)", latencies[2], latencies[4]));
    let storage = h.paths.plugin_data_dir(&ID.parse::<bathys_hostd::types::PluginId>().unwrap()).join("storage.json");
    let stored: Value = serde_json::from_slice(&std::fs::read(&storage).unwrap()).unwrap();
    assert_eq!(stored["clicks"], json!(5), "storage.json: {stored}");

    // net.fetch to the declared host, through hostd's egress to the local TLS server.
    click(&mut home, inst, &tree, "fetch").await.unwrap();
    tree = pushes.tree(&mut home, ID, PUSH, "the fetch result", |t| text(t, "fetched") != "fetched not yet").await;
    assert_eq!(text(&tree, "fetched"), "fetched 200 hello");
    let hits = site.hits();
    assert_eq!(hits.len(), 1, "{hits:?}");
    let s = &hits[0];
    assert_eq!(s.sni.as_deref(), Some("api.example.com"));
    assert_eq!((s.method.as_str(), s.target.as_str()), ("GET", "/greeting?from=e2e"));
    assert_eq!(s.header("host"), ["api.example.com"]);
    assert_eq!(s.header("x-e2e"), ["1"]);
    let ua = s.header("user-agent");
    assert!(ua.len() == 1 && ua[0].starts_with("Bathysphere/") && ua[0].ends_with(&format!("({ID})")), "{ua:?}");
    assert!(s.header("cookie").is_empty());

    // A toast push, drawn with the plugin's name.
    click(&mut home, inst, &tree, "toast").await.unwrap();
    let toast = pushes.take(&mut home, PUSH, |p| p.ev == "toast").await.expect("a toast push");
    assert_eq!(
        toast.p,
        json!({"plugin": ID, "pluginName": "E2E Hello", "title": "Hello from the sandbox", "body": "clicks 5", "durationMs": 4000})
    );

    // Disable: the sandbox stops, the panel shows the host's card, nothing opens.
    home.request("plugin.disable", json!({"id": ID})).await.unwrap();
    let card = pushes
        .tree(&mut home, ID, PUSH, "the turned-off card", |t| {
            status_card_text(t).is_some_and(|s| s.contains("turned off"))
        })
        .await;
    assert_eq!(card["title"], "E2E Hello");
    assert_eq!(state_of(&mut home).await, (false, "stopped".to_owned()));
    for _ in 0..50 {
        if sandboxes().0.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(sandboxes().0.is_empty(), "the sandbox process is gone");
    assert_code(
        home.request("surface.open", json!({"plugin": ID, "surface": "panel", "id": "main", "ctx": {}})).await,
        bathys_hostd::types::ErrorCode::Eperm,
    );

    // Enable: a new sandbox run reads the counter back from storage.
    home.request("plugin.enable", json!({"id": ID})).await.unwrap();
    let t = Instant::now();
    let (inst, tree) = open(&mut home).await;
    measure(&format!("surface_open_after_enable_ms={:.0} (warm module cache)", ms(t)));
    assert_eq!(text(&tree, "clicks"), "clicks 5");
    assert_eq!(text(&tree, "starts"), "starts 2");
    pushes.forget_trees();

    // Crash 1: a runaway loop; the sandbox traps it after 2 s, hostd restarts it after 1 s.
    let t = Instant::now();
    let _ = click(&mut home, inst, &tree, "spin").await;
    let card = pushes
        .tree(&mut home, ID, PUSH, "the crash card", |t| {
            status_card_text(t).is_some_and(|s| s.contains("stopped unexpectedly"))
        })
        .await;
    let crashed_at = Instant::now();
    measure(&format!("runaway_loop_to_crash_card_ms={:.0}", ms(t)));
    assert!(status_card_text(&card).unwrap().contains("restarts in 1 s"), "{card}");
    assert_eq!(state_of(&mut home).await.1, "crashed");
    let tree =
        pushes.tree(&mut home, ID, PUSH, "the panel after the restart", |t| text(t, "starts") == "starts 3").await;
    let back = crashed_at.elapsed();
    measure(&format!("crash1_card_to_panel_ms={:.0} (backoff 1 s)", back.as_secs_f64() * 1000.0));
    assert!(back >= Duration::from_millis(900), "restarted only after the 1 s backoff: {back:?}");
    assert_eq!(text(&tree, "clicks"), "clicks 5");
    assert_eq!(state_of(&mut home).await.1, "running");

    // Crash 2 within 10 minutes: the backoff is 5 s.
    let _ = click(&mut home, inst, &tree, "spin").await;
    let card = pushes
        .tree(&mut home, ID, PUSH, "the second crash card", |t| {
            status_card_text(t).is_some_and(|s| s.contains("restarts in 5 s"))
        })
        .await;
    let crashed_at = Instant::now();
    assert_eq!(card["title"], "E2E Hello");
    let tree = pushes
        .tree(&mut home, ID, PUSH, "the panel after the second restart", |t| text(t, "starts") == "starts 4")
        .await;
    let back = crashed_at.elapsed();
    measure(&format!("crash2_card_to_panel_ms={:.0} (backoff 5 s)", back.as_secs_f64() * 1000.0));
    assert!(back >= Duration::from_millis(4500), "restarted only after the 5 s backoff: {back:?}");
    assert!(node(&tree, "click").is_some());
    let logs = home.request("plugin.logs", json!({"id": ID, "lines": 200})).await.unwrap();
    let logs = logs.to_string();
    for secret in ["greeting?from=e2e", "Hello from the sandbox", "\"clicks\""] {
        assert!(!logs.contains(secret), "broker params never reach the plugin log ({secret}): {logs}");
    }

    // Uninstall: versions, grants and the media cache go; the plugin's data stays (no purge).
    home.request("plugin.uninstall", json!({"id": ID})).await.unwrap();
    assert!(home.request("plugins.list", json!({})).await.unwrap().as_array().unwrap().is_empty());
    assert!(!h.paths.plugins_dir().join(ID).exists(), "every installed version removed");
    assert!(storage.is_file(), "plugin data is kept without purge");
    let pid: bathys_hostd::types::PluginId = ID.parse().unwrap();
    assert!(h.ctx().state().read(|d| !d.file.granted.contains_key(&pid)), "grants removed");
    for _ in 0..50 {
        if sandboxes().0.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(sandboxes().0.is_empty(), "no sandbox left");
    let _ = a;
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}
