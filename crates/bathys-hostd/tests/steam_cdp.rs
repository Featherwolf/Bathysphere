// SPDX-License-Identifier: GPL-2.0-or-later
//! The shim link against a real headless Chromium (§4 "Shim", §7.1): a fake `SharedJSContext`
//! page served over TLS at `https://steamloopback.host` (Chromium maps the name to a local test
//! server and ignores its self-signed certificate), next to a decoy page with the same title on
//! another origin. hostd checks the listener's owner in `/proc`, probes that the DevTools
//! endpoint refuses foreign origins, injects with `Runtime` methods only (a per-injection binding
//! name and nonce), answers the shim's ops, routes `shim.event`s, counts bad payloads, follows
//! reloads with a fresh injection (removing the old binding), and trips the crash breaker:
//! `layers.l3` off after the second early reload, `layers.l2` off after the third, the plugin
//! whose `steam.call` was last sent suspended.
//!
//! The tests use `tests/fixtures/steam/shim-double.js` (the bundle's injection contract with an
//! in-page fake Steam), and, when `packages/shim` has been built (`dist/shim.js` and the test
//! page `.test-out/fake-page.js`), the real shim bundle against the shim package's fake Steam.
//! Skipped with a message when Chromium is not installed (`BATHYS_TEST_CHROMIUM` overrides
//! `/opt/pw-browsers/chromium`).

mod cdp_support;
mod harness;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bathys_hostd::events::Event;
use bathys_hostd::steam::ListenerPolicy;
use bathys_hostd::testing::call_ctx;
use bathys_hostd::types::{AppId, ErrorCode, Permission};
use bathys_proto::api::CdpBind;
use bathys_proto::callable::PluginCallable;
use bathys_proto::layers::LayerState;
use bathys_proto::rpc::HostEvent;
use cdp_support::{
    chromium, double_pages, next_event, open_tab, page_target, serve, wait_for, wait_layer, Driver, DECOY_URL,
    STEAM_URL,
};
use harness::{Harness, HarnessBuilder};
use serde_json::{json, Value};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/steam").join(name)
}

const CALLABLE: &str = r#"{"schema": "bathysphere.plugin-callable/1",
    "methods": {"Apps.GetPlaytime": {"reason": "Playtime next to plugin content.", "since": "1.1", "permission": "steam.apps.read"}},
    "stores": {}}"#;

async fn host(cdp_port: u16, shim: PathBuf) -> Harness {
    host_with(cdp_port, shim, |_| {}).await
}

async fn host_with(cdp_port: u16, shim: PathBuf, f: impl FnOnce(&mut bathys_hostd::config::HostConfig)) -> Harness {
    HarnessBuilder::new()
        .fake_steam()
        .configure(move |c| {
            c.steam.cdp_port = cdp_port;
            c.steam.shim_js = shim;
            c.steam.listener = ListenerPolicy { proc_root: "/proc".into(), process_names: vec!["chrome".into()] };
            c.steam.callable = Arc::new(PluginCallable::parse(CALLABLE).unwrap());
            c.steam.timing.cdp_poll = Duration::from_millis(200);
            c.steam.timing.hello_timeout = Duration::from_secs(5);
            f(c);
        })
        .start()
        .await
}

const PLUGIN: &str = "io.example.steam.cdp";

fn plugin_manifest() -> String {
    let base = harness::manifest(
        PLUGIN,
        json!({"permissions": ["steam.shim", "steam.apps.read", "steam.apps.launchOptions"]}),
    )
    .to_string();
    format!(r#"{},"launchOptions":{{"vars":[{{"name":"XESS","values":"^(0|1)$"}}]}}}}"#, &base[..base.len() - 1])
}

fn granted() -> Vec<Permission> {
    vec![Permission::SteamShim, Permission::SteamAppsRead, Permission::SteamAppsLaunchOptions]
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn injection_ops_reloads_and_the_crash_breaker() {
    // One site serves both origins: the decoy is the same page under another name.
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    open_tab(chrome.port, DECOY_URL).await;
    page_target(chrome.port, DECOY_URL).await;
    let h = host(chrome.port, fixture("shim-double.js")).await;
    let ctx = h.ctx().clone();
    let svc = ctx.svc().steam.clone();
    assert_eq!(ctx.layer_health().l2.state, LayerState::Off, "nothing before layers.l2");
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    wait_layer(&ctx, false, &[LayerState::Ok]).await;

    let page = Driver::attach(chrome.port, STEAM_URL).await;
    let decoy = Driver::attach(chrome.port, DECOY_URL).await;
    let b1 = page.until("window.__double && window.__double.state.binding", "the first injection").await;
    let b1 = b1.as_str().unwrap().to_owned();
    assert!(b1.len() == 33 && b1.starts_with('b') && b1[1..].chars().all(|c| c.is_ascii_hexdigit()), "binding {b1}");
    assert_eq!(page.eval(&format!("typeof window['{b1}']")).await, "function");
    let hello = page.until("window.__double.state.helloResult", "the hello result").await;
    assert!(hello["hostVersion"].is_string(), "{hello}");
    assert_eq!(decoy.eval("typeof window.__double").await, "undefined", "the decoy origin is never injected");

    let health = svc.health().await;
    assert_eq!(health.cdp.bind, CdpBind::Loopback);
    assert_eq!(health.cdp.origin_check, Some(true), "Chromium refuses a foreign Origin");
    assert_eq!(health.cdp.dropped, 0);

    // Broker methods through the shim.
    let call = call_ctx(&plugin_manifest(), &granted());
    let broker = ctx.svc().broker.clone();
    let r = broker
        .call(&call, "steam.apps.launchOptions.set", &json!({"appid": 620, "vars": {"XESS": "1"}}))
        .await
        .unwrap();
    let text = r["text"].as_str().unwrap().to_owned();
    assert!(text.contains("XESS=1"), "{text}");
    assert_eq!(page.eval("window.__double.state.launchOptions[620]").await, json!(text));
    let info = broker.call(&call, "steam.apps.launchOptions.get", &json!({"appid": 620})).await.unwrap();
    assert_eq!(info["text"], json!(text));
    assert_eq!(info["managed"]["vars"], json!({"XESS": "1"}));
    let v = broker.call(&call, "steam.call", &json!({"method": "Apps.GetPlaytime", "args": [620]})).await.unwrap();
    assert_eq!(v, json!(42));
    assert_eq!(page.eval("window.__double.state.calls").await, json!([{"method": "Apps.GetPlaytime", "args": [620]}]));
    let e = broker
        .call(&call, "steam.call", &json!({"method": "Apps.SetAppLaunchOptions", "args": [620, "x"]}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm, "not plugin-callable");

    // Shim events.
    let mut sub = ctx.subscribe("test");
    page.eval("window.__double.event('app.started', {appid: 620}), true").await;
    let a = next_event(&mut sub, "app.started", |e| match e {
        Event::Plugin(HostEvent::AppStarted { appid }) => Some(*appid),
        _ => None,
    })
    .await;
    assert_eq!(a, AppId(620));
    assert_eq!(svc.running_apps(), vec![AppId(620)]);
    page.eval("window.__double.event('steam.suspend', {}), true").await;
    let s = next_event(&mut sub, "steam suspend", |e| match e {
        Event::SteamSuspended { suspended } => Some(*suspended),
        _ => None,
    })
    .await;
    assert!(s);
    // An op answered with an error (not mounted): the response reaches the shim.
    let id = page.eval("window.__double.request('plugin.instructions', {plugin: 'io.example.steam.cdp'})").await;
    let resp = page.until(&format!("window.__double.state.responses[{id}]"), "the op response").await;
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["e"]["code"], "EPERM");

    // Bad payloads are dropped and counted.
    page.eval(&format!(
        "window['{b1}'](JSON.stringify({{nonce: '{}', op: 'shim.event', p: {{name: 'app.stopped', payload: {{appid: 620}}}}}})); \
         window['{b1}']('not json'); window['{b1}'](JSON.stringify({{nonce: 'x', op: 'hello', p: {{}}}})); true",
        "0".repeat(64)
    ))
    .await;
    let mut dropped = 0;
    for _ in 0..100 {
        dropped = svc.health().await.cdp.dropped;
        if dropped >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(dropped, 3, "wrong nonce, not JSON, bad nonce format");
    assert_eq!(svc.running_apps(), vec![AppId(620)], "a forged app.stopped did nothing");

    // Reload 1: a fresh injection with a new binding, the old one removed.
    page.eval_lossy("location.reload(), true").await;
    let b2 = page
        .until(
            &format!("window.__double && window.__double.state.binding !== '{b1}' && window.__double.state.binding"),
            "re-injection",
        )
        .await;
    let b2 = b2.as_str().unwrap().to_owned();
    assert_eq!(page.eval(&format!("typeof window['{b1}']")).await, "undefined", "the old binding was removed");
    assert_eq!(page.eval(&format!("typeof window['{b2}']")).await, "function");
    wait_layer(&ctx, false, &[LayerState::Ok]).await;
    assert!(ctx.settings().layers.l3, "one early reload trips nothing");
    assert!(svc.running_apps().is_empty() || svc.running_apps() == vec![AppId(620)]);

    // A call in this injection, then reload 2: layers.l3 off, the caller suspended.
    let v = broker.call(&call, "steam.call", &json!({"method": "Apps.GetPlaytime", "args": [620]})).await.unwrap();
    assert_eq!(v, json!(42));
    page.eval_lossy("location.reload(), true").await;
    let suspended = next_event(&mut sub, "the suspension", |e| match e {
        Event::ShimCallsSuspended { plugin } => Some(plugin.clone()),
        _ => None,
    })
    .await;
    assert_eq!(suspended.as_str(), PLUGIN);
    wait_for("layers.l3 off", || !ctx.settings().layers.l3).await;
    assert!(ctx.settings().layers.l2);
    page.until(&format!("window.__double && window.__double.state.binding !== '{b2}'"), "the third injection").await;
    wait_layer(&ctx, false, &[LayerState::Ok]).await;
    let e = broker.call(&call, "steam.call", &json!({"method": "Apps.GetPlaytime", "args": [620]})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm, "suspended plugins are refused");

    // Reload 3: layers.l2 off, no more injections.
    page.eval_lossy("location.reload(), true").await;
    wait_for("layers.l2 off", || !ctx.settings().layers.l2).await;
    wait_layer(&ctx, false, &[LayerState::Off]).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(page.eval("typeof window.__double").await, "undefined", "not injected again");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_real_shim_bundle() {
    let shim_pkg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/shim");
    let (bundle, fake_page) = (shim_pkg.join("dist/shim.js"), shim_pkg.join(".test-out/fake-page.js"));
    if !bundle.is_file() || !fake_page.is_file() {
        eprintln!("SKIP: packages/shim is not built (dist/shim.js, .test-out/fake-page.js)");
        return;
    }
    let page = r#"<!doctype html><html><head><title>SharedJSContext</title><meta charset="utf-8">
<script>globalThis.CLSTAMP="11272995";</script><script src="/fake-page.js"></script></head>
<body><div id="root">fake SharedJSContext</div><iframe id="main" src="/routes/main-window"></iframe></body></html>"#;
    let main =
        r#"<!doctype html><html><head><title>SP BPM</title><meta charset="utf-8"></head><body>main</body></html>"#;
    let mut m = HashMap::new();
    m.insert("/".to_owned(), ("text/html; charset=utf-8", page.as_bytes().to_vec()));
    m.insert("/routes/main-window".to_owned(), ("text/html; charset=utf-8", main.as_bytes().to_vec()));
    m.insert("/fake-page.js".to_owned(), ("text/javascript", std::fs::read(&fake_page).unwrap()));
    let site = serve(Arc::new(Mutex::new(m))).await;
    let Some(chrome) = chromium(site).await else { return };
    let h = host(chrome.port, bundle).await;
    let ctx = h.ctx().clone();
    let svc = ctx.svc().steam.clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    wait_layer(&ctx, false, &[LayerState::Ok, LayerState::Degraded]).await;
    let driver = Driver::attach(chrome.port, STEAM_URL).await;
    assert_eq!(driver.eval("typeof window.__fakeSteam").await, "object");

    // Launch options through the real shim and the fake SteamClient.
    let call = call_ctx(&plugin_manifest(), &granted());
    let broker = ctx.svc().broker.clone();
    let r = broker
        .call(&call, "steam.apps.launchOptions.set", &json!({"appid": 620, "vars": {"XESS": "0"}}))
        .await
        .unwrap();
    let text = r["text"].as_str().unwrap().to_owned();
    assert!(text.contains("XESS=0"), "{text}");
    assert_eq!(driver.eval("window.__fakeSteam.launchOptions(620)").await, json!(text));
    let info = broker.call(&call, "steam.apps.launchOptions.get", &json!({"appid": 620})).await.unwrap();
    assert_eq!(info["text"], json!(text));

    // Game lifetime notifications become app events.
    let mut sub = ctx.subscribe("test");
    driver.eval("window.__fakeSteam.lifetime(620, 1, true), true").await;
    let a = next_event(&mut sub, "app.started", |e| match e {
        Event::Plugin(HostEvent::AppStarted { appid }) => Some(*appid),
        _ => None,
    })
    .await;
    assert_eq!(a, AppId(620));
    driver.eval("window.__fakeSteam.lifetime(620, 1, false), true").await;
    let a = next_event(&mut sub, "app.stopped", |e| match e {
        Event::Plugin(HostEvent::AppStopped { appid }) => Some(*appid),
        _ => None,
    })
    .await;
    assert_eq!(a, AppId(620));
    let health = svc.health().await;
    assert_eq!(health.cdp.dropped, 0, "the real shim sends nothing hostd drops");
    h.shutdown().await;
}

/// The `l3.mounts` pushes the shim double received, newest last.
async fn mounts(page: &Driver) -> Vec<Value> {
    page.eval("window.__double.state.received.filter(m => m.ev === 'l3.mounts').map(m => m.p.points)")
        .await
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l3_pack_shim_l3_health_and_mounts() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let packs = tempfile::tempdir().unwrap();
    let symbols: serde_json::Map<String, Value> = bathys_hostd::steam::l3::REQUIRED_SYMBOLS
        .iter()
        .map(|s| ((*s).to_owned(), json!({"kind": "export", "names": ["x"]})))
        .collect();
    let pack = json!({"schema": "bathysphere.l3-datapack/1", "steamui": {"clstamp": "11272995", "bundler": "webpack"}, "symbols": symbols});
    std::fs::write(packs.path().join("11272995.json"), pack.to_string()).unwrap();
    let packs_dir = packs.path().to_owned();
    let h = host_with(chrome.port, fixture("shim-double.js"), move |c| {
        c.steam.l3_packs_dir = packs_dir;
        c.steam.shim_l3_js = fixture("shim-l3-double.js");
    })
    .await;
    let root = h.steam.as_ref().unwrap().root.clone();
    std::fs::create_dir_all(root.join("steamui")).unwrap();
    std::fs::write(root.join("steamui/changelist.txt"), "11272995\n").unwrap();
    let m = harness::manifest(
        "io.example.steam.l3",
        json!({"contributes": {"gamePageSections": [{"id": "notes", "title": "Notes"}], "quickAccessTabs": [{"id": "tab", "title": "Tab"}]}}),
    );
    let dir = h.write_plugin("l3", &m, "export default {};", &[]);
    h.install_dir(&dir).await;
    let ctx = h.ctx().clone();
    let svc = ctx.svc().steam.clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    wait_layer(&ctx, true, &[LayerState::Ok]).await;

    let page = Driver::attach(chrome.port, STEAM_URL).await;
    let boot = page.until("window.__l3 && window.__l3.boot", "shim-l3").await;
    assert_eq!(boot["clstamp"], "11272995");
    assert_eq!(boot["bundler"], "webpack");
    assert_eq!(boot["pack"]["schema"], "bathysphere.l3-datapack/1");
    assert_eq!(page.eval("window.__l3.loads").await, 1, "loaded once per injection");
    let health = svc.health().await;
    assert_eq!(health.l3.data_pack.as_deref(), Some("11272995"));
    assert_eq!(health.l3.points.len(), 5);
    let all = mounts(&page).await;
    let last = all.last().expect("an l3.mounts push").as_array().unwrap().clone();
    let mut points: Vec<(&str, &str)> =
        last.iter().map(|m| (m["point"].as_str().unwrap(), m["id"].as_str().unwrap())).collect();
    points.sort_unstable();
    assert_eq!(points, [("gamePage", "notes"), ("quickAccessTab", "tab")], "{last:?}");
    assert!(last.iter().all(|m| m["plugin"] == "io.example.steam.l3" && m["pluginName"] == "Test Plugin"));

    // The game-page self-test fails: that point pauses, L3 is degraded, the mounts shrink.
    page.eval("window.__l3.report('gamePage', false, 'slot not found'), true").await;
    wait_layer(&ctx, true, &[LayerState::Degraded]).await;
    let all = mounts(&page).await;
    let last = all.last().unwrap().as_array().unwrap().clone();
    let points: Vec<&str> = last.iter().map(|m| m["point"].as_str().unwrap()).collect();
    assert_eq!(points, ["quickAccessTab"]);
    // A surface on a paused or unmounted point is refused.
    let id = page.eval("window.__double.request('surface.open', {plugin: 'io.example.steam.l3', surface: 'gamePageSection', id: 'notes', ctx: {appid: 620}})").await;
    let resp = page.until(&format!("window.__double.state.responses[{id}]"), "the surface.open answer").await;
    assert_eq!(resp["e"]["code"], "EPERM", "{resp}");

    // The resolver fails: L3 is unavailable.
    page.eval("window.__l3.report('resolver', false), true").await;
    wait_layer(&ctx, true, &[LayerState::Unavailable]).await;
    // layers.l3 off: an empty l3.mounts.
    ctx.set_setting("layers.l3", &json!(false)).unwrap();
    wait_layer(&ctx, true, &[LayerState::Off]).await;
    for _ in 0..100 {
        if mounts(&page).await.last().is_some_and(|m| m.as_array().unwrap().is_empty()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(mounts(&page).await.last().unwrap().as_array().unwrap().is_empty(), "everything unmounted");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listener_of_another_program_is_never_used() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    // Only steamwebhelper may own the port: Chromium's listener is foreign.
    let h = host_with(chrome.port, fixture("shim-double.js"), |c| {
        c.steam.listener.process_names = vec!["steamwebhelper".into()];
    })
    .await;
    let ctx = h.ctx().clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    let svc = ctx.svc().steam.clone();
    for _ in 0..100 {
        if svc.health().await.cdp.bind == CdpBind::Foreign {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(svc.health().await.cdp.bind, CdpBind::Foreign);
    wait_layer(&ctx, false, &[LayerState::Unavailable]).await;
    let reason = ctx.layer_health().l2.reason.unwrap_or_default();
    assert!(reason.contains("another program"), "{reason}");
    let page = Driver::attach(chrome.port, STEAM_URL).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(page.eval("typeof window.__double").await, "undefined", "never injected");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}
