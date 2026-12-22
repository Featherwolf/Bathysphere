// SPDX-License-Identifier: GPL-2.0-or-later
//! The shim link against a real headless Chromium (§4 "Shim", §7.1): a fake `SharedJSContext`
//! page served over TLS at `https://steamloopback.host` (Chromium maps the name to a local test
//! server and ignores its self-signed certificate), next to a decoy page with the same title on
//! another origin. hostd checks the listener's owner in `/proc`, probes that the DevTools
//! endpoint refuses foreign origins, injects with `Runtime` methods only (a per-injection binding
//! name and nonce), answers the shim's ops, routes `shim.event`s, counts bad payloads, follows
//! reloads with a fresh injection (removing the old binding) that registers live registrations again, and trips the
//! crash breaker: `layers.l3` off after the second early reload or Steam exit that counts (one of an injection into a
//! Steam at least 2 minutes old, or whose main process was not found), `layers.l2` off after the third, health naming
//! the breaker until the setting is turned on again, the plugin whose request was last sent (here its registration,
//! sent again) suspended and its registration ended.
//!
//! The tests use `tests/fixtures/steam/shim-double.js` (the bundle's injection contract with an
//! in-page fake Steam), the L3 doubles below ([`SHIM_L3_HOST_DOUBLE`]: the same contract plus the
//! handler's shim-l3 port; [`SHIM_L3_DOUBLE`]: shim-l3.js evaluating to its start function), and,
//! when `packages/shim` has been built (`dist/shim.js` and the test page
//! `.test-out/fake-page.js`), the real shim bundle against the shim package's fake Steam, with a
//! plugin in the native runtime whose registration (§7.2) goes through it, and, when `packages/shim-l3` and its tests
//! have been built (`dist/shim-l3.js`, `.test-out/fake-steam.js`), the real shim-l3 bundle on its tests' fake Steam,
//! drawing a Decky fork's element trees. Every wait is bounded
//! (each CDP step and each test), so a stuck Chromium fails the test instead of hanging the run.
//! Skipped with a message when Chromium is not installed (`BATHYS_TEST_CHROMIUM` overrides
//! `/opt/pw-browsers/chromium`).

mod cdp_support;
mod e2e_support;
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
    "methods": {"Apps.GetPlaytime": {"reason": "Playtime next to plugin content.", "since": "1.1", "permission": "steam.apps.read",
        "kind": "read", "plugins": ["SDH-PlayTime"]},
        "GameSessions.RegisterForAppLifetimeNotifications": {"reason": "Games starting and stopping.", "since": "1.2",
        "permission": "steam.apps.read", "kind": "register", "plugins": ["PowerTools"], "args": []}},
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

/// A double of packages/shim's shim.js with the handler's shim-l3 side (SPEC §7.1): the binding
/// name and nonce are literals hostd replaces once; the script evaluates to the handler
/// `{receive(m), l3port(), l3State(), stop()}`; `l3port()` hands out a port once per injection
/// that sends L3 ops through the binding, answers its requests as the shim's does (`v`, or a rejection with `e`) and
/// receives every push that is not for L2. Test
/// controls are on `window.__double` (the real shim has none).
const SHIM_L3_HOST_DOUBLE: &str = r#"(() => {
  const binding = "__BATHYS_SHIM_BINDING__";
  const nonce = "__BATHYS_SHIM_NONCE__";
  const page = window;
  const send = (op, p, id) => {
    const m = { nonce, op, p };
    if (id !== undefined) m.id = id;
    page[binding](JSON.stringify(m));
  };
  let nextId = 1;
  // `drawn`: the revision of the tree drawn last for each element-tree instance or modal (`<plugin>/<inst or id>`).
  const state = { binding, received: [], responses: {}, drawn: {}, opening: {}, stopped: false, given: false };
  const drew = (plugin, at, rev) => { if (rev !== undefined) state.drawn[plugin + "/" + at] = rev; };
  let onMessage = null;
  const pending = {};
  const port = {
    send(op, p) { if (state.stopped) return false; send(op, p, ++nextId); return true; },
    request(op, p) { const id = ++nextId; send(op, p, id); return new Promise((resolve, reject) => { pending[id] = { resolve, reject }; }); },
    onMessage(fn) { onMessage = fn; },
    onClose(fn) {},
    isClosed() { return state.stopped; },
  };
  const handler = Object.freeze({
    receive(text) {
      if (state.stopped) return;
      const m = JSON.parse(text);
      state.received.push(m);
      if (m.ev === undefined) {
        state.responses[m.id] = m;
        if (m.ok && state.opening[m.id] !== undefined) drew(state.opening[m.id], m.v.inst, m.v.rev);
        const w = pending[m.id];
        delete pending[m.id];
        if (w) m.ok ? w.resolve(m.v) : w.reject(m.e);
        return;
      }
      if (m.ev === "surface.tree") drew(m.p.plugin, m.p.inst ?? m.p.id, m.p.rev);
      if (m.ev === "modal.open") drew(m.p.plugin, m.p.modalId, m.p.rev);
      if (!["shim.call", "shim.store", "shim.internal"].includes(m.ev) && onMessage) onMessage(m);
    },
    l3port() { if (state.stopped || state.given) return null; state.given = true; return port; },
    l3State() { return state.stopped ? "stopped" : state.given ? "attached" : "none"; },
    stop() { state.stopped = true; },
  });
  page.__double = {
    state,
    // A `ui.event` names the tree drawn last for its instance unless it names one (`rev`, or `rev: undefined` for none).
    request: (op, p) => {
      const id = ++nextId;
      if (op === "surface.open") state.opening[id] = p.plugin;
      const drawn = state.drawn[p.plugin + "/" + (p.inst ?? p.id)];
      if (op === "ui.event" && !("rev" in p) && drawn !== undefined) p = { ...p, rev: drawn };
      send(op, p, id);
      return id;
    },
    event: (name, payload) => { send("shim.event", { name, payload }); return true; },
  };
  send("hello", { steamBuild: String(page.CLSTAMP ?? ""), bundler: "webpack", contract: { ok: true, missing: [], arity: [] } }, nextId);
  return handler;
})()"#;

/// A double of packages/shim-l3's bundle (SPEC §7.3): no placeholders; it evaluates to its start
/// function, which hostd calls on the shim's handler as `start(this.l3port(), boot)`. On start it
/// reports every point's self-test as passed; `window.__l3` lets the test report again. Busy
/// waits, set through `localStorage` before the load, stand in for a page too slow to answer:
/// `l3SlowEval` (ms, per evaluation, counted down by `l3SlowEvals`) and `l3SlowStart` (ms, once).
const SHIM_L3_DOUBLE: &str = r#"(() => {
  const page = window;
  const busy = (ms) => { const t = Date.now() + ms; while (Date.now() < t) {} };
  const ls = page.localStorage;
  ls.setItem("l3Evals", String(Number(ls.getItem("l3Evals") || 0) + 1));
  const slowEvals = Number(ls.getItem("l3SlowEvals") || 0);
  if (slowEvals > 0) { ls.setItem("l3SlowEvals", String(slowEvals - 1)); busy(Number(ls.getItem("l3SlowEval") || 0)); }
  return function start(port, boot) {
    if (port === null || typeof port !== "object") return "inert: no port";
    const slow = Number(ls.getItem("l3SlowStart") || 0);
    if (slow > 0) { ls.removeItem("l3SlowStart"); busy(slow); }
    const report = (point, ok, reason) => {
      const p = { point, ok };
      if (reason !== undefined) p.reason = reason;
      port.send("l3.health", p);
    };
    page.__l3 = { boot, report, loads: (page.__l3 ? page.__l3.loads : 0) + 1, port };
    for (const point of ["resolver", "gamePage", "quickAccessTab", "contextMenu", "media"]) report(point, true);
    return "bathysphere shim-l3 double: started";
  };
})()"#;

/// Bounded waits: one CDP step at most [`STEP`], one test at most [`TEST_TIME`].
const STEP: Duration = Duration::from_secs(30);
const TEST_TIME: Duration = Duration::from_secs(240);

async fn step<T>(what: &str, f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(STEP, f).await.unwrap_or_else(|_| panic!("step timed out after {STEP:?}: {what}"))
}

/// Write the L3 doubles into a fresh directory.
fn l3_doubles() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let (shim, l3) = (d.path().join("shim.js"), d.path().join("shim-l3.js"));
    std::fs::write(&shim, SHIM_L3_HOST_DOUBLE).unwrap();
    std::fs::write(&l3, SHIM_L3_DOUBLE).unwrap();
    (d, shim, l3)
}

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

/// Steam's main process (pid 77, started at boot) in the harness's `/proc`, `age` seconds after boot.
fn steam_aged(h: &Harness, age: u32) {
    let proc = h.root().join("proc");
    std::fs::create_dir_all(proc.join("77")).unwrap();
    std::fs::write(proc.join("77/stat"), "77 (steam) S 1 77 77 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 0 0 0\n").unwrap();
    std::fs::write(proc.join("uptime"), format!("{age}.00 0.00\n")).unwrap();
}

/// The health reason of a layer the crash breaker turned off.
const TRIPPED: &str = "turned off by the crash breaker";

fn reason(h: bathys_proto::api::LayerHealth) -> String {
    h.reason.unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn injection_ops_reloads_and_the_crash_breaker() {
    tokio::time::timeout(TEST_TIME, injection_ops_reloads_and_the_crash_breaker_body())
        .await
        .expect("the test finishes");
}

async fn injection_ops_reloads_and_the_crash_breaker_body() {
    // One site serves both origins: the decoy is the same page under another name.
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    open_tab(chrome.port, DECOY_URL).await;
    page_target(chrome.port, DECOY_URL).await;
    let h = host(chrome.port, fixture("shim-double.js")).await;
    steam_aged(&h, 30);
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
    ctx.state().update(|d| Ok(d.file.consented_api.insert(call.plugin.id.clone(), "1.2.0".into()))).unwrap();
    let lifetime = json!({"method": "GameSessions.RegisterForAppLifetimeNotifications"});
    let handle = broker.call(&call, "steam.call", &lifetime).await.unwrap()["handle"].clone();
    let registers = "window.__double.state.received.filter((m) => m.ev === 'shim.register').map((m) => m.p.handle)";
    assert_eq!(page.eval(registers).await, json!([handle]));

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

    // Three reloads, each a fresh injection with a new binding, the old one removed; before each, Steam changes to what
    // the next injection finds: 30 s old, then 1,000 s old (as after a suspend, which ages Steam's clock but not the
    // injection's), then no main process. The first two lose injections into a Steam 30 s old and count for nothing
    // (Steam reloads its UI by itself while it starts); the third counts, and one trips nothing.
    let mut b2 = b1;
    for next in [Some(30), Some(1000), None] {
        match next {
            Some(age) => steam_aged(&h, age),
            None => std::fs::remove_dir_all(h.root().join("proc/77")).unwrap(),
        }
        page.eval_lossy("location.reload(), true").await;
        let next = page
            .until(
                &format!(
                    "window.__double && window.__double.state.binding !== '{b2}' && window.__double.state.binding"
                ),
                "re-injection",
            )
            .await;
        let next = next.as_str().unwrap().to_owned();
        assert_eq!(page.eval(&format!("typeof window['{b2}']")).await, "undefined", "the old binding was removed");
        assert_eq!(page.eval(&format!("typeof window['{next}']")).await, "function");
        b2 = next;
        wait_layer(&ctx, false, &[LayerState::Ok]).await;
        assert!(ctx.settings().layers.l3, "only an injection into a Steam 2 minutes old counts; one trips nothing");
    }
    assert!(svc.running_apps().is_empty() || svc.running_apps() == vec![AppId(620)]);

    // The registration again in this injection (its plugin's only request here), then the second counted reload (its
    // injection found no Steam main process, which counts): layers.l3 off, its plugin suspended and the registration
    // ended.
    page.until(&format!("{registers}.length === 1"), "the registration sent again").await;
    steam_aged(&h, 1000);
    page.eval_lossy("location.reload(), true").await;
    let suspended = next_event(&mut sub, "the suspension", |e| match e {
        Event::ShimCallsSuspended { plugin } => Some(plugin.clone()),
        _ => None,
    })
    .await;
    assert_eq!(suspended.as_str(), PLUGIN);
    wait_for("layers.l3 off", || !ctx.settings().layers.l3).await;
    assert!(ctx.settings().layers.l2);
    page.until(&format!("window.__double && window.__double.state.binding !== '{b2}'"), "the next injection").await;
    wait_layer(&ctx, false, &[LayerState::Ok]).await;
    assert!(reason(ctx.layer_health().l3).starts_with(TRIPPED), "{:?}", ctx.layer_health().l3);
    let e = broker.call(&call, "steam.call", &json!({"method": "Apps.GetPlaytime", "args": [620]})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm, "suspended plugins are refused");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(page.eval(registers).await, json!([]), "not registered again");

    // The third counted reload: layers.l2 off, no more injections.
    page.eval_lossy("location.reload(), true").await;
    wait_for("layers.l2 off", || !ctx.settings().layers.l2).await;
    wait_layer(&ctx, false, &[LayerState::Off]).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(page.eval("typeof window.__double").await, "undefined", "not injected again");
    assert!(reason(ctx.layer_health().l2).starts_with(TRIPPED), "{:?}", ctx.layer_health().l2);
    assert!(reason(ctx.layer_health().l3).starts_with(TRIPPED), "{:?}", ctx.layer_health().l3);

    // Each setting turned on again ends its breaker reason.
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    assert!(!reason(ctx.layer_health().l2).starts_with(TRIPPED), "{:?}", ctx.layer_health().l2);
    assert!(reason(ctx.layer_health().l3).starts_with(TRIPPED), "{:?}", ctx.layer_health().l3);
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    assert!(!reason(ctx.layer_health().l3).starts_with(TRIPPED), "{:?}", ctx.layer_health().l3);
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn early_steam_exits_count_only_for_a_steam_2_minutes_old() {
    tokio::time::timeout(TEST_TIME, early_steam_exits_count_only_for_a_steam_2_minutes_old_body())
        .await
        .expect("the test finishes");
}

async fn early_steam_exits_count_only_for_a_steam_2_minutes_old_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    // hostd checks the listener in a `/proc` of links to the real one, whose `net` can be taken away: the DevTools
    // listener is gone, as when Steam exits, and comes back when it starts again.
    let mirror = tempfile::tempdir().unwrap();
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        let name = e.file_name();
        if name == "net" || name.to_str().is_some_and(|n| n.parse::<u32>().is_ok()) {
            std::os::unix::fs::symlink(e.path(), mirror.path().join(&name)).unwrap();
        }
    }
    let root = mirror.path().to_owned();
    let h = host_with(chrome.port, fixture("shim-double.js"), move |c| c.steam.listener.proc_root = root).await;
    steam_aged(&h, 30);
    let ctx = h.ctx().clone();
    let svc = ctx.svc().steam.clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    let page = Driver::attach(chrome.port, STEAM_URL).await;
    let mut b = page.until("window.__double && window.__double.state.binding", "the first injection").await;
    // Four exits; before each, Steam changes to what the next injection finds. The first two lose injections into a
    // Steam 30 s old (people quit Steam soon after starting it) and count for nothing; the next two count and trip L3.
    for (i, next) in [30, 1000, 1000, 1000].into_iter().enumerate() {
        steam_aged(&h, next);
        std::fs::rename(mirror.path().join("net"), mirror.path().join("net.off")).unwrap();
        step("Steam exits", async {
            while svc.health().await.cdp.bind != CdpBind::Closed {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        std::fs::rename(mirror.path().join("net.off"), mirror.path().join("net")).unwrap();
        let expr = format!("window.__double && window.__double.state.binding !== {b} && window.__double.state.binding");
        b = page.until(&expr, "the injection after Steam started again").await;
        assert_eq!(ctx.settings().layers.l3, i < 3, "after exit {}", i + 1);
    }
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_real_shim_bundle() {
    tokio::time::timeout(TEST_TIME, the_real_shim_bundle_body()).await.expect("the test finishes");
}

/// A plugin, run in the native runtime, that registers for app lifetime notifications on its command (§7.2) and logs
/// its handle and each callback.
const REGISTERING: &str = r#"
const b = globalThis.__bathys;
b.onInvoke(async (m, p) => {
  if (m === "steam.callback") b.log("info", "CALLBACK " + JSON.stringify(p));
  if (m === "command") {
    const r = await b.call("steam.call", { method: "GameSessions.RegisterForAppLifetimeNotifications" });
    b.log("info", "HANDLE " + r.handle);
  }
  return {};
});
"#;

/// The plugin's first log message that starts with `prefix`, without it (within 10 s).
async fn logged(h: &Harness, id: &bathys_hostd::types::PluginId, prefix: &str) -> String {
    let mut c = h.connect(bathys_hostd::types::ClientKind::Cli).await;
    for _ in 0..200 {
        let v = c.request("plugin.logs", json!({"id": id, "lines": 500})).await.unwrap();
        if let Some(m) = v.as_array().unwrap().iter().find_map(|e| e["msg"].as_str()?.strip_prefix(prefix)) {
            return m.to_owned();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the plugin did not log {prefix:?}");
}

async fn the_real_shim_bundle_body() {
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
    let h = host_with(chrome.port, bundle, |c| {
        let native = bathys_hostd::launcher::NativeLauncher::new(harness::runtime_bin(), &c.paths);
        c.supervisor.launcher = Arc::new(native.expect("native launcher"));
        c.steam.callable = bathys_hostd::steam::compiled_callable();
    })
    .await;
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

    // A plugin's registration (§7.2) shares the shim's own in Steam, and Steam's callback comes back to the plugin.
    let in_steam = driver.eval("window.__fakeSteam.registrations()").await;
    let extra = json!({"api": "^1.2", "permissions": ["steam.shim", "steam.apps.read"],
                       "contributes": {"commands": [{"id": "register", "title": "Register"}]}});
    let m = harness::manifest("io.example.steam.registering", extra);
    let id = h.install_dir(&h.write_plugin("registering", &m, REGISTERING, &[])).await;
    let mut home = h.connect(bathys_hostd::types::ClientKind::Home).await;
    home.request("command.run", json!({"plugin": id, "id": "register"})).await.unwrap();
    let handle: u64 = logged(&h, &id, "HANDLE ").await.parse().unwrap();
    assert_eq!(driver.eval("window.__fakeSteam.registrations()").await, in_steam, "one Steam registration");
    driver.eval("window.__fakeSteam.lifetime(620, 2, true), true").await;
    let got: Value = serde_json::from_str(&logged(&h, &id, "CALLBACK ").await).unwrap();
    let args = json!([{"unAppID": 620, "nInstanceID": 2, "bRunning": true}]);
    assert_eq!(
        got,
        json!({"method": "GameSessions.RegisterForAppLifetimeNotifications", "handle": handle, "args": args})
    );
    let health = svc.health().await;
    assert_eq!(health.cdp.dropped, 0, "the real shim sends nothing hostd drops");
    h.shutdown().await;
}

/// The `l3.mounts` pushes the shim double received, newest last.
async fn mounts(page: &Driver) -> Vec<Value> {
    step(
        "read l3.mounts",
        page.eval("window.__double.state.received.filter(m => m.ev === 'l3.mounts').map(m => m.p.points)"),
    )
    .await
    .as_array()
    .unwrap()
    .clone()
}

/// A host with the L3 doubles (or the given shim-l3 bundle), a webpack Steam build 11272995 and
/// one L3 plugin; `timing` adjusts the Steam timings.
async fn l3_host(
    chrome_port: u16,
    packs: PathBuf,
    dev: PathBuf,
    bundle: Option<PathBuf>,
    timing: impl FnOnce(&mut bathys_hostd::steam::SteamTiming),
) -> (Harness, tempfile::TempDir) {
    let (dir, shim, l3) = l3_doubles();
    let h = host_with(chrome_port, shim, move |c| {
        let native = bathys_hostd::launcher::NativeLauncher::new(harness::runtime_bin(), &c.paths);
        c.supervisor.launcher = Arc::new(native.expect("native launcher"));
        c.steam.l3_packs_dir = packs;
        c.steam.developer_l3_dir = dev;
        c.steam.shim_l3_js = bundle.unwrap_or(l3);
        timing(&mut c.steam.timing);
    })
    .await;
    let root = h.steam.as_ref().unwrap().root.clone();
    std::fs::create_dir_all(root.join("steamui")).unwrap();
    std::fs::write(root.join("steamui/changelist.txt"), "11272995\n").unwrap();
    let m = harness::manifest(
        "io.example.steam.l3",
        json!({"api": "^1.2", "permissions": ["steam.home"], "contributes": {"gamePageSections": [{"id": "notes", "title": "Notes"}],
            "quickAccessTabs": [{"id": "tab", "title": "Tab"}], "routes": [{"id": "page", "title": "Page", "path": "/page"}]}}),
    );
    let js = r#"globalThis.__bathys.onInvoke(async (m) => (m === "render" ? { type: "panel", children: [] } : {}));"#;
    let pdir = h.write_plugin("l3", &m, js, &[]);
    h.install_dir(&pdir).await;
    (h, dir)
}

fn anchors() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/shim-l3/anchors")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l3_pack_shim_l3_health_and_mounts() {
    tokio::time::timeout(TEST_TIME, l3_pack_shim_l3_health_and_mounts_body()).await.expect("the test finishes");
}

async fn l3_pack_shim_l3_health_and_mounts_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    // Shipped: only the Vite pack (it does not apply to this webpack build). Developer: the
    // webpack pack, which counts only once developerMode is on.
    let packs = tempfile::tempdir().unwrap();
    let dev = tempfile::tempdir().unwrap();
    std::fs::copy(anchors().join("vite.json"), packs.path().join("steamui-vite.json")).unwrap();
    std::fs::copy(anchors().join("webpack.json"), dev.path().join("steamui-webpack.json")).unwrap();
    let (h, _doubles) = l3_host(chrome.port, packs.path().to_owned(), dev.path().to_owned(), None, |_| {}).await;
    let ctx = h.ctx().clone();
    let svc = ctx.svc().steam.clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    // No pack applies yet: L3 is unavailable and names the bundler and the build.
    wait_layer(&ctx, true, &[LayerState::Unavailable]).await;
    for _ in 0..200 {
        if ctx.layer_health().l3.reason.as_deref() == Some("no anchor pack for webpack build 11272995") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(ctx.layer_health().l3.reason.as_deref(), Some("no anchor pack for webpack build 11272995"));
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    assert_eq!(
        step("eval", page.eval("typeof window.__l3")).await,
        "undefined",
        "shim-l3 is not loaded without a pack"
    );
    assert_eq!(step("health", svc.health()).await.l3.data_pack, None);

    // developerMode on: the developer pack applies, and shim-l3 is started through the shim's
    // handler with it (as a list of packs).
    ctx.set_setting("developerMode", &json!(true)).unwrap();
    wait_layer(&ctx, true, &[LayerState::Ok]).await;
    let boot = step("boot", page.until("window.__l3 && window.__l3.boot", "shim-l3")).await;
    assert_eq!(boot["clstamp"], "11272995");
    assert_eq!(boot["bundler"], "webpack");
    let list = boot["pack"].as_array().expect("boot.pack is a list of anchor packs");
    assert_eq!(list.len(), 1, "the Vite pack does not apply");
    assert_eq!(list[0]["schema"], "bathysphere.l3-anchors/1");
    assert_eq!(list[0]["id"], "steamui-webpack");
    assert_eq!(step("eval", page.eval("window.__l3.loads")).await, 1, "loaded once per injection");
    assert_eq!(step("eval", page.eval("Number(localStorage.getItem('l3Evals'))")).await, 1);
    assert_eq!(step("eval", page.eval("window.__double.state.given")).await, true, "the port went through the handler");
    let health = step("health", svc.health()).await;
    assert_eq!(health.l3.data_pack.as_deref(), Some(format!("steamui-webpack@{}", list[0]["version"]).as_str()));
    assert_eq!(health.l3.pack_source, Some(bathys_proto::api::PackSource::Developer));
    assert_eq!(health.l3.points.len(), 5);
    let all = mounts(&page).await;
    let last = all.last().expect("an l3.mounts push").as_array().unwrap().clone();
    let mut points: Vec<(&str, &str)> =
        last.iter().map(|m| (m["point"].as_str().unwrap(), m["id"].as_str().unwrap())).collect();
    points.sort_unstable();
    assert_eq!(points, [("gamePage", "notes"), ("quickAccessTab", "tab"), ("route", "page")], "{last:?}");
    assert!(last.iter().all(|m| m["plugin"] == "io.example.steam.l3" && m["pluginName"] == "Test Plugin"));

    // A home suggestion is one more mount of its plugin while it is set (§5.3 `steam.home`); the last one set wins.
    let home = call_ctx(
        &harness::manifest("io.example.steam.l3", json!({"api": "^1.2", "permissions": ["steam.home"]})).to_string(),
        &[Permission::SteamHome],
    );
    let broker = ctx.svc().broker.clone();
    let suggested = || async {
        let last = mounts(&page).await.last().unwrap().as_array().unwrap().clone();
        last.iter()
            .filter(|m| m["point"] == "homeSuggestion")
            .map(|m| (m["id"].clone(), m["title"].clone()))
            .collect::<Vec<_>>()
    };
    let until = |want: Vec<(Value, Value)>| async move {
        for _ in 0..200 {
            if suggested().await == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(suggested().await, want);
    };
    broker
        .call(&home, "steam.home.suggest", &json!({"appid": 620, "text": "Because you played Dota 2"}))
        .await
        .unwrap();
    until(vec![(json!("620"), json!("Because you played Dota 2"))]).await;
    let e = broker.call(&home, "steam.home.suggest", &json!({"appid": 999_999, "text": "x"})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Enoent, "not a game of this library: {e:?}");
    for text in ["", "  ", "a\nb", "a\u{202E}b", "a\u{2028}b", "a\u{061C}b"] {
        let e = broker.call(&home, "steam.home.suggest", &json!({"appid": 620, "text": text})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "{text:?}");
    }
    // Another plugin's clear leaves it; the plugin's own removes it.
    let other = call_ctx(
        &harness::manifest("io.example.other", json!({"api": "^1.2", "permissions": ["steam.home"]})).to_string(),
        &[Permission::SteamHome],
    );
    broker.call(&other, "steam.home.clear", &json!({})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(suggested().await, vec![(json!("620"), json!("Because you played Dota 2"))]);
    broker.call(&home, "steam.home.clear", &json!({})).await.unwrap();
    until(vec![]).await;

    // Used last in Steam with its route mounted, the plugin's page opens there (§5.6); with the route point paused,
    // in Home or the overlay, and none is open.
    let plugin = bathys_hostd::types::PluginId::new("io.example.steam.l3").unwrap();
    let id = step("request", page.eval("window.__double.request('surface.open', {plugin: 'io.example.steam.l3', surface: 'quickAccessTab', id: 'tab', ctx: {}})")).await;
    let resp = step("answer", page.until(&format!("window.__double.state.responses[{id}]"), "the tab")).await;
    assert_eq!(resp["ok"], true, "{resp}");
    let shim = ctx.clients().list().into_iter().find(|c| c.is_shim()).unwrap().conn;
    assert_eq!(ctx.svc().supervisor.route_targets(&plugin, "page").unwrap(), [shim]);
    step("report", page.eval("window.__l3.report('route', false, 'no switch'), true")).await;
    let mut targets = Ok(vec![]);
    for _ in 0..200 {
        targets = ctx.svc().supervisor.route_targets(&plugin, "page");
        if targets.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(targets.unwrap_err().code, ErrorCode::Ebusy);

    // The game-page self-test fails: that point pauses, L3 is degraded, the mounts shrink.
    step("report", page.eval("window.__l3.report('gamePage', false, 'slot not found'), true")).await;
    wait_layer(&ctx, true, &[LayerState::Degraded]).await;
    let points = || async {
        let last = mounts(&page).await.last().unwrap().as_array().unwrap().clone();
        last.iter().map(|m| m["point"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    for _ in 0..200 {
        if points().await == ["quickAccessTab"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(points().await, ["quickAccessTab"]);
    // plugins.list: the surfaces on failed points are paused, the Quick Access tab still works.
    let entry = bathys_hostd::api::ops::plugins_list(&ctx).into_iter().find(|e| e.id == plugin).unwrap();
    let status: Vec<_> = entry.surfaces.iter().map(|s| (s.id.as_str(), s.status.label())).collect();
    assert_eq!(
        status,
        [("notes", "Paused on this Steam build"), ("tab", "Works"), ("page", "Paused on this Steam build")]
    );
    // A surface on a paused or unmounted point is refused.
    let id = step("request", page.eval("window.__double.request('surface.open', {plugin: 'io.example.steam.l3', surface: 'gamePageSection', id: 'notes', ctx: {appid: 620}})")).await;
    let resp =
        step("answer", page.until(&format!("window.__double.state.responses[{id}]"), "the surface.open answer")).await;
    assert_eq!(resp["e"]["code"], "EPERM", "{resp}");

    // The resolver fails: L3 is unavailable.
    step("report", page.eval("window.__l3.report('resolver', false), true")).await;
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
    // L2 off: hostd stops the shim through its handler before it lets the injection go.
    ctx.set_setting("layers.l2", &json!(false)).unwrap();
    wait_layer(&ctx, false, &[LayerState::Off]).await;
    assert_eq!(step("stopped", page.until("window.__double.state.stopped", "the shim stopped")).await, true);
    assert_eq!(step("eval", page.eval("window.__l3.port.isClosed()")).await, true, "shim-l3's port closed with it");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

const LOOK: &str = "io.example.steam.look";

/// The element look plugin (§6.8, §6.9): its trees in Steam are element trees while shim-l3's `elements` point is
/// healthy. Its Quick Access tab sets its document stylesheets; a game-page section and a route page each pass the
/// checks alone, and together close a cycle in Steam's main window. A press asks for a popover and focus, a pointer
/// entering for a popover; `layout` and the answers show in its next tree.
const LOOK_JS: &str = r##"const b = globalThis.__bathys;
let laid = "", refs = [];
const icon = (from, to) => [{ key: "s", tag: "svg", children: [
  { key: "f", tag: "g", props: { id: from }, children: [{ key: "u", tag: "use", props: { href: "#" + to } }] },
  { key: "t", tag: "g", props: { id: to } }] }];
const tab = () => ({ type: "elements", children: [
  { key: "st", tag: "style", children: [{ key: "css", text: ".card { color: red }" }] },
  { key: "card", tag: "div", ref: true, props: { class: "card", id: "c", onClick: "h:1", onMouseEnter: "h:2" },
    children: [{ key: "t", text: "laid " + laid + " refs " + refs.join(",") }] },
  { key: "v", tag: "video", props: { src: "https://video.akamai.steamstatic.com/a.webm" } }] });
const ref = async (p, op) => {
  try { await b.call("ui.ref", { surface: p.surface, id: p.id, inst: p.inst, key: "card", op }); refs.push(op); }
  catch (e) { refs.push(e.code); }
};
b.onInvoke(async (m, p) => {
  if (m === "render") {
    if (p.format !== "elements") return { type: "panel", children: [{ type: "text", text: "a §6 tree" }] };
    if (p.surface === "gamePageSection") return { type: "elements", children: icon("x", "y") };
    if (p.surface === "route") return { type: "elements", children: icon("y", "x") };
    await b.call("ui.styles", { sheets: ["p { color: blue }"] });
    return tab();
  }
  if (m === "layout") laid = String(p.view.w);
  if (m === "ui.event" && p.handler === "h:1") { await ref(p, "showPopover"); await ref(p, "focus"); }
  if (m === "ui.event" && p.handler === "h:2") await ref(p, "showPopover");
  if (m === "layout" || m === "ui.event") b.pushTree(p.surface, p.id, tab(), p.inst);
  return {};
});"##;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_element_look_plugin_is_checked_counted_and_sent() {
    tokio::time::timeout(TEST_TIME, an_element_look_plugin_is_checked_counted_and_sent_body())
        .await
        .expect("the test finishes");
}

async fn an_element_look_plugin_is_checked_counted_and_sent_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let packs = tempfile::tempdir().unwrap();
    std::fs::copy(anchors().join("webpack.json"), packs.path().join("steamui-webpack.json")).unwrap();
    let (h, _doubles) = l3_host(chrome.port, packs.path().to_owned(), packs.path().join("dev"), None, |_| {}).await;
    let m = harness::manifest(
        LOOK,
        json!({"api": "^1.2", "look": "elements", "contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}],
            "gamePageSections": [{"id": "notes", "title": "Notes"}], "routes": [{"id": "page", "title": "Page", "path": "/look"}]}}),
    );
    h.install_dir(&h.write_plugin("look", &m, LOOK_JS, &[])).await;
    let ctx = h.ctx().clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    wait_layer(&ctx, true, &[LayerState::Ok]).await;
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    step("mounts", page.until(&format!("window.__double.state.received.some(m => m.ev === 'l3.mounts' && m.p.points.some(p => p.plugin === '{LOOK}'))"), "the plugin's mounts")).await;
    let request = |op: &'static str, p: String| {
        let page = &page;
        async move {
            let id = step("request", page.eval(&format!("window.__double.request('{op}', {p})"))).await;
            step("answer", page.until(&format!("window.__double.state.responses[{id}]"), op)).await
        }
    };
    let open = |surface: &'static str, id: &'static str, ctx: &'static str| {
        request("surface.open", format!("{{plugin: '{LOOK}', surface: '{surface}', id: '{id}', ctx: {ctx}}}"))
    };
    let pushed = |what: &'static str, filter: String| {
        let page = &page;
        async move {
            let expr = format!("(() => {{ const m = window.__double.state.received.filter(m => {filter}); return m.length ? m[m.length - 1].p : null; }})()");
            step(what, page.until(&expr, what)).await
        }
    };

    // Until the `elements` point reports healthy, the plugin draws §6 trees in Steam (§5.2).
    let r = open("quickAccessTab", "tab", "{}").await;
    assert_eq!(r["v"]["tree"]["type"], "panel", "{r}");
    let inst = r["v"]["inst"].clone();
    request("surface.close", format!("{{plugin: '{LOOK}', surface: 'quickAccessTab', id: 'tab', inst: {inst}}}")).await;
    step("report", page.eval("window.__l3.report('elements', true), true")).await;
    for _ in 0..200 {
        if ctx.svc().steam.elements_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ctx.svc().steam.elements_ok());
    let health = step("health", ctx.svc().steam.health()).await;
    assert!(
        health.l3.points.iter().any(|p| p.point == bathys_proto::api::L3Point::Elements && p.ok),
        "{:?}",
        health.l3.points
    );

    // Then its Quick Access tab is an element tree, checked: ids prefixed, the style element scoped, the video muted.
    let r = open("quickAccessTab", "tab", "{}").await;
    let (inst, tree) = (r["v"]["inst"].clone(), r["v"]["tree"].clone());
    assert_eq!(tree["type"], "elements", "{r}");
    let prefix = bathys_proto::ui::elements::id_prefix(LOOK);
    assert_eq!(tree["children"][1]["props"]["id"], format!("{prefix}c"));
    assert_eq!(tree["children"][1]["ref"], true);
    assert!(tree["children"][0]["children"][0]["text"].as_str().unwrap().starts_with("@scope"), "{tree}");
    assert_eq!(tree["children"][2]["props"]["muted"], true);
    // Its document stylesheets reach shim-l3 checked (§6.9 rule 5).
    let styles = pushed("styles", format!("m.ev === 'styles' && m.p.plugin === '{LOOK}'")).await;
    let sheet = styles["sheets"][0].as_str().unwrap();
    assert!(sheet.starts_with("@scope") && sheet.contains("blue"), "{sheet}");

    // shim-l3's layout reaches the plugin as `layout`.
    let layout = format!(
        "{{plugin: '{LOOK}', surface: 'quickAccessTab', id: 'tab', inst: {inst}, view: {{w: 1280, h: 800}}, boxes: {{card: [0, 0, 600, 40, 0, 0, 600, 40]}}, layer: null}}"
    );
    assert_eq!(request("ui.layout", layout).await["ok"], true);
    let laid =
        format!("m.ev === 'surface.tree' && m.p.inst === {inst} && JSON.stringify(m.p.tree).includes('laid 1280')");
    pushed("the tree after layout", laid).await;

    // A pointer entering is no user activation: no popover. A press is: a popover, and then a focus without one,
    // which goes to shim-l3 marked for its focus rule.
    let event = |h: &str, value: &str| {
        format!(
            "{{plugin: '{LOOK}', surface: 'quickAccessTab', id: 'tab', inst: {inst}, handler: '{h}', value: {value}}}"
        )
    };
    assert_eq!(request("ui.event", event("h:2", "{type: 'mouseenter'}")).await["ok"], true);
    assert_eq!(request("ui.event", event("h:1", "{type: 'click', button: 0}")).await["ok"], true);
    let refs = format!("m.ev === 'surface.tree' && m.p.inst === {inst} && JSON.stringify(m.p.tree).includes('refs EPERM,showPopover,focus')");
    pushed("the answers", refs).await;
    let popover = pushed("ref", "m.ev === 'ref' && m.p.op === 'showPopover'".into()).await;
    assert_eq!(
        popover,
        json!({"plugin": LOOK, "surface": "quickAccessTab", "id": "tab", "inst": inst, "key": "card", "op": "showPopover"})
    );
    let focus = pushed("ref", "m.ev === 'ref' && m.p.op === 'focus'".into()).await;
    assert_eq!(focus["noActivation"], true);
    assert_eq!(step("refs", page.eval("window.__double.state.received.filter(m => m.ev === 'ref').length")).await, 2);

    // A game-page section and a route page pass alone; in Steam's main window together they close a cycle, so the
    // second draws its error card (§6.8 rule 3).
    let section = open("gamePageSection", "notes", "{appid: 620}").await;
    assert_eq!(section["v"]["tree"]["type"], "elements", "{section}");
    let route = open("route", "page", "{}").await;
    assert_eq!(route["v"]["tree"]["type"], "panel", "{route}");
    assert!(route["v"]["tree"].to_string().contains("cycle"), "{route}");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

const LOOK_FORK: &str = "io.github.featherwolf.e2e.look";

/// A Decky fork with the element look (`tests/fixtures/e2e/decky_look`), built with `bathys-plugin build --decky` and run
/// in the native runtime with the stand-ins (§5.6, §6.8, §6.9), drawn by the real shim-l3 bundle on its tests' fake Steam
/// (`packages/shim-l3/.test-out/fake-steam.js`: a webpack registry with React and Steam's components) with the shipped
/// webpack pack and its `elements` point: its Quick Access tab is an element tree
/// hostd accepts, with Decky's components by name, its `style` element scoped, a class token and a ref; its document
/// stylesheets (an imported CSS file with its `@import`, and one it adds to `document.head`) style its mount; shim-l3's
/// layout reaches its ref's record; of one function on a press prop and a focus prop, only the press (A) opens the host
/// layer (`ref`), as each prop has its own handler id; and a Focusable's `onFocus` (EnhancedGV's review cards light up
/// with it) reaches the plugin. Skipped when shim-l3 and its tests are not built.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_decky_fork_with_the_element_look_draws_through_the_stand_ins() {
    tokio::time::timeout(TEST_TIME, a_decky_fork_with_the_element_look_draws_through_the_stand_ins_body())
        .await
        .expect("the test finishes");
}

async fn a_decky_fork_with_the_element_look_draws_through_the_stand_ins_body() {
    let l3_pkg = anchors().join("..");
    let (bundle, fake) = (l3_pkg.join("dist/shim-l3.js"), l3_pkg.join(".test-out/fake-steam.js"));
    if !bundle.is_file() || !fake.is_file() {
        eprintln!("SKIP: packages/shim-l3 is not built (dist/shim-l3.js, .test-out/fake-steam.js)");
        return;
    }
    let page = r#"<!doctype html><html><head><title>SharedJSContext</title><meta charset="utf-8">
<script>var CLSTAMP = "11272995";</script></head><body><div id="root"></div><script src="/fake-steam.js"></script></body></html>"#;
    let mut m = HashMap::new();
    m.insert("/".to_owned(), ("text/html; charset=utf-8", page.as_bytes().to_vec()));
    m.insert("/fake-steam.js".to_owned(), ("text/javascript", std::fs::read(&fake).unwrap()));
    let site = serve(Arc::new(Mutex::new(m))).await;
    let Some(chrome) = chromium(site).await else { return };
    // The shipped webpack pack, with its `elements` point.
    let packs = tempfile::tempdir().unwrap();
    std::fs::copy(anchors().join("webpack.json"), packs.path().join("steamui-webpack.json")).unwrap();
    let (h, _doubles) =
        l3_host(chrome.port, packs.path().to_owned(), packs.path().join("dev"), Some(bundle), |_| {}).await;
    let out = tempfile::tempdir().unwrap();
    let fork = e2e_support::build_fork("decky_look", out.path());
    let manifest: Value = serde_json::from_slice(&std::fs::read(fork.dir.join("manifest.json")).unwrap()).unwrap();
    let js = std::fs::read_to_string(fork.dir.join("main.js")).unwrap();
    h.install_dir(&h.write_plugin("look", &manifest, &js, &[])).await;
    let ctx = h.ctx().clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    for _ in 0..200 {
        if ctx.svc().steam.elements_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ctx.svc().steam.elements_ok(), "shim-l3's elements point is healthy with the test pack");

    // Steam's Quick Access menu, the Bathysphere tab, and A on the plugin's entry.
    step("qam", page.until("(window.__fake.qam(true), window.__fake.qam(true, 'bathysphere-l3'), !!document.querySelector('.bathysphere-l3-qam-list'))", "the list")).await;
    let entry = format!("bathysphere:bathysphere-l3:{LOOK_FORK}:main");
    step("entry", page.eval(&format!("window.__fake.focusLabel('{entry}'), window.__fake.press('A'), true"))).await;
    let mount = format!("document.querySelector('[data-bs-plugin=\"{LOOK_FORK}\"]')");
    // every mount of the plugin's: its panel, and the host layer the press opens, which draws the ref's node in its own
    let all = format!(
        "[...document.querySelectorAll('[data-bs-plugin=\"{LOOK_FORK}\"]')].map((e) => e.textContent).join(' ')"
    );
    let text = |t: &str| format!("({all}).includes('{t}')");
    step("panel", page.until(&text("width"), "the panel's element tree")).await;

    // hostd's tree: Decky's components by name, the style element scoped, a class token, a handler id for each prop.
    let tree = step("tree", page.eval("Object.values(window.__double.state.responses).find(r => r.ok && r.v && r.v.tree && r.v.tree.type === 'elements').v.tree")).await;
    let section = &tree["children"][0];
    assert_eq!((&section["tag"], &section["props"]["title"]), (&json!("PanelSection"), &json!("Look")), "{tree}");
    let style = section["children"][0]["children"][0]["text"].as_str().unwrap();
    assert!(style.starts_with("@scope") && style.contains("margin"), "{style}");
    let focusable = &section["children"][1];
    assert_eq!(focusable["props"]["className"], "bs-staticClasses-Title");
    assert_ne!(focusable["props"]["onOKButton"], focusable["props"]["onGamepadFocus"], "a handler id for each prop");
    assert!(focusable["props"]["onFocus"].is_string(), "a Focusable's onFocus is delivered");
    let div = &focusable["children"][0];
    assert_eq!((&div["ref"], &div["props"]["style"]["margin-top"]), (&json!(true), &json!("4px")), "{div}");

    // Its imported CSS file (with its @import) and the stylesheet it adds to document.head, checked, style its mount,
    // and its inline style and Decky's PanelSection title are drawn; the mount confines it.
    let styles = shim_got(
        &page,
        "styles",
        0,
        &format!("m.ev === 'styles' && m.p.plugin === '{LOOK_FORK}' && m.p.sheets.length === 2"),
    )
    .await;
    assert!(styles["sheets"].as_array().unwrap().iter().all(|s| s.as_str().unwrap().starts_with("@scope")), "{styles}");
    let look = format!("{mount}.querySelector('.look')");
    step("css", page.until(&format!("getComputedStyle({look}).color === 'rgb(255, 0, 0)'"), "the plugin's CSS")).await;
    let drawn = step("drawn", page.eval(&format!("[getComputedStyle({look}).marginTop, {mount}.textContent.includes('Look'), {mount}.parentElement.style.getPropertyValue('contain'), {mount}.parentElement.style.getPropertyPriority('contain')]"))).await;
    assert_eq!(drawn, json!(["4px", true, "layout paint", "important"]));

    // shim-l3's layout reaches the ref's record: the box its getBoundingClientRect reads.
    step("width", page.until(&format!("/width [1-9]/.test({mount}.textContent)"), "the ref's width")).await;

    // Steam's focus moves into the panel, onto the Focusable: no user activation (EPERM), and its DOM focus reaches
    // onFocus. A (its gamepad event) is a press and opens the host layer (ref). Each event names its tree's rev, or
    // hostd would refuse it.
    step("onFocus", page.until(&format!("{} && {}", text("focus EPERM"), text("focused true")), "the focus")).await;
    step("press", page.eval("window.__fake.press('A'), true")).await;
    step("pressed", page.until(&text("press ok"), "the press")).await;
    let layer = shim_got(&page, "ref", 0, "m.ev === 'ref'").await;
    assert_eq!(layer["op"], "requestFullscreen", "{layer}");
    assert_eq!(layer["key"], div["key"], "{layer}");
    assert_eq!(shim_count(&page, "m.ev === 'ref'").await, 1);
    let shown = step("shown", page.eval(&all)).await;
    assert!(!shown.as_str().unwrap().contains("focus ok"), "{shown}");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

/// §7.3: a developer pack turns the element look on as a shipped one does (no longer paused): with one handed to
/// shim-l3, the `elements` point it reports healthy is healthy.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_developer_pack_turns_the_element_look_on() {
    tokio::time::timeout(TEST_TIME, a_developer_pack_turns_the_element_look_on_body())
        .await
        .expect("the test finishes");
}

async fn a_developer_pack_turns_the_element_look_on_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let (packs, dev) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::copy(anchors().join("webpack.json"), packs.path().join("steamui-webpack.json")).unwrap();
    let mut newer: Value = serde_json::from_slice(&std::fs::read(anchors().join("webpack.json")).unwrap()).unwrap();
    newer["version"] = json!(newer["version"].as_u64().unwrap() + 1);
    std::fs::write(dev.path().join("steamui-webpack.json"), serde_json::to_vec(&newer).unwrap()).unwrap();
    let (h, _doubles) = l3_host(chrome.port, packs.path().to_owned(), dev.path().to_owned(), None, |_| {}).await;
    let ctx = h.ctx().clone();
    ctx.set_setting("developerMode", &json!(true)).unwrap();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    wait_layer(&ctx, true, &[LayerState::Ok]).await;
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    step("l3", page.until("window.__l3 && window.__l3.boot", "shim-l3")).await;
    step("report", page.eval("window.__l3.report('elements', true), true")).await;
    let elements = || async {
        let points = ctx.svc().steam.health().await.l3.points;
        points.into_iter().find(|p| p.point == bathys_proto::api::L3Point::Elements)
    };
    let mut point = elements().await;
    for _ in 0..200 {
        if point.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        point = elements().await;
    }
    let point = point.expect("the elements point is reported");
    assert_eq!((point.ok, point.reason.as_deref()), (true, None));
    assert!(ctx.svc().steam.elements_ok());
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

/// A shim-l3 double page with the L3 doubles, `l2` and `l3` on and the plugins `(dir, manifest, js)` installed and
/// mounted, and the `elements` point reported healthy unless `healthy` is false.
async fn element_host(
    chrome: &cdp_support::Chromium,
    plugins: &[(&str, Value, &str)],
    healthy: bool,
) -> (Harness, tempfile::TempDir, tempfile::TempDir, Driver) {
    let packs = tempfile::tempdir().unwrap();
    std::fs::copy(anchors().join("webpack.json"), packs.path().join("steamui-webpack.json")).unwrap();
    let (h, doubles) = l3_host(chrome.port, packs.path().to_owned(), packs.path().join("dev"), None, |_| {}).await;
    for (dir, m, js) in plugins {
        h.install_dir(&h.write_plugin(dir, m, js, &[])).await;
    }
    let ctx = h.ctx().clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    wait_layer(&ctx, true, &[LayerState::Ok]).await;
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    let last = plugins.last().unwrap().1["id"].as_str().unwrap().to_owned();
    let mounted = format!(
        "window.__double.state.received.some(m => m.ev === 'l3.mounts' && m.p.points.some(p => p.plugin === '{last}'))"
    );
    step("mounts", page.until(&mounted, "the plugins' mounts")).await;
    if healthy {
        report_elements(&ctx, &page, true).await;
    }
    (h, doubles, packs, page)
}

/// shim-l3 reports its `elements` point, and hostd takes it.
async fn report_elements(ctx: &bathys_hostd::HostCtx, page: &Driver, ok: bool) {
    step("report", page.eval(&format!("window.__l3.report('elements', {ok}), true"))).await;
    for _ in 0..200 {
        if ctx.svc().steam.elements_ok() == ok {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the elements point did not turn {ok}");
}

/// Make the page busy for `ms` (Steam's UI in a long frame), from the next task on, without spinning a core: it fetches
/// a slow page synchronously. `window.__n0` is how many messages the shim double had received then.
fn stall(ms: u64) -> String {
    format!("setTimeout(() => {{ window.__n0 = window.__double.state.received.length; const x = new XMLHttpRequest(); x.open('GET', '/stall/{ms}', false); try {{ x.send(); }} catch (e) {{}} }}, 0), true")
}

/// A request from the shim double, and its answer.
async fn shim_request(page: &Driver, op: &str, p: String) -> Value {
    let id = step("request", page.eval(&format!("window.__double.request('{op}', {p})"))).await;
    step("answer", page.until(&format!("window.__double.state.responses[{id}]"), op)).await
}

/// The newest message the shim double received after the first `from` that passes `filter` (a JS expression of `m`).
async fn shim_got(page: &Driver, what: &str, from: usize, filter: &str) -> Value {
    let expr = format!("(() => {{ const m = window.__double.state.received.slice({from}).filter(m => {filter}); return m.length ? m[m.length - 1].p : null; }})()");
    step(what, page.until(&expr, what)).await
}

/// How many messages the shim double received.
async fn shim_count(page: &Driver, filter: &str) -> usize {
    let n = step("count", page.eval(&format!("window.__double.state.received.filter(m => {filter}).length"))).await;
    n.as_u64().unwrap() as usize
}

const PRESS: &str = "io.example.steam.press";

/// §6.8 rule 6: a video's time update, whose handler id a newer tree makes a press, and then a time update with both
/// trees holding the press, are no user activation; a click is, and its `ui.ref` goes to shim-l3.
const PRESS_JS: &str = r##"const b = globalThis.__bathys;
let press = false, refs = [];
const tab = () => ({ type: "elements", children: [
  { key: "v", tag: "video", ref: true, props: press
      ? { src: "https://video.akamai.steamstatic.com/a.webm", onClick: "h:5" }
      : { src: "https://video.akamai.steamstatic.com/a.webm", autoplay: true, muted: true, onTimeUpdate: "h:5" } },
  { key: "t", tag: "p", children: [{ key: "x", text: "press " + press + " refs " + refs.join(",") }] }] });
b.onInvoke(async (m, p) => {
  if (m === "render") return p.format === "elements" ? tab() : { type: "panel", children: [] };
  if (m === "layout") { press = true; b.pushTree(p.surface, p.id, tab(), p.inst); }
  if (m === "ui.event" && p.handler === "h:5") {
    try { await b.call("ui.ref", { surface: p.surface, id: p.id, inst: p.inst, key: "v", op: "requestFullscreen" }); refs.push("requestFullscreen"); }
    catch (e) { refs.push(e.code); }
    b.pushTree(p.surface, p.id, tab(), p.inst);
  }
  return {};
});"##;

const FOCUS: &str = "io.example.steam.focus";

/// A Focusable holds h:5 as its `onGamepadFocus`, no press; on a `layout` two trees come 30 ms apart
/// where h:5 is its `onClick`, a press. On h:5 it asks for fullscreen.
const FOCUS_JS: &str = r##"const b = globalThis.__bathys;
let mode = 0, refs = [];
const tab = () => ({ type: "elements", children: [
  { key: "f", tag: "Focusable", ref: true, props: mode === 0 ? { onGamepadFocus: "h:5" } : { onClick: "h:5" } },
  { key: "t", tag: "p", children: [{ key: "x", text: "mode " + mode + " refs " + refs.join(",") }] }] });
b.onInvoke(async (m, p) => {
  if (m === "render") return p.format === "elements" ? tab() : { type: "panel", children: [] };
  if (m === "layout") for (mode = 1; mode <= 2; mode++) { b.pushTree(p.surface, p.id, tab(), p.inst); await new Promise((r) => setTimeout(r, 30)); }
  if (m === "ui.event" && p.handler === "h:5") {
    try { await b.call("ui.ref", { surface: p.surface, id: p.id, inst: p.inst, key: "f", op: "requestFullscreen" }); refs.push("requestFullscreen"); }
    catch (e) { refs.push(e.code); }
    b.pushTree(p.surface, p.id, tab(), p.inst);
  }
  return {};
});"##;

const BIG: &str = "io.example.steam.big";

/// A game-page section whose element tree is over 1 MiB delivered (each id an `aria-*` attribute names takes the
/// plugin's prefix).
const BIG_JS: &str = r##"const b = globalThis.__bathys;
const ids = Array(2000).fill("a").join(" ");
const kids = [];
for (let i = 0; i < 40; i++) kids.push({ key: "d" + i, tag: "div", props: { "aria-labelledby": ids } });
b.onInvoke(async (m, p) => m === "render" ? (p.format === "elements" ? { type: "elements", children: kids } : { type: "panel", children: [] }) : {});"##;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_press_is_a_user_activation_and_a_large_tree_is_answered() {
    tokio::time::timeout(TEST_TIME, only_a_press_is_a_user_activation_and_a_large_tree_is_answered_body())
        .await
        .expect("the test finishes");
}

async fn only_a_press_is_a_user_activation_and_a_large_tree_is_answered_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let press = harness::manifest(
        PRESS,
        json!({"api": "^1.2", "look": "elements", "contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}]}}),
    );
    let big = harness::manifest(
        BIG,
        json!({"api": "^1.2", "look": "elements", "contributes": {"gamePageSections": [{"id": "s", "title": "S"}]}}),
    );
    let focus = harness::manifest(
        FOCUS,
        json!({"api": "^1.2", "look": "elements", "contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}]}}),
    );
    let plugins = [("press", press, PRESS_JS), ("focus", focus, FOCUS_JS), ("big", big, BIG_JS)];
    let (h, _doubles, _packs, page) = element_host(&chrome, &plugins, true).await;
    let r = shim_request(
        &page,
        "surface.open",
        format!("{{plugin: '{PRESS}', surface: 'quickAccessTab', id: 'tab', ctx: {{}}}}"),
    )
    .await;
    let inst = r["v"]["inst"].clone();
    assert_eq!(r["v"]["tree"]["type"], "elements", "{r}");
    // Each event names the tree it was drawn from (`rev`; the double names the one it drew last unless told).
    let event = |kind: &str, rev: &str| {
        format!("{{plugin: '{PRESS}', surface: 'quickAccessTab', id: 'tab', inst: {inst}, handler: 'h:5', value: {{type: '{kind}', currentTime: 1.5}}{rev}}}")
    };
    let tree_with = |text: &str| {
        format!("m.ev === 'surface.tree' && m.p.inst === {inst} && JSON.stringify(m.p.tree).includes('{text}')")
    };
    assert_eq!(shim_request(&page, "ui.event", event("timeupdate", "")).await["ok"], true);
    let t1 = shim_got(&page, "a time update", 0, &tree_with("refs EPERM\"")).await;
    assert!(t1["rev"].as_u64().is_some(), "an element tree's push names its revision: {t1}");
    // The plugin makes h:5 a press (here when a layout comes). A time update from the tree before it, which holds h:5
    // as an event, is still none, though hostd delivered the press since.
    let layout = format!("{{plugin: '{PRESS}', surface: 'quickAccessTab', id: 'tab', inst: {inst}, view: {{w: 1280, h: 800}}, boxes: {{}}, layer: null}}");
    assert_eq!(shim_request(&page, "ui.layout", layout).await["ok"], true);
    shim_got(&page, "the press tree", 0, &tree_with("press true")).await;
    let from_t1 = format!(", rev: {}", t1["rev"]);
    assert_eq!(shim_request(&page, "ui.event", event("timeupdate", &from_t1)).await["ok"], true);
    shim_got(&page, "the tree it came from holds an event", 0, &tree_with("refs EPERM,EPERM\"")).await;
    // From the press tree: a time update is still none (no press type), nor a click that names no tree; a click is one.
    assert_eq!(shim_request(&page, "ui.event", event("timeupdate", "")).await["ok"], true);
    shim_got(&page, "no press type", 0, &tree_with("refs EPERM,EPERM,EPERM\"")).await;
    assert_eq!(shim_request(&page, "ui.event", event("click", ", rev: undefined")).await["ok"], true);
    shim_got(&page, "no tree named", 0, &tree_with("refs EPERM,EPERM,EPERM,EPERM\"")).await;
    assert_eq!(shim_request(&page, "ui.event", event("click", "")).await["ok"], true);
    shim_got(&page, "a click", 0, &tree_with("refs EPERM,EPERM,EPERM,EPERM,requestFullscreen\"")).await;
    assert_eq!(shim_count(&page, "m.ev === 'ref'").await, 1);

    // A component event with no `type` from the first tree, while two trees where h:5 is a press are on
    // their way, is no press (hostd no longer holds the tree it names); the same from the newest tree is one.
    let r = shim_request(
        &page,
        "surface.open",
        format!("{{plugin: '{FOCUS}', surface: 'quickAccessTab', id: 'tab', ctx: {{}}}}"),
    )
    .await;
    let (inst, t0) = (r["v"]["inst"].clone(), r["v"]["rev"].clone());
    let layout = format!("{{plugin: '{FOCUS}', surface: 'quickAccessTab', id: 'tab', inst: {inst}, view: {{w: 1280, h: 800}}, boxes: {{}}, layer: null}}");
    assert_eq!(shim_request(&page, "ui.layout", layout).await["ok"], true);
    let focus_with = |text: &str| {
        format!("m.ev === 'surface.tree' && m.p.inst === {inst} && JSON.stringify(m.p.tree).includes('{text}')")
    };
    shim_got(&page, "two press trees", 0, &focus_with("mode 2 ")).await;
    let event = |rev: &str| {
        format!("{{plugin: '{FOCUS}', surface: 'quickAccessTab', id: 'tab', inst: {inst}, handler: 'h:5', value: {{}}{rev}}}")
    };
    assert_eq!(shim_request(&page, "ui.event", event(&format!(", rev: {t0}"))).await["ok"], true);
    shim_got(&page, "from the first tree", 0, &focus_with("refs EPERM\"")).await;
    assert_eq!(shim_request(&page, "ui.event", event("")).await["ok"], true);
    shim_got(&page, "from the newest", 0, &focus_with("refs EPERM,requestFullscreen\"")).await;

    // A tree over 1 MiB delivered is answered (§7.1: a `surface.open` answer may be 4 MiB).
    let r = shim_request(
        &page,
        "surface.open",
        format!("{{plugin: '{BIG}', surface: 'gamePageSection', id: 's', ctx: {{appid: 620}}}}"),
    )
    .await;
    assert_eq!(r["v"]["tree"]["type"], "elements", "{}", &r.to_string()[..200.min(r.to_string().len())]);
    assert!(r["v"]["tree"].to_string().len() > 1024 * 1024);
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_frame_is_reported_and_the_look_stays_on() {
    tokio::time::timeout(TEST_TIME, a_slow_frame_is_reported_and_the_look_stays_on_body())
        .await
        .expect("the test finishes");
}

const PLAIN: &str = "io.example.steam.plain";

/// §6.8 rule 15: `ui.paint`'s drops are logged, and so is its `slowMs`: until the frame backstop is tuned on a device it
/// only reports, so the look stays on (later instances still get element trees, `health.l3.lookOff` stays empty); an
/// unknown kind, another instance and a §6 tree's report are refused.
async fn a_slow_frame_is_reported_and_the_look_stays_on_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let sections = json!({"gamePageSections": [{"id": "s", "title": "S"}]});
    let big = harness::manifest(BIG, json!({"api": "^1.2", "look": "elements", "contributes": sections}));
    let plain = harness::manifest(PLAIN, json!({"api": "^1.2", "contributes": sections}));
    let (h, _doubles, _packs, page) =
        element_host(&chrome, &[("plain", plain, BIG_JS), ("big", big, BIG_JS)], true).await;
    let open = format!("{{plugin: '{BIG}', surface: 'gamePageSection', id: 's', ctx: {{appid: 620}}}}");
    let r = shim_request(&page, "surface.open", open.clone()).await;
    assert_eq!(r["v"]["tree"]["type"], "elements");
    let inst = r["v"]["inst"].clone();
    let paint = |rest: &str| format!("{{plugin: '{BIG}', surface: 'gamePageSection', id: 's', inst: {inst}, {rest}}}");
    let bad = shim_request(&page, "ui.paint", paint("drops: [{kind: 'paintAll', n: 1}]")).await;
    assert_eq!(bad["e"]["code"], "EINVAL", "{bad}");
    // only for an instance this connection shows: another inst is refused, and the look stays on
    let other = format!("{{plugin: '{BIG}', surface: 'gamePageSection', id: 's', inst: 999, drops: [], slowMs: 500}}");
    assert_eq!(shim_request(&page, "ui.paint", other).await["e"]["code"], "EPERM");
    assert!(h.ctx().svc().steam.health().await.l3.look_off.is_empty());
    let drops = shim_request(&page, "ui.paint", paint("drops: [{kind: 'blend', n: 2}]")).await;
    assert_eq!(drops["ok"], true, "{drops}");
    assert!(h.ctx().svc().steam.health().await.l3.look_off.is_empty(), "drops alone leave the look on");
    for ms in [340, 900] {
        assert_eq!(shim_request(&page, "ui.paint", paint(&format!("drops: [], slowMs: {ms}"))).await["ok"], true);
    }
    assert!(h.ctx().svc().steam.health().await.l3.look_off.is_empty(), "the backstop only reports");
    let r = shim_request(&page, "surface.open", open).await;
    assert_eq!(r["v"]["tree"]["type"], "elements", "the look stays on: {r}");
    // an instance drawn as a §6 tree (a plugin without the element look) takes no paint report
    let r = shim_request(
        &page,
        "surface.open",
        format!("{{plugin: '{PLAIN}', surface: 'gamePageSection', id: 's', ctx: {{appid: 620}}}}"),
    )
    .await;
    assert_eq!(r["v"]["tree"]["type"], "panel", "{r}");
    let six =
        format!("{{plugin: '{PLAIN}', surface: 'gamePageSection', id: 's', inst: {}, drops: []}}", r["v"]["inst"]);
    assert_eq!(shim_request(&page, "ui.paint", six).await["e"]["code"], "EINVAL");
    // the plugin's log: the drop once per kind, and each slow frame reported (shim-l3 reports once a window)
    let log: Vec<String> =
        h.ctx().svc().supervisor.logs(&BIG.parse().unwrap(), Some(2000)).unwrap().into_iter().map(|e| e.msg).collect();
    let count = |s: &str| log.iter().filter(|m| m.contains(s)).count();
    assert_eq!(count("turned off in Steam by the paint budget: blend (2)"), 1, "{log:?}");
    assert_eq!(
        count("frames took 340 ms while its element tree was shown in Steam (the frame backstop only reports"),
        1,
        "{log:?}"
    );
    assert_eq!(count("frames took 900 ms"), 1, "{log:?}");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

const LIVE: &str = "io.example.steam.live";

/// An element look plugin whose renders, `layout`s and closes show: its Quick Access tab holds an `svg` whose `#x`
/// uses `#y`, and buttons open a modal (`h:1`, a paragraph; `h:5`, an `svg` whose `#y` uses `#x`), refresh (`h:2`),
/// crash it out of memory (`h:3`) and push the tab (`h:4`). Its route page's element tree takes 1.5 s to render. Every
/// render sets its stylesheets (at most 2 a second). When its modal closes, it opens it again at once.
const LIVE_JS: &str = r##"const b = globalThis.__bathys;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let renders = 0, why = "-", app = "-", times = [], busy = false, overlap = false, last = "-", parent;
const icon = (from, to) => [{ key: "s", tag: "svg", children: [
  { key: "f", tag: "g", props: { id: from }, children: [{ key: "u", tag: "use", props: { href: "#" + to } }] },
  { key: "t", tag: "g", props: { id: to } }] }];
const most = () => Math.max(0, ...times.map((t) => times.filter((u) => u >= t && u < t + 1000).length));
const text = () => "renders " + renders + " why " + why + " app " + app + " layouts " + times.length + " most " + most() +
  " overlap " + overlap + " last " + last;
const button = (n) => ({ key: "b" + n, tag: "button", props: { onClick: "h:" + n } });
const tab = () => ({ type: "elements", children: [
  { key: "card", tag: "div", ref: true, children: [{ key: "x", text: text() }] },
  button(1), button(2), button(3), button(4), button(5), button(6), ...icon("x", "y")] });
b.onInvoke(async (m, p) => {
  if (m === "render") {
    renders++;
    app = p.ctx.appid === undefined ? "-" : String(p.ctx.appid);
    await b.call("ui.styles", { sheets: ["p { color: blue }"] }).catch(() => {});
    if (p.surface === "route" && p.format === "elements") { await sleep(1500); return { type: "elements", children: [{ key: "p", tag: "p" }] }; }
    return p.format === "elements" ? tab() : { type: "panel", children: [{ type: "text", text: "§6 " + text() }] };
  }
  if (m === "layout") {
    times.push(Date.now());
    if (busy) overlap = true;
    busy = true;
    last = (p.boxes.card ? p.boxes.card[0] : "-") + " w " + p.view.w;
    await sleep(20);
    busy = false;
  }
  if (m === "ui.event") {
    const at = (parent = { surface: p.surface, id: p.id, inst: p.inst });
    if (p.handler === "h:1") await b.call("ui.modal.open", { ...at, tree: { type: "elements", children: [{ key: "m", tag: "p" }] } });
    if (p.handler === "h:5") await b.call("ui.modal.open", { ...at, tree: { type: "elements", children: icon("y", "x") } });
    if (p.handler === "h:2") { why = "refresh"; await b.call("ui.refresh", at); }
    if (p.handler === "h:3") { const a = []; for (;;) a.push(new Array(1 << 20).fill(7)); }
    if (p.handler === "h:4") b.pushTree(p.surface, p.id, tab(), p.inst);
    if (p.handler === "h:6") b.pushTree(p.surface, p.id, { type: "elements", children: [...tab().children, { key: "fd", tag: "Field",
      children: [{ key: "sl", slot: "description", children: [{ key: "st", text: "slotted" }] }] }] }, p.inst);
  }
  if (m === "surface.closed") b.log("info", "CLOSED " + p.surface + " " + (p.inst === undefined ? "-" : p.inst));
  if (m === "surface.closed" && p.surface === "modal") {
    const tree = { type: "elements", children: [{ key: "m", tag: "p" }] };
    await b.call("ui.modal.open", { ...parent, tree }).then(() => b.log("info", "REOPENED"), (e) => b.log("info", "REOPEN " + e.code));
  }
  return {};
});"##;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_element_look_follows_its_point() {
    tokio::time::timeout(TEST_TIME, the_element_look_follows_its_point_body()).await.expect("the test finishes");
}

/// §5.2, §6.8 and §6.9 in hostd: what an element look plugin's instances, modals, stylesheets and layouts do as
/// shim-l3's `elements` point, the plugin's renders and its sandbox runs change.
async fn the_element_look_follows_its_point_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let live = harness::manifest(
        LIVE,
        json!({"api": "^1.2", "look": "elements", "contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}],
            "routes": [{"id": "page", "title": "Page", "path": "/live"}]}}),
    );
    let (h, _doubles, _packs, page) = element_host(&chrome, &[("live", live, LIVE_JS)], false).await;
    let ctx = h.ctx().clone();
    let id = bathys_hostd::types::PluginId::new(LIVE).unwrap();
    let open = format!("{{plugin: '{LIVE}', surface: 'quickAccessTab', id: 'tab', ctx: {{}}}}");
    let styles = format!("m.ev === 'styles' && m.p.plugin === '{LIVE}'");

    // While the point is not healthy: a §6 tree, which takes no layout; its stylesheets wait (§6.9 rule 5).
    let r = shim_request(&page, "surface.open", open.clone()).await;
    assert_eq!(r["v"]["tree"]["type"], "panel", "{r}");
    let inst = r["v"]["inst"].clone();
    let layout = |inst: &Value, i: usize| {
        format!("{{plugin: '{LIVE}', surface: 'quickAccessTab', id: 'tab', inst: {inst}, view: {{w: {}, h: 800}}, boxes: {{card: [{i}, 0, 1, 1, 0, 0, 1, 1]}}, layer: null}}", 1000 + i)
    };
    let e = shim_request(&page, "ui.layout", layout(&inst, 0)).await;
    assert_eq!(e["e"]["code"], "EINVAL", "{e}");
    shim_request(
        &page,
        "surface.close",
        format!("{{plugin: '{LIVE}', surface: 'quickAccessTab', id: 'tab', inst: {inst}}}"),
    )
    .await;
    assert_eq!(shim_count(&page, &styles).await, 0, "no stylesheets while the point is not healthy");
    report_elements(&ctx, &page, true).await;
    let sheets = shim_got(&page, "the stylesheets once it is", 0, &styles).await;
    assert!(sheets["sheets"][0].as_str().unwrap().contains("blue"), "{sheets}");

    // Home's instance is a §6 one, shim-l3's an element one, open at once.
    let mut home = h.connect(bathys_hostd::types::ClientKind::Home).await;
    let a = home
        .request("surface.open", json!({"plugin": LIVE, "surface": "quickAccessTab", "id": "tab", "ctx": {}}))
        .await
        .unwrap();
    assert_eq!(a["tree"]["type"], "panel", "{a}");
    let r = shim_request(&page, "surface.open", open.clone()).await;
    let inst = r["v"]["inst"].clone();
    assert_eq!(r["v"]["tree"]["type"], "elements", "{r}");
    assert_ne!(a["inst"], inst);
    let event = |h: u32| {
        format!("{{plugin: '{LIVE}', surface: 'quickAccessTab', id: 'tab', inst: {inst}, handler: 'h:{h}', value: {{type: 'click'}}}}")
    };

    // A new l3.mounts brings the stylesheets again.
    let other = harness::manifest(
        "io.example.steam.other",
        json!({"api": "^1.2", "contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}]}}),
    );
    let n0 = shim_count(&page, "true").await;
    h.install_dir(&h.write_plugin(
        "other",
        &other,
        r#"globalThis.__bathys.onInvoke(async (m) => (m === "render" ? { type: "panel", children: [] } : {}));"#,
        &[],
    ))
    .await;
    let mounted = "m.ev === 'l3.mounts' && m.p.points.some(p => p.plugin === 'io.example.steam.other')";
    shim_got(&page, "the new mounts", n0, mounted).await;
    let at =
        step("at", page.eval(&format!("window.__double.state.received.findIndex((m, i) => i >= {n0} && {mounted})")))
            .await;
    shim_got(&page, "the stylesheets after them", at.as_u64().unwrap() as usize, &styles).await;

    // 100 layouts in a second reach the plugin one at a time, at most 30 a second, merged: the latest box and view win.
    let send = format!("(() => {{ for (let i = 0; i < 100; i++) setTimeout(() => window.__double.request('ui.layout', {}), i * 10); return true; }})()", layout(&inst, 0).replace("[0,", "[i,").replace("w: 1000,", "w: 1000 + i,"));
    step("layouts", page.eval(&send)).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let n1 = shim_count(&page, "true").await;
    assert_eq!(shim_request(&page, "ui.event", event(4)).await["ok"], true);
    let t = shim_got(&page, "the layouts", n1, &format!("m.ev === 'surface.tree' && m.p.inst === {inst}")).await;
    let text = t["tree"]["children"][0]["children"][0]["text"].as_str().unwrap().to_owned();
    let field = |name: &str| text.split(' ').skip_while(|w| *w != name).nth(1).unwrap().to_owned();
    let (count, most): (usize, usize) = (field("layouts").parse().unwrap(), field("most").parse().unwrap());
    assert!(count >= 2 && most <= 32, "{text}");
    assert_eq!((field("overlap"), field("last"), field("w")), ("false".into(), "99".into(), "1099".into()), "{text}");

    // A modal of the element instance takes its format. It is counted in Steam's main window (§6.8 rule 3): one that
    // would close a cycle with the Quick Access tab is drawn, and once the tab has a slot, which Steam may draw in its
    // main window, draws its error card.
    let n2 = shim_count(&page, "true").await;
    assert_eq!(shim_request(&page, "ui.event", event(1)).await["ok"], true);
    let m = shim_got(&page, "the modal", n2, "m.ev === 'modal.open'").await;
    assert_eq!(m["tree"]["type"], "elements", "{m}");
    let close = |modal: &Value| format!("{{plugin: '{LIVE}', surface: 'modal', id: {modal}}}");
    assert_eq!(shim_request(&page, "surface.close", close(&m["modalId"])).await["ok"], true);
    // §5.3: the user closed it, so the plugin's reopening it at once is refused until a press (past the 2 a second).
    logged(&h, &id, "REOPEN EPERM").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let n3 = shim_count(&page, "true").await;
    assert_eq!(shim_request(&page, "ui.event", event(5)).await["ok"], true);
    let m = shim_got(&page, "the modal", n3, "m.ev === 'modal.open'").await;
    assert_eq!(m["tree"]["type"], "elements", "{m}");
    assert_eq!(shim_request(&page, "surface.close", close(&m["modalId"])).await["ok"], true);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let n3 = shim_count(&page, "true").await;
    assert_eq!(shim_request(&page, "ui.event", event(6)).await["ok"], true);
    let slotted = "m.ev === 'surface.tree' && JSON.stringify(m.p.tree).includes('slotted')";
    shim_got(&page, "the tab with a slot", n3, slotted).await;
    assert_eq!(shim_request(&page, "ui.event", event(5)).await["ok"], true);
    let m = shim_got(&page, "the modal", n3, "m.ev === 'modal.open'").await;
    assert!(m["tree"]["type"] == "panel" && m["tree"].to_string().contains("cycle"), "{m}");
    assert_eq!(shim_request(&page, "surface.close", close(&m["modalId"])).await["ok"], true);

    // `ui.refresh` and a change of ctx render it again as an element tree.
    let n4 = shim_count(&page, "true").await;
    assert_eq!(shim_request(&page, "ui.event", event(2)).await["ok"], true);
    let t = shim_got(
        &page,
        "the refresh",
        n4,
        &format!("m.ev === 'surface.tree' && m.p.inst === {inst} && JSON.stringify(m.p.tree).includes('why refresh')"),
    )
    .await;
    assert_eq!(t["tree"]["type"], "elements", "{t}");
    step("event", page.eval("window.__double.event('gamePage.opened', {appid: 440})")).await;
    let t = shim_got(
        &page,
        "the new ctx",
        n4,
        &format!("m.ev === 'surface.tree' && m.p.inst === {inst} && JSON.stringify(m.p.tree).includes('app 440')"),
    )
    .await;
    assert_eq!(t["tree"]["type"], "elements", "{t}");

    // A crash ends the run: its stylesheets go (an empty set); the restarted run renders an element tree again.
    let n5 = shim_count(&page, "true").await;
    let _ = shim_request(&page, "ui.event", event(3)).await;
    let gone = shim_got(&page, "no stylesheets", n5, &format!("{styles} && m.p.sheets.length === 0")).await;
    assert_eq!(gone["sheets"], json!([]));
    let t = shim_got(
        &page,
        "the restart",
        n5,
        &format!("m.ev === 'surface.tree' && m.p.inst === {inst} && m.p.tree.type === 'elements'"),
    )
    .await;
    assert!(t["tree"].to_string().contains("renders 1 ") || t["tree"].to_string().contains("renders 2 "), "{t}");
    shim_got(&page, "the stylesheets of the new run", n5, &format!("{styles} && m.p.sheets.length === 1")).await;

    // A route page starts opening (its render takes 1.5 s), and the point stops being healthy: the element instance
    // closes (Home's stays), and so does the page once it has opened; shim-l3 opens them again as §6.
    let opening = step(
        "open",
        page.eval(&format!(
            "window.__double.request('surface.open', {{plugin: '{LIVE}', surface: 'route', id: 'page', ctx: {{}}}})"
        )),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    report_elements(&ctx, &page, false).await;
    let closed = logged(&h, &id, &format!("CLOSED quickAccessTab {inst}")).await;
    assert_eq!(closed, "");
    let r = step("the page", page.until(&format!("window.__double.state.responses[{opening}]"), "the page")).await;
    assert_eq!(r["e"]["code"], "EBUSY", "{r}");
    logged(&h, &id, "CLOSED route ").await;
    let e = shim_request(&page, "ui.event", event(4)).await;
    assert_eq!(e["e"]["code"], "EPERM", "{e}");
    let r = shim_request(&page, "surface.open", open).await;
    assert_eq!(r["v"]["tree"]["type"], "panel", "{r}");
    let home_tab = bathys_hostd::types::SurfaceRef {
        plugin: id,
        surface: bathys_hostd::types::Surface::QuickAccessTab,
        id: "tab".into(),
        inst: a["inst"].as_u64(),
    };
    assert!(ctx.svc().supervisor.is_open(&home_tab), "Home's instance stays");

    // Its run ends while the point is not healthy, which pushes no stylesheets; once it is again, its set comes, empty.
    let n6 = shim_count(&page, "true").await;
    ctx.svc().supervisor.stop_plugin(&home_tab.plugin, bathys_hostd::types::DeactivateReason::Replaced).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = format!("window.__double.state.received.slice({n6}).filter(m => {styles}).length");
    assert_eq!(step("none", page.eval(&after)).await, 0);
    report_elements(&ctx, &page, true).await;
    let set = shim_got(&page, "the empty set", n6, &styles).await;
    assert_eq!(set["sheets"], json!([]), "{set}");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

const FLOOD: &str = "io.example.steam.flood";

/// On a press, the plugin opens a modal, asks every 20 ms to `pause` a node of each of its game-page
/// sections (`ui.ref`, counting the `EBUSY` answers) and pushes each a tree every 250 ms; 5 s later it closes the modal
/// trying again until the broker's 50 calls a second, which its refs use up, let the close through.
/// It stops 13 s after the press.
const FLOOD_JS: &str = r##"const b = globalThis.__bathys;
const shown = {};
let started = false, busy = 0, n = 0;
const tree = () => ({ type: "elements", children: [{ key: "card", tag: "div", ref: true, props: { onClick: "h:1" },
  children: [{ key: "t", text: "n " + n + " busy " + busy }] }] });
b.onInvoke(async (m, p) => {
  if (m === "render") {
    shown[p.inst] = { surface: p.surface, id: p.id, inst: p.inst };
    return p.format === "elements" ? tree() : { type: "panel", children: [] };
  }
  if (m === "ui.event" && !started) {
    started = true;
    const modal = await b.call("ui.modal.open", { surface: p.surface, id: p.id, inst: p.inst, tree: { type: "elements", children: [{ key: "m", tag: "p" }] } });
    const close = () => b.call("ui.modal.close", modal).then(() => b.log("info", "MODAL CLOSED"), () => setTimeout(close, 20));
    setTimeout(close, 5000);
    const all = () => Object.values(shown);
    const loops = [
      setInterval(() => { for (const q of all()) b.call("ui.ref", { ...q, key: "card", op: "pause" }).catch((e) => { if (e.code === "EBUSY") busy++; }); }, 20),
      setInterval(() => { n++; for (const q of all()) b.pushTree(q.surface, q.id, tree(), q.inst); }, 250),
    ];
    setTimeout(() => loops.forEach(clearInterval), 13000);
  }
  return {};
});"##;

const CALM: &str = "io.example.steam.calm";

const QUIET: &str = "io.example.steam.quiet";

/// An element look tab that asks to `pause` its node once, 12 s after it first renders, and logs the answer.
const QUIET_JS: &str = r##"const b = globalThis.__bathys;
let asked = false;
b.onInvoke(async (m, p) => {
  if (m === "render" && !asked) {
    asked = true;
    const q = { surface: p.surface, id: p.id, inst: p.inst, key: "card", op: "pause" };
    setTimeout(() => b.call("ui.ref", q).then(() => b.log("info", "QUIET REF ok"), (e) => b.log("info", "QUIET REF " + e.code)), 12000);
  }
  return m === "render" ? { type: "elements", children: [{ key: "card", tag: "div", ref: true }] } : {};
});"##;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_plugin_cannot_end_the_shim_connection() {
    tokio::time::timeout(TEST_TIME, one_plugin_cannot_end_the_shim_connection_body()).await.expect("the test finishes");
}

/// §7.1: while Steam's UI is busy for 15 s, a plugin asks for refs as fast as its limits let it
/// and pushes trees to four game-page sections. Its refs beyond its share of shim-l3's queue are refused (`EBUSY`), its
/// trees take the place of the ones still queued, and the connection, which another plugin uses, stays. The close of
/// its modal meanwhile is hostd's own message, which its share does not refuse. The share is its
/// own: at most 32 of its refs wait at once, and another plugin's ref still goes through.
async fn one_plugin_cannot_end_the_shim_connection_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let flood = harness::manifest(
        FLOOD,
        json!({"api": "^1.2", "look": "elements", "contributes": {"gamePageSections": [{"id": "s", "title": "S"}]}}),
    );
    let calm = harness::manifest(CALM, json!({"contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}]}}));
    let calm_js =
        r#"globalThis.__bathys.onInvoke(async (m) => (m === "render" ? { type: "panel", children: [] } : {}));"#;
    let quiet = harness::manifest(
        QUIET,
        json!({"api": "^1.2", "look": "elements", "contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}]}}),
    );
    let plugins = [("flood", flood, FLOOD_JS), ("quiet", quiet, QUIET_JS), ("calm", calm, calm_js)];
    let (h, _doubles, _packs, page) = element_host(&chrome, &plugins, true).await;
    let ctx = h.ctx().clone();
    let shims = || ctx.clients().list().into_iter().filter(|c| c.is_shim()).map(|c| c.conn).collect::<Vec<_>>();
    let before = shims();
    assert_eq!(before.len(), 1);
    let r = shim_request(
        &page,
        "surface.open",
        format!("{{plugin: '{QUIET}', surface: 'quickAccessTab', id: 'tab', ctx: {{}}}}"),
    )
    .await;
    assert_eq!(r["v"]["tree"]["type"], "elements", "{r}");
    let mut insts = Vec::new();
    for appid in 10..14 {
        let r = shim_request(
            &page,
            "surface.open",
            format!("{{plugin: '{FLOOD}', surface: 'gamePageSection', id: 's', ctx: {{appid: {appid}}}}}"),
        )
        .await;
        assert_eq!(r["v"]["tree"]["type"], "elements", "{r}");
        insts.push(r["v"]["inst"].clone());
    }
    let press = format!("{{plugin: '{FLOOD}', surface: 'gamePageSection', id: 's', inst: {}, handler: 'h:1', value: {{type: 'click'}}}}", insts[0]);
    assert_eq!(shim_request(&page, "ui.event", press).await["ok"], true);
    let opened = shim_got(&page, "its modal", 0, &format!("m.ev === 'modal.open' && m.p.plugin === '{FLOOD}'")).await;
    step("stall", page.eval(&stall(15_000))).await;
    tokio::time::sleep(Duration::from_secs(17)).await;
    assert_eq!(shims(), before, "the connection stays");
    // Its refs that waited while Steam was busy: its share, and one more each time hostd's writer gave up waiting on
    // Steam (5 s) and sent the next. Another plugin's ref, 11 s into the stall, went through.
    let refs = format!("window.__double.state.received.slice(window.__n0).filter(m => m.ev === 'ref' && m.p.plugin === '{FLOOD}').length");
    let refs = step("refs", page.eval(&refs)).await.as_u64().unwrap();
    assert!(refs <= 32 + 15 / 5 + 1, "{refs} refs of the flooding plugin");
    assert_eq!(logged(&h, &bathys_hostd::types::PluginId::new(QUIET).unwrap(), "QUIET REF ").await, "ok");
    let busy = "m.ev === 'surface.tree' && /busy [1-9]/.test(JSON.stringify(m.p.tree))";
    let t = shim_got(&page, "refs refused over its share", 0, busy).await;
    assert_eq!(t["plugin"], FLOOD);
    logged(&h, &bathys_hostd::types::PluginId::new(FLOOD).unwrap(), "MODAL CLOSED").await;
    let closed = format!("m.ev === 'modal.closed' && m.p.modalId === '{}'", opened["modalId"].as_str().unwrap());
    shim_got(&page, "its modal's close", 0, &closed).await;
    let r = shim_request(
        &page,
        "surface.open",
        format!("{{plugin: '{CALM}', surface: 'quickAccessTab', id: 'tab', ctx: {{}}}}"),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

const BACK: &str = "io.example.steam.back";

/// On a press, the plugin asks every 5 ms for 8 s to go back from its page (`ui.navigate {back}`,
/// which needs no press).
const BACK_JS: &str = r##"const b = globalThis.__bathys;
let started = false;
b.onInvoke(async (m, p) => {
  if (m === "render") return { type: "panel", children: [{ type: "button", label: "Go", onClick: "h:1" }] };
  if (m === "ui.event" && !started) {
    started = true;
    const loop = setInterval(() => { b.call("ui.navigate", { back: true }).catch(() => {}); }, 5);
    setTimeout(() => clearInterval(loop), 8000);
  }
  return {};
});"##;

const CYCLER: &str = "io.example.steam.cycler";

/// On a press, the plugin opens a modal; then for 8 s it asks every 20 ms to `pause` a node (`ui.ref`, which fills its
/// share of shim-l3's queue) and, one after another, closes its modal and opens another (logging the first `EBUSY`).
const CYCLER_JS: &str = r##"const b = globalThis.__bathys;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let started = false, busy = false;
const tab = () => ({ type: "elements", children: [{ key: "card", tag: "div", ref: true, props: { onClick: "h:1" } }] });
const body = { type: "elements", children: [{ key: "m", tag: "p" }] };
b.onInvoke(async (m, p) => {
  if (m === "render") return tab();
  if (m === "ui.event" && !started) {
    started = true;
    const q = { surface: p.surface, id: p.id, inst: p.inst };
    let modal = await b.call("ui.modal.open", { ...q, tree: body }), running = true;
    const refs = setInterval(() => { b.call("ui.ref", { ...q, key: "card", op: "pause" }).catch(() => {}); }, 20);
    setTimeout(() => { running = false; clearInterval(refs); }, 8000);
    (async () => {
      while (running) {
        if (modal) await b.call("ui.modal.close", modal).catch(() => {});
        modal = null;
        try { modal = await b.call("ui.modal.open", { ...q, tree: body }); }
        catch (e) { if (e.code === "EBUSY" && !busy) { busy = true; b.log("info", "MODAL EBUSY"); } }
        await sleep(40);
      }
    })();
  }
  return {};
});"##;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn closes_cannot_flood_shim_l3() {
    tokio::time::timeout(TEST_TIME, closes_cannot_flood_shim_l3_body()).await.expect("the test finishes");
}

/// §7.1: while Steam's UI is busy for 10 s, one plugin keeps closing its page, and another keeps
/// closing its modal and opening another with its share of shim-l3's queue full. Closes are one per target shim-l3
/// has (a close whose open is still queued sends neither), a modal whose open is refused is not opened (`EBUSY`), and
/// the connection, which a third plugin uses, stays.
async fn closes_cannot_flood_shim_l3_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let back = harness::manifest(
        BACK,
        json!({"api": "^1.2", "contributes": {"routes": [{"id": "page", "title": "Page", "path": "/back"}]}}),
    );
    let cycler = harness::manifest(
        CYCLER,
        json!({"api": "^1.2", "look": "elements", "contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}]}}),
    );
    let calm = harness::manifest(CALM, json!({"contributes": {"quickAccessTabs": [{"id": "tab", "title": "Tab"}]}}));
    let calm_js =
        r#"globalThis.__bathys.onInvoke(async (m) => (m === "render" ? { type: "panel", children: [] } : {}));"#;
    let plugins = [("back", back, BACK_JS), ("cycler", cycler, CYCLER_JS), ("calm", calm, calm_js)];
    let (h, _doubles, _packs, page) = element_host(&chrome, &plugins, true).await;
    let ctx = h.ctx().clone();
    let shims = || ctx.clients().list().into_iter().filter(|c| c.is_shim()).map(|c| c.conn).collect::<Vec<_>>();
    let before = shims();
    assert_eq!(before.len(), 1);
    for (plugin, surface, id, value) in
        [(BACK, "route", "page", ""), (CYCLER, "quickAccessTab", "tab", ", value: {type: 'click'}")]
    {
        let r = shim_request(
            &page,
            "surface.open",
            format!("{{plugin: '{plugin}', surface: '{surface}', id: '{id}', ctx: {{}}}}"),
        )
        .await;
        let press = format!(
            "{{plugin: '{plugin}', surface: '{surface}', id: '{id}', inst: {}, handler: 'h:1'{value}}}",
            r["v"]["inst"]
        );
        assert_eq!(shim_request(&page, "ui.event", press).await["ok"], true);
    }
    shim_got(&page, "its modal", 0, &format!("m.ev === 'modal.open' && m.p.plugin === '{CYCLER}'")).await;
    step("stall", page.eval(&stall(10_000))).await;
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(shims(), before, "the connection stays");
    let since =
        |ev: &str| format!("window.__double.state.received.slice(window.__n0).filter(m => m.ev === '{ev}').length");
    let (pages, modals) = (
        step("closes", page.eval(&since("route.close"))).await,
        step("closes", page.eval(&since("modal.closed"))).await,
    );
    // One queued per target, and one more each time hostd's writer gave up waiting on Steam (5 s) and sent the next.
    let bound = 10 / 5 + 2;
    assert!(
        pages.as_u64().unwrap() <= bound && modals.as_u64().unwrap() <= bound,
        "{pages} route.close, {modals} modal.closed"
    );
    logged(&h, &bathys_hostd::types::PluginId::new(CYCLER).unwrap(), "MODAL EBUSY").await;
    let r = shim_request(
        &page,
        "surface.open",
        format!("{{plugin: '{CALM}', surface: 'quickAccessTab', id: 'tab', ctx: {{}}}}"),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_the_game_page_ends_its_focus() {
    tokio::time::timeout(TEST_TIME, leaving_the_game_page_ends_its_focus_body()).await.expect("the test finishes");
}

/// GAMEPAGE-CLOSED: the host-internal `gamePage.closed {appid}` ends the game-page focus of the
/// `{appid?}` ctx (EnhancedGV's Quick Access "This game" falls back to the running game), and no
/// plugin event comes of it.
async fn leaving_the_game_page_ends_its_focus_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let (_dir, shim, _l3) = l3_doubles();
    let h = host(chrome.port, shim).await;
    let ctx = h.ctx().clone();
    let svc = ctx.svc().steam.clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    wait_layer(&ctx, false, &[LayerState::Ok, LayerState::Degraded]).await;
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    let mut sub = ctx.subscribe("test");
    let focus = |want: Option<u32>| {
        move |e: &Event| match e {
            Event::FocusChanged { ctx } if ctx.appid.map(|a| a.0) == want => Some(()),
            _ => None,
        }
    };
    step("event", page.eval("window.__double.event('app.started', {appid: 620})")).await;
    next_event(&mut sub, "focus on the running game", focus(Some(620))).await;
    step("event", page.eval("window.__double.event('gamePage.opened', {appid: 440})")).await;
    next_event(&mut sub, "focus on the game page", focus(Some(440))).await;
    // Another page's close changes nothing; this page's close ends the page focus.
    step("event", page.eval("window.__double.event('gamePage.closed', {appid: 570})")).await;
    step("event", page.eval("window.__double.event('gamePage.closed', {appid: 440})")).await;
    next_event(&mut sub, "focus back on the running game", focus(Some(620))).await;
    assert_eq!(svc.focus_ctx().appid, Some(AppId(620)));
    // Plugins never see it: the only plugin events were the start and the page that opened.
    step("event", page.eval("window.__double.event('app.stopped', {appid: 620})")).await;
    let mut plugin_events = Vec::new();
    next_event(&mut sub, "app.stopped", |e| match e {
        Event::Plugin(HostEvent::AppStopped { .. }) => Some(()),
        Event::Plugin(ev) => {
            plugin_events.push(format!("{ev:?}"));
            None
        }
        _ => None,
    })
    .await;
    assert!(plugin_events.iter().all(|e| !e.contains("Closed")), "{plugin_events:?}");
    assert_eq!(svc.focus_ctx().appid, None);
    assert_eq!(step("health", svc.health()).await.cdp.dropped, 0, "every event was accepted");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_copy_in_steam_starts_the_clipboard_lockout() {
    tokio::time::timeout(TEST_TIME, a_host_copy_in_steam_starts_the_clipboard_lockout_body())
        .await
        .expect("the test finishes");
}

/// HOSTD-HOST-COPY (D-COPY-PATH): shim-l3's `copy.done {plugin}` after a host Copy refuses
/// plugins' `clipboard.write` for the next 60 s (§5.3). Only a plugin of the latest `l3.mounts`
/// counts (`EPERM` otherwise, and no lockout), and at most 4 per second (`ERATE`).
async fn a_host_copy_in_steam_starts_the_clipboard_lockout_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let packs = tempfile::tempdir().unwrap();
    let dev = tempfile::tempdir().unwrap();
    std::fs::copy(anchors().join("webpack.json"), packs.path().join("steamui-webpack.json")).unwrap();
    let (h, _doubles) = l3_host(chrome.port, packs.path().to_owned(), dev.path().to_owned(), None, |_| {}).await;
    let ctx = h.ctx().clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    wait_layer(&ctx, true, &[LayerState::Ok]).await;
    for _ in 0..200 {
        if mounts(&page).await.last().is_some_and(|m| !m.as_array().unwrap().is_empty()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(mounts(&page).await.last().is_some_and(|m| !m.as_array().unwrap().is_empty()), "the plugin is mounted");

    // A plugin with clipboard.write and a fresh activation may write.
    let writer = harness::manifest("io.example.steam.writer", json!({"permissions": ["clipboard.write"]})).to_string();
    let call = call_ctx(&writer, &[Permission::ClipboardWrite]);
    let broker = ctx.svc().broker.clone();
    let click = || bathys_hostd::broker::UserActivation::UiEvent { node_type: "button".into(), prop: "onClick".into() };
    let write = |text: &'static str| {
        let (broker, call) = (broker.clone(), call.clone());
        broker.record_activation(&call.plugin.id, click());
        async move { broker.call(&call, "clipboard.write", &json!({"text": text})).await }
    };
    step("write", write("before")).await.expect("no host copy yet");
    let answer = |id: Value| {
        let page = &page;
        async move {
            step("answer", page.until(&format!("window.__double.state.responses[{id}]"), "the copy.done answer")).await
        }
    };

    // A plugin that is not mounted in Steam: refused, and no lockout.
    let id =
        step("request", page.eval("window.__double.request('copy.done', {plugin: 'io.example.steam.writer'})")).await;
    assert_eq!(answer(id).await["e"]["code"], "EPERM");
    step("write", write("still allowed")).await.expect("a refused copy.done starts no lockout");

    // The mounted plugin's host Copy: plugins' writes are refused.
    let id = step("request", page.eval("window.__double.request('copy.done', {plugin: 'io.example.steam.l3'})")).await;
    let r = answer(id).await;
    assert!(r.get("e").is_none(), "{r}");
    assert_eq!(r["v"], json!({}), "{r}");
    let e = step("write", write("overwrite")).await.expect_err("the lockout runs");
    assert_eq!(e.code, ErrorCode::Eperm, "{e:?}");
    assert!(e.message.contains("60 s"), "{}", e.message);

    // Four per second: once that copy is a second old, five sent at once get four answers and
    // one ERATE.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let ids = step(
        "requests",
        page.eval("[1, 2, 3, 4, 5].map(() => window.__double.request('copy.done', {plugin: 'io.example.steam.l3'}))"),
    )
    .await;
    let mut codes = Vec::new();
    for id in ids.as_array().unwrap() {
        let r = answer(id.clone()).await;
        codes.push(r["e"]["code"].as_str().unwrap_or("ok").to_owned());
    }
    codes.sort();
    assert_eq!(codes, ["ERATE", "ok", "ok", "ok", "ok"]);
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn health_names_the_pack_shim_l3_took() {
    tokio::time::timeout(TEST_TIME, health_names_the_pack_shim_l3_took_body()).await.expect("the test finishes");
}

/// A developer pack whose envelope hostd accepts but whose body shim-l3 refuses (a field the
/// schema does not have), one version above the shipped pack: hostd hands both to the real
/// shim-l3 bundle, which takes the shipped one and answers its index, and health names that
/// pack, not the developer one.
async fn health_names_the_pack_shim_l3_took_body() {
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/shim-l3/dist/shim-l3.js");
    if !bundle.is_file() {
        eprintln!("SKIP: packages/shim-l3 is not built (dist/shim-l3.js)");
        return;
    }
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let packs = tempfile::tempdir().unwrap();
    let dev = tempfile::tempdir().unwrap();
    std::fs::copy(anchors().join("webpack.json"), packs.path().join("steamui-webpack.json")).unwrap();
    let mut refused: Value = serde_json::from_slice(&std::fs::read(anchors().join("webpack.json")).unwrap()).unwrap();
    let shipped = refused["version"].as_u64().unwrap();
    refused["version"] = json!(shipped + 1);
    refused["notAPackField"] = json!(true);
    std::fs::write(dev.path().join("steamui-webpack.json"), serde_json::to_vec(&refused).unwrap()).unwrap();
    let (h, _doubles) =
        l3_host(chrome.port, packs.path().to_owned(), dev.path().to_owned(), Some(bundle), |_| {}).await;
    let ctx = h.ctx().clone();
    let svc = ctx.svc().steam.clone();
    ctx.set_setting("developerMode", &json!(true)).unwrap();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    step("port", page.until("window.__double.state.given", "shim-l3 took the shim's port")).await;
    let mut health = step("health", svc.health()).await;
    for _ in 0..200 {
        if health.l3.data_pack.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        health = step("health", svc.health()).await;
    }
    assert_eq!(health.l3.data_pack, Some(format!("steamui-webpack@{shipped}")), "the pack shim-l3 runs on");
    assert_eq!(health.l3.pack_source, Some(bathys_proto::api::PackSource::Release));
    // It is the real shim-l3: the page has no webpack registry, so it reports its resolver failed.
    for _ in 0..200 {
        if !health.l3.points.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        health = step("health", svc.health()).await;
    }
    let resolver = health.l3.points.iter().find(|p| p.point == bathys_proto::api::L3Point::Resolver);
    let reason = resolver.and_then(|p| p.reason.as_deref()).unwrap_or_default();
    assert!(
        resolver.is_some_and(|p| !p.ok) && reason.contains("cannot tell Steam's bundler"),
        "{:?}",
        health.l3.points
    );
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

/// HOSTD-L3-LOAD-RETRY: a load that timed out, the page being too slow (busy waits set before
/// the load). `case`: "eval" (the first evaluation of shim-l3.js is slow; start never ran, so
/// hostd polls `l3State`, sees no port went out, and loads once more), "start" (the start call
/// is slow but ran: the poll sees the port taken, no second load), "never" (every evaluation is
/// too slow: health says shim-l3 did not load).
async fn l3_load_after_timeout(case: &str) {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    let packs = tempfile::tempdir().unwrap();
    std::fs::copy(anchors().join("webpack.json"), packs.path().join("steamui-webpack.json")).unwrap();
    let never = case == "never";
    let (h, _doubles) = l3_host(chrome.port, packs.path().to_owned(), packs.path().join("dev"), None, move |t| {
        t.internal_timeout = Duration::from_millis(1500);
        t.l3_poll = Duration::from_millis(200);
        t.l3_poll_for = Duration::from_secs(3);
        t.l3_retry_timeout = if never { Duration::from_millis(1500) } else { Duration::from_secs(10) };
    })
    .await;
    let ctx = h.ctx().clone();
    let page = step("attach", Driver::attach(chrome.port, STEAM_URL)).await;
    let setup = match case {
        "eval" => "localStorage.setItem('l3SlowEvals', '1'); localStorage.setItem('l3SlowEval', '2500')",
        "start" => "localStorage.setItem('l3SlowStart', '2500')",
        _ => "localStorage.setItem('l3SlowEvals', '9'); localStorage.setItem('l3SlowEval', '2500')",
    };
    step("setup", page.eval(&format!("localStorage.clear(); {setup}; true"))).await;
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    let evals = || async { step("evals", page.eval("Number(localStorage.getItem('l3Evals') || 0)")).await };
    if never {
        for _ in 0..400 {
            if ctx.layer_health().l3.reason.as_deref() == Some("shim-l3 did not load") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let l3 = ctx.layer_health().l3;
        assert_eq!((l3.state, l3.reason.as_deref()), (LayerState::Unavailable, Some("shim-l3 did not load")));
        assert_eq!(evals().await, 2, "one load and one retry, no more");
        assert_eq!(step("eval", page.eval("typeof window.__l3")).await, "undefined");
    } else {
        for _ in 0..400 {
            if ctx.layer_health().l3.state == LayerState::Ok {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(ctx.layer_health().l3.state, LayerState::Ok, "{:?}", ctx.layer_health().l3);
        assert_eq!(step("eval", page.eval("window.__l3.loads")).await, 1, "shim-l3 started once");
        assert_eq!(evals().await, if case == "eval" { 2 } else { 1 }, "{case}");
    }
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shim_l3_load_that_timed_out_is_retried_once() {
    tokio::time::timeout(TEST_TIME, l3_load_after_timeout("eval")).await.expect("the test finishes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shim_l3_start_that_timed_out_but_ran_is_not_repeated() {
    tokio::time::timeout(TEST_TIME, l3_load_after_timeout("start")).await.expect("the test finishes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shim_l3_that_never_loads_is_reported() {
    tokio::time::timeout(TEST_TIME, l3_load_after_timeout("never")).await.expect("the test finishes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listener_of_another_program_is_never_used() {
    tokio::time::timeout(TEST_TIME, a_listener_of_another_program_is_never_used_body())
        .await
        .expect("the test finishes");
}

async fn a_listener_of_another_program_is_never_used_body() {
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

/// A `/proc` that shows the DevTools listener as a `chrome` process of ours (pid 4242) holding the
/// real listening sockets, and nothing else: no established connection is in its tables.
fn proc_with_listener_only(port: u16) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("net")).unwrap();
    std::fs::create_dir_all(d.path().join("4242/fd")).unwrap();
    std::fs::write(d.path().join("4242/comm"), "chrome\n").unwrap();
    let mut fd = 3;
    for table in ["net/tcp", "net/tcp6"] {
        let text = std::fs::read_to_string(Path::new("/proc").join(table)).unwrap_or_default();
        let mut lines = text.lines();
        let mut out = format!("{}\n", lines.next().unwrap_or("  sl  local_address rem_address   st"));
        for line in lines {
            let f: Vec<&str> = line.split_whitespace().collect();
            let listening = f.len() >= 10
                && f[3] == "0A"
                && f[1].rsplit_once(':').and_then(|(_, p)| u16::from_str_radix(p, 16).ok()) == Some(port);
            if listening {
                out.push_str(line);
                out.push('\n');
                std::os::unix::fs::symlink(format!("socket:[{}]", f[9]), d.path().join(format!("4242/fd/{fd}")))
                    .unwrap();
                fd += 1;
            }
        }
        std::fs::write(d.path().join(table), out).unwrap();
    }
    assert!(fd > 3, "Chromium's DevTools listener is in /proc/net/tcp*");
    d
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_whose_far_end_the_checked_owner_does_not_hold_is_closed_unused() {
    tokio::time::timeout(TEST_TIME, a_connection_whose_far_end_the_checked_owner_does_not_hold_is_closed_unused_body())
        .await
        .expect("the test finishes");
}

async fn a_connection_whose_far_end_the_checked_owner_does_not_hold_is_closed_unused_body() {
    let site = serve(double_pages()).await;
    let Some(chrome) = chromium(site).await else { return };
    // The listener check passes (the fake /proc says pid 4242 owns the listening sockets), but
    // the far end of hostd's WebSocket is not in pid 4242's table: the listener changed hands
    // between the check and the connection, as far as hostd can tell.
    let fake = proc_with_listener_only(chrome.port);
    let root = fake.path().to_owned();
    let h = host_with(chrome.port, fixture("shim-double.js"), move |c| c.steam.listener.proc_root = root).await;
    let ctx = h.ctx().clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    let svc = ctx.svc().steam.clone();
    step("the listener check", async {
        while svc.health().await.cdp.bind != CdpBind::Loopback {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    // L2 starts Unavailable ("connecting to Steam"), so wait for the reason, not the state.
    step("L2 names the connection the checked owner does not hold", async {
        loop {
            let l2 = ctx.layer_health().l2;
            let reason = l2.reason.unwrap_or_default();
            if reason.contains("not held by the checked Steam process") {
                assert_eq!(l2.state, LayerState::Unavailable);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    // Nothing was sent on the connection: no binding, no evaluation.
    let page = Driver::attach(chrome.port, STEAM_URL).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(page.eval("typeof window.__double").await, "undefined", "never injected");
    let bindings =
        page.eval("Object.getOwnPropertyNames(window).filter((k) => /^b[0-9a-f]{32}$/.test(k)).length").await;
    assert_eq!(bindings, 0, "no binding was added");
    tokio::time::timeout(Duration::from_secs(20), h.shutdown()).await.expect("the host shuts down");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_page_sections_are_drawn_in_an_isolated_world() {
    tokio::time::timeout(TEST_TIME, store_page_sections_are_drawn_in_an_isolated_world_body())
        .await
        .expect("the test finishes");
}

/// The real shim-store.js on a store page (§7.4): hostd injects it in an isolated world of the page whose URL is a
/// game's store page, tells it the sections of enabled plugins, and opens each for the app of the page's URL; the
/// page's own scripts see neither the binding nor the section. Another app's page is a new injection.
async fn store_page_sections_are_drawn_in_an_isolated_world_body() {
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/shim-store/dist/shim-store.js");
    if !bundle.is_file() {
        eprintln!("SKIP: packages/shim-store is not built (dist/shim-store.js)");
        return;
    }
    let pages = double_pages();
    for app in ["620/Portal_2/", "400/"] {
        let html = format!(
            "<!doctype html><html><head><title>App {app} on Steam</title></head><body><p>store</p></body></html>"
        );
        pages.lock().unwrap().insert(format!("/app/{app}"), ("text/html; charset=utf-8", html.into_bytes()));
    }
    let site = serve(pages).await;
    let Some(chrome) = chromium(site).await else { return };
    let (dir, shim, _) = l3_doubles();
    let h = host_with(chrome.port, shim, move |c| {
        let native = bathys_hostd::launcher::NativeLauncher::new(harness::runtime_bin(), &c.paths);
        c.supervisor.launcher = Arc::new(native.expect("native launcher"));
        c.steam.shim_store_js = bundle;
    })
    .await;
    let m = harness::manifest(
        "io.example.steam.store",
        json!({"api": "^1.2", "permissions": ["ui.openUrl", "clipboard.write"],
               "contributes": {"storePageSections": [{"id": "times", "title": "Times", "position": "bottomRight"}]}}),
    );
    // A press on the store page writes the clipboard, which needs a user activation, and asks to open a link, which also
    // needs a renderer to show the sheet (§5.3).
    let js = r#"const b = globalThis.__bathys;
b.onInvoke(async (m, p) => {
  if (m === "ui.event") {
    b.call("clipboard.write", { text: "x" }).then(() => b.log("info", "CLIP ok"), (e) => b.log("info", "CLIP " + e.code));
    b.call("ui.openUrl", { url: "https://example.com/" }).then(() => b.log("info", "OPENURL ok"), (e) => b.log("info", "OPENURL " + e.code));
    return {};
  }
  if (m !== "render") return {};
  b.log("info", "RENDER " + JSON.stringify({ surface: p.surface, appid: p.ctx.appid }));
  return { type: "panel", children: [{ type: "text", text: "Times" }, { type: "button", label: "HowLong", onClick: "h:1" }] };
});"#;
    let id = h.install_dir(&h.write_plugin("store", &m, js, &[])).await;
    // A plugin with the element look: its section is an element tree, and its checked CSS styles it there (§6.9, §7.4).
    let badge = harness::manifest(
        "io.example.steam.badge",
        json!({"api": "^1.2", "look": "elements",
               "contributes": {"storePageSections": [{"id": "tier", "title": "Tier", "position": "bottomLeft"}]}}),
    );
    let badge_js = r#"const b = globalThis.__bathys;
b.onInvoke(async (m, p) => {
  if (m !== "render") return {};
  b.log("info", "FORMAT " + p.format);
  // Display only: no modal and no ref there (§7.4).
  setTimeout(() => {
    const at = { surface: p.surface, id: p.id, inst: p.inst };
    b.call("ui.modal.open", { ...at, tree: { type: "elements", children: [] } }).then(() => b.log("info", "MODAL ok"), (e) => b.log("info", "MODAL " + e.code));
    b.call("ui.ref", { ...at, key: "t", op: "focus" }).then(() => b.log("info", "REF ok"), (e) => b.log("info", "REF " + e.code));
  }, 300);
  await b.call("ui.styles", { sheets: [".tier-gold { color: rgb(207, 181, 59) }"] }).then(() => b.log("info", "STYLES ok"), (e) => b.log("info", "STYLES " + e.code + " " + e.message));
  return { type: "elements", children: [{ key: "t", tag: "div", ref: true, props: { class: "tier-gold" }, children: [{ key: "x", text: "Gold tier" }] }] };
});"#;
    let badge_id = h.install_dir(&h.write_plugin("badge", &badge, badge_js, &[])).await;
    let ctx = h.ctx().clone();
    ctx.set_setting("layers.l2", &json!(true)).unwrap();
    ctx.set_setting("layers.l3", &json!(true)).unwrap();
    let url = "https://store.steampowered.com/app/620/Portal_2/";
    open_tab(chrome.port, url).await;
    let page = step("attach", Driver::attach_url(chrome.port, url)).await;
    step("host", page.until("document.documentElement.lastElementChild.tagName === 'DIV'", "the store host element"))
        .await;
    let r: Value = serde_json::from_str(&logged(&h, &id, "RENDER ").await).unwrap();
    assert_eq!(r, json!({"surface": "storePageSection", "appid": 620}));
    let seen = step(
        "page",
        page.eval("({ bindings: Object.keys(window).filter((k) => /^b[0-9a-f]{32}$/.test(k)).length, shadow: document.documentElement.lastElementChild.shadowRoot, text: document.documentElement.innerText.includes('Times') })"),
    )
    .await;
    assert_eq!(seen, json!({"bindings": 0, "shadow": null, "text": false}), "the page sees only the host element");
    assert_eq!(logged(&h, &badge_id, "FORMAT ").await, "elements");
    assert_eq!(logged(&h, &badge_id, "STYLES ").await, "ok");

    assert_eq!(
        step("badge", style_of(&page, "Gold tier")).await,
        "rgb(207, 181, 59)",
        "its checked CSS styles its section"
    );
    assert_eq!(logged(&h, &badge_id, "MODAL ").await, "EINVAL", "a store-page section opens no modal");
    assert_eq!(logged(&h, &badge_id, "REF ").await, "EINVAL", "nor holds a ref");

    // A real press on the section's button is no user activation there, and no sheet is shown there.
    step("press", press_text(&page, "HowLong")).await;
    assert_eq!(logged(&h, &id, "CLIP ").await, "EPERM", "no user activation");
    assert_eq!(logged(&h, &id, "OPENURL ").await, "EINVAL", "no renderer to show the sheet");

    // Another app's store page: a new injection, the section opened for that app.
    step("navigate", page.eval("location.href = 'https://store.steampowered.com/app/400/', true")).await;
    let mut c = h.connect(bathys_hostd::types::ClientKind::Cli).await;
    let mut again = false;
    for _ in 0..200 {
        let v = c.request("plugin.logs", json!({"id": id, "lines": 500})).await.unwrap();
        again =
            v.as_array().unwrap().iter().any(|e| e["msg"] == r#"RENDER {"surface":"storePageSection","appid":400}"#);
        if again {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(again, "the section was opened for app 400");
    drop(dir);
    h.shutdown().await;
}

/// The computed colour of the element showing `text`, closed shadow roots included.
async fn style_of(page: &Driver, text: &str) -> String {
    let mut last = String::from("not found");
    let t = Duration::from_secs(5);
    let call = |m: &'static str, p: Value| page.s.call_with_timeout(m, p, t);
    for _ in 0..100 {
        call("DOM.getDocument", json!({"depth": -1, "pierce": true})).await.unwrap();
        let found = call("DOM.performSearch", json!({"query": text, "includeUserAgentShadowDOM": true})).await.unwrap();
        if found["resultCount"].as_u64().unwrap_or(0) > 0 {
            let ids =
                call("DOM.getSearchResults", json!({"searchId": found["searchId"], "fromIndex": 0, "toIndex": 1}))
                    .await
                    .unwrap();
            let obj = call("DOM.resolveNode", json!({"nodeId": ids["nodeIds"][0]})).await.unwrap();
            let f = "function(){ return getComputedStyle(this.parentElement).color; }";
            let r = call(
                "Runtime.callFunctionOn",
                json!({"objectId": obj["object"]["objectId"], "functionDeclaration": f, "returnByValue": true}),
            )
            .await
            .unwrap();
            let color = r["result"]["value"].as_str().unwrap_or_default().to_owned();
            if color == "rgb(207, 181, 59)" {
                return color;
            }
            last = color;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    last
}

/// Press the element showing `text` with real mouse input, closed shadow roots included (DevTools sees into them).
async fn press_text(page: &Driver, text: &str) {
    let t = Duration::from_secs(5);
    let call = |m: &'static str, p: Value| page.s.call_with_timeout(m, p, t);
    for _ in 0..100 {
        call("DOM.getDocument", json!({"depth": -1, "pierce": true})).await.unwrap();
        let found = call("DOM.performSearch", json!({"query": text, "includeUserAgentShadowDOM": true})).await.unwrap();
        if found["resultCount"].as_u64().unwrap_or(0) == 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        let ids = call("DOM.getSearchResults", json!({"searchId": found["searchId"], "fromIndex": 0, "toIndex": 1}))
            .await
            .unwrap();
        let mut node = ids["nodeIds"][0].clone();
        let quad = loop {
            if let Ok(b) = call("DOM.getBoxModel", json!({"nodeId": node})).await {
                break b["model"]["content"].clone();
            }
            node = call("DOM.describeNode", json!({"nodeId": node})).await.unwrap()["node"]["parentId"].clone();
        };
        let (x, y) = (
            (quad[0].as_f64().unwrap() + quad[2].as_f64().unwrap()) / 2.0,
            (quad[1].as_f64().unwrap() + quad[5].as_f64().unwrap()) / 2.0,
        );
        for kind in ["mousePressed", "mouseReleased"] {
            call("Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1}))
                .await
                .unwrap();
        }
        return;
    }
    panic!("no {text:?} on the page");
}
