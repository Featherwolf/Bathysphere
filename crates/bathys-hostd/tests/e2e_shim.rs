// SPDX-License-Identifier: GPL-2.0-or-later
//! End to end over L2: a plugin built with the SDK (`tests/fixtures/e2e/steamapp`), installed
//! through the API into the real store and run in the real sandbox, asks `steam.apps.current`
//! while hostd's shim link is injected into a headless Chromium page that plays Steam's
//! `SharedJSContext` (`tests/fixtures/steam/shim-double.js`, the shim bundle's injection
//! contract). A trusted client turns `layers.l2` on; hostd checks the DevTools listener, injects
//! over CDP with a fresh binding and nonce, and the shim's `app.started` game-session
//! notification becomes both the plugin's manifest event and the answer to
//! `steam.apps.current` (`{appid, name}`, the name from Steam's files), which the L0 scan (an
//! empty `/proc`) could not have given. `app.stopped` clears it again. Skipped with a message
//! when Chromium is not installed (`BATHYS_TEST_CHROMIUM`), unless `BATHYS_TEST_REQUIRE_CHROMIUM=1`
//! (CI): then a missing Chromium fails the test.

mod cdp_support;
mod e2e_support;
mod harness;

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use bathys_hostd::steam::ListenerPolicy;
use bathys_hostd::types::ClientKind;
use bathys_proto::layers::LayerState;
use cdp_support::{chromium, double_pages, serve, wait_layer, Driver, STEAM_URL};
use e2e_support::{build_plugin, click, install, measure, ms, open_panel, text, Pushes};

const ID: &str = "io.github.featherwolf.e2e.steamapp";
const PUSH: Duration = Duration::from_secs(20);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steam_apps_current_is_answered_over_l2() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let out = tempfile::tempdir().unwrap();
    let plugin = build_plugin("steamapp", out.path());
    let shim = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/steam/shim-double.js");
    let cdp_port = chrome.port;
    let h = e2e_support::host(None)
        .configure(move |c| {
            c.steam.cdp_port = cdp_port;
            c.steam.shim_js = shim;
            // Chromium owns the DevTools listener here (on a device it must be steamwebhelper).
            c.steam.listener = ListenerPolicy { proc_root: "/proc".into(), process_names: vec!["chrome".into()] };
            c.steam.timing.cdp_poll = Duration::from_millis(200);
            c.steam.timing.hello_timeout = Duration::from_secs(5);
        })
        .start()
        .await;
    let ctx = h.ctx().clone();
    let mut home = h.connect(ClientKind::Home).await;
    let mut pushes = Pushes::new();
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    let req = install(&mut home, &plugin).await;
    assert_eq!(req["events"], json!(["app.started"]), "the consent prompt lists the starting event");
    // §3.3: serving steam.apps.current from L2 never changes the declared layers or the label.
    assert_eq!(req["robustness"], "outsideSteam");

    // Without L2 the running game comes from the L0 scan (an empty /proc here): none.
    let (inst, tree) = open_panel(&mut home, ID).await;
    assert_eq!(text(&tree, "current"), "current unknown");
    click(&mut home, ID, inst, &tree, "ask").await.unwrap();
    let tree = pushes.tree(&mut home, ID, PUSH, "the L0 answer", |t| text(t, "current") != "current unknown").await;
    assert_eq!(text(&tree, "current"), "current none");

    // A trusted client turns L2 on: hostd injects the shim into SharedJSContext over CDP.
    let t = Instant::now();
    home.request("settings.set", json!({"key": "layers.l2", "value": true})).await.unwrap();
    wait_layer(&ctx, false, &[LayerState::Ok]).await;
    let page = Driver::attach(chrome.port, STEAM_URL).await;
    let binding = page.until("window.__double && window.__double.state.binding", "the injection").await;
    page.until("window.__double.state.helloResult", "the hello answer").await;
    measure(&format!("l2_on_to_shim_hello_ms={:.0}", ms(t)));
    let b = binding.as_str().unwrap();
    assert!(b.len() == 33 && b.starts_with('b'), "a fresh random binding name: {b}");
    let health = home.request("health", json!({})).await.unwrap();
    assert_eq!(health["layers"]["l2"]["state"], "ok", "{}", health["layers"]);
    assert_eq!(health["cdp"]["bind"], "loopback");

    // The shim reports a game session: the plugin's manifest event and its steam.apps.current
    // answer both come over L2.
    let t = Instant::now();
    page.eval("window.__double.event('app.started', {appid: 620}), true").await;
    let tree = pushes.tree(&mut home, ID, PUSH, "the app.started event", |t| text(t, "started") == "started 620").await;
    measure(&format!("shim_event_to_plugin_tree_ms={:.0}", ms(t)));
    let t = Instant::now();
    click(&mut home, ID, inst, &tree, "ask").await.unwrap();
    let tree = pushes.tree(&mut home, ID, PUSH, "the L2 answer", |t| text(t, "current") != "current none").await;
    measure(&format!("steam_apps_current_over_l2_click_to_tree_ms={:.0}", ms(t)));
    assert_eq!(text(&tree, "current"), "current 620 Portal 2");
    page.eval("window.__double.event('app.stopped', {appid: 620}), true").await;
    for _ in 0..100 {
        if ctx.svc().steam.running_apps().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    click(&mut home, ID, inst, &tree, "ask").await.unwrap();
    let tree = pushes
        .tree(&mut home, ID, PUSH, "the answer after app.stopped", |t| text(t, "current") == "current none")
        .await;
    assert_eq!(text(&tree, "started"), "started 620");
    let dropped = ctx.svc().steam.health().await.cdp.dropped;
    assert_eq!(dropped, 0, "nothing the shim sent was dropped");

    // L2 off: the link closes and the layer reads off.
    home.request("settings.set", json!({"key": "layers.l2", "value": false})).await.unwrap();
    wait_layer(&ctx, false, &[LayerState::Off]).await;
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}
