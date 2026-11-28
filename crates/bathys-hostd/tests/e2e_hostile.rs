// SPDX-License-Identifier: GPL-2.0-or-later
//! End to end, a hostile plugin (`tests/fixtures/e2e/hostile`, raw runtime bridge, no SDK
//! checks) next to a well-behaved one, on a host with production components (see
//! `tests/e2e_support`). Everything it tries is refused by hostd itself: methods it holds no
//! permission for or that do not exist, hosts it never declared (and IP literals, plain HTTP,
//! other ports, subdomains), bad params, path escapes, trees over the §6.3 node, byte and depth
//! limits and with unknown node types (each drawn as the error card), and floods of broker calls
//! (token bucket), toasts (1/s), log lines (50/s, one "dropped" line) and tree pushes (10/s,
//! newest wins). Meanwhile the host keeps answering another client quickly, the hostile plugin is
//! not killed for any of it, and the other plugin keeps working.

mod e2e_support;
mod harness;

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use bathys_hostd::types::ClientKind;
use e2e_support::{
    build_plugin, click, error_card_message, install, is_error_card, measure, ms, open_panel, text, Pushes, TlsSite,
};
use harness::Client;

const HOSTILE: &str = "io.github.featherwolf.e2e.hostile";
const HELLO: &str = "io.github.featherwolf.e2e.hello";
const PUSH: Duration = Duration::from_secs(20);

/// The plugin's own report (`Value::Null` for a tree without one, such as a host card).
fn results(tree: &Value) -> Value {
    serde_json::from_str(&text(tree, "results")).unwrap_or(Value::Null)
}

async fn state_of(c: &mut Client, id: &str) -> String {
    let list = c.request("plugins.list", json!({})).await.unwrap();
    let e = list.as_array().unwrap().iter().find(|e| e["id"] == id).unwrap_or_else(|| panic!("{id} not in {list}"));
    e["state"].as_str().unwrap().to_owned()
}

/// Close and reopen the hostile panel (a fresh instance and a fresh delivered tree).
async fn reopen(c: &mut Client, inst: u64) -> (u64, Value) {
    c.request("surface.close", json!({"plugin": HOSTILE, "surface": "panel", "id": "main", "inst": inst}))
        .await
        .unwrap();
    open_panel(c, HOSTILE).await
}

/// Trigger `key` and return the error card hostd delivered instead of the plugin's tree.
async fn error_card_for(c: &mut Client, pushes: &mut Pushes, inst: u64, tree: &Value, key: &str) -> String {
    click(c, HOSTILE, inst, tree, key).await.unwrap();
    let card = pushes.tree(c, HOSTILE, PUSH, &format!("the error card for {key}"), is_error_card).await;
    assert_eq!(card["title"], "E2E Hostile", "drawn with the plugin's name");
    error_card_message(&card)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hostile_plugin_is_refused_and_the_host_stays_responsive() {
    let out = tempfile::tempdir().unwrap();
    let hostile = build_plugin("hostile", out.path());
    let hello = build_plugin("hello", out.path());
    let site = TlsSite::start(&["api.example.com"], "hello").await;
    let h = e2e_support::host(Some(site.egress(&["api.example.com"]))).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let mut pushes = Pushes::new();
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    install(&mut home, &hostile).await;
    install(&mut home, &hello).await;

    // Calls it may not make.
    let (inst, tree) = open_panel(&mut home, HOSTILE).await;
    click(&mut home, HOSTILE, inst, &tree, "probe").await.unwrap();
    let tree =
        pushes.tree(&mut home, HOSTILE, PUSH, "the probe results", |t| text(t, "results").contains("clipboard")).await;
    let r = results(&tree);
    let expect = json!({
        "undeclaredPermission": "EPERM",
        "unknownMethod": "EINVAL",
        "hardware": "EPERM",
        "steamCall": "EPERM",
        "files": "EPERM",
        "undeclaredHost": "EPERM",
        "subdomain": "EPERM",
        // Not a hostname at all (§3.2: no IP literals): refused as invalid params.
        "ipLiteral": "EINVAL",
        "plainHttp": "EINVAL",
        "otherPort": "EINVAL",
        "badParams": "EINVAL",
        "assetEscape": "EINVAL",
        "openUrl": "EPERM",
        "clipboard": "EPERM",
    });
    assert_eq!(r, expect, "every attempt refused with the §5.3 code");
    assert!(site.hits().is_empty(), "nothing reached the network: {:?}", site.hits());

    // Floods, while another client measures how fast the host answers.
    let mut watcher = h.connect(ClientKind::Cli).await;
    let flood_started = Instant::now();
    let flood = click(&mut home, HOSTILE, inst, &tree, "flood");
    let watch = async {
        let mut worst: f64 = 0.0;
        let mut n = 0;
        while flood_started.elapsed() < Duration::from_secs(3) {
            let t = Instant::now();
            watcher.request("health", json!({})).await.unwrap();
            watcher.request("plugins.list", json!({})).await.unwrap();
            worst = worst.max(ms(t));
            n += 1;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        (worst, n)
    };
    let (flood_result, (worst, n)) = tokio::join!(flood, watch);
    flood_result.unwrap();
    measure(&format!(
        "hostile_flood_handler_ms={:.0} other_client_worst_rtt_ms={worst:.1} over {n} rounds",
        ms(flood_started)
    ));
    assert!(worst < 1000.0, "the host answered another client within 1 s during the flood (worst {worst:.0} ms)");
    let tree = pushes.tree(&mut home, HOSTILE, PUSH, "the flood results", |t| results(t)["pushes"] == 300).await;
    let r = results(&tree);
    let (ok, rate) = (r["floodOk"].as_u64().unwrap(), r["floodRate"].as_u64().unwrap());
    measure(&format!(
        "hostile_flood_calls ok={ok} erate={rate} toasts_ok={} toasts_erate={}",
        r["toastOk"], r["toastRate"]
    ));
    assert_eq!(ok + rate, 1000, "every call answered, nothing else: {r}");
    let secs = ms(flood_started) / 1000.0;
    assert!(
        ok as f64 <= 200.0 + 50.0 * secs + 1.0,
        "at most the burst of 200 plus 50/s got through: {ok} in {secs:.1} s"
    );
    assert!(rate >= 600, "the token bucket refused the rest: {rate}");
    assert_eq!((r["toastOk"].as_u64(), r["toastRate"].as_u64()), (Some(1), Some(19)), "toasts 1/s");
    // One toast reached the renderer; the flood of trees was collapsed.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    while pushes.take(&mut home, Duration::from_millis(200), |_| false).await.is_some() {}
    let toasts: Vec<&Value> = pushes.kept.iter().filter(|p| p.ev == "toast").map(|p| &p.p).collect();
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert_eq!(toasts[0]["pluginName"], "E2E Hostile");
    let trees = pushes.kept.iter().filter(|p| p.ev == "surface.tree" && p.p["plugin"] == HOSTILE).count() + 1;
    measure(&format!("hostile_tree_pushes_sent=300 delivered={trees}"));
    assert!(trees <= 1 + 10 * (secs.ceil() as usize + 2), "tree pushes are rate-limited: {trees} delivered for 300");
    assert!(pushes.kept.iter().all(|p| p.p["id"] != "nope"), "a tree for a surface that is not open is dropped");
    pushes.kept.clear();
    // The log kept 50 lines a second and said how many it dropped.
    let logs = home.request("plugin.logs", json!({"id": HOSTILE, "lines": 2000})).await.unwrap();
    let lines: Vec<&str> = logs.as_array().unwrap().iter().filter_map(|l| l["msg"].as_str()).collect();
    let kept = lines.iter().filter(|l| l.starts_with("flood line")).count();
    measure(&format!("hostile_log_lines_sent=5000 kept={kept}"));
    assert!(kept <= 50 * (secs.ceil() as usize + 1), "log lines are rate-limited: {kept} kept");
    assert!(lines.iter().any(|l| l.contains("dropped")), "a dropped-lines note: {lines:?}");

    // Trees over the limits draw the error card; the plugin is not killed for them.
    let (inst, tree) = reopen(&mut home, inst).await;
    let m = error_card_for(&mut home, &mut pushes, inst, &tree, "nodes").await;
    assert!(m.contains("2000") || m.contains("2,000") || m.to_lowercase().contains("nodes"), "{m}");
    let (inst, tree) = reopen(&mut home, inst).await;
    let m = error_card_for(&mut home, &mut pushes, inst, &tree, "bytes").await;
    assert!(m.to_lowercase().contains("kib") || m.to_lowercase().contains("bytes") || m.contains("large"), "{m}");
    let (inst, tree) = reopen(&mut home, inst).await;
    let m = error_card_for(&mut home, &mut pushes, inst, &tree, "deep").await;
    assert!(m.to_lowercase().contains("depth") || m.to_lowercase().contains("deep"), "{m}");
    let (inst, tree) = reopen(&mut home, inst).await;
    let m = error_card_for(&mut home, &mut pushes, inst, &tree, "evil").await;
    assert!(m.contains("iframe"), "{m}");
    // A handler that is in no delivered tree of the instance is refused before the plugin sees it.
    let e = home
        .request(
            "ui.event",
            json!({"plugin": HOSTILE, "surface": "panel", "id": "main", "inst": inst, "handler": "h:999"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, bathys_hostd::types::ErrorCode::Einval, "{e:?}");
    let _ = tree;
    assert_eq!(state_of(&mut home, HOSTILE).await, "running", "refusals are not crashes");

    // The other plugin is unaffected.
    let (inst2, tree2) = open_panel(&mut home, HELLO).await;
    let t = Instant::now();
    click(&mut home, HELLO, inst2, &tree2, "click").await.unwrap();
    pushes.tree(&mut home, HELLO, PUSH, "the other plugin's click", |t| text(t, "clicks") == "clicks 1").await;
    measure(&format!("other_plugin_click_to_tree_ms_after_hostile={:.1}", ms(t)));
    let health = watcher.request("health", json!({})).await.unwrap();
    assert_eq!(health["safeMode"], false);
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}
