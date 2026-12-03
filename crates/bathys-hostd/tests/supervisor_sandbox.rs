// SPDX-License-Identifier: GPL-2.0-or-later
//! The supervisor with the real sandbox (§5.1): `runtime.wasm` in `bathys-sandbox` with bwrap,
//! Landlock and seccomp (no cgroup scope in tests). Main flows (lazy start, surface, `ui.event`,
//! pushed tree, close, idle stop, isolation in health) and the sandbox's own fault handling: a
//! runaway loop traps after 2 s and counts as a crash, and the open surface comes back. Without a
//! scope, hostd itself ends a plugin that keeps a core busy (D-NO-CGROUP-CPU).

mod harness;

use std::sync::Arc;
use std::time::Duration;

use bathys_hostd::launcher::SandboxLauncher;
use bathys_hostd::types::{ClientKind, ConnId, ErrorCode, PluginId};
use bathys_hostd::HostConfig;
use bathys_proto::api::{CommandRunParams, PluginState};
use harness::{Client, Harness, HarnessBuilder};
use serde_json::{json, Value};

const PLUGIN_JS: &str = r#"
const B = globalThis.__bathys;
let clicks = 0;
const tree = () => ({ type: "panel", title: "Boxed", children: [
  { type: "text", text: "clicks " + clicks },
  { type: "button", label: "Click", onClick: "h:1" },
  { type: "text", number: 1234.5 },
]});
B.onInvoke(async (m, p) => {
  if (m === "render") return tree();
  if (m === "ui.event") { clicks++; B.pushTree(p.surface, p.id, tree(), p.inst); return {}; }
  if (m === "surface.closed") { B.log("info", "closed " + p.inst); return {}; }
  if (m === "command" && p.id === "spin") { for (;;) {} }
  if (m === "command" && p.id === "noop") { return {}; }
  if (m === "command" && p.id === "hog") {
    // Turn after turn of 300 ms, each well under the watchdog's 2 s: a core kept busy.
    const burn = () => { const end = Date.now() + 300; while (Date.now() < end) {} setTimeout(burn, 0); };
    setTimeout(burn, 0);
    return {};
  }
  if (m === "deactivate") { B.log("info", "deactivate"); }
  return {};
});
"#;

fn fast(cfg: &mut HostConfig) {
    let t = &mut cfg.supervisor.timing;
    t.idle_stop = Duration::from_millis(800);
    t.idle_check = Duration::from_millis(50);
    t.backoff = [Duration::from_millis(100); 3];
    // The first launch precompiles runtime.wasm; later ones map the cached module.
    t.ready_timeout = Duration::from_secs(60);
    t.render_timeout = Duration::from_secs(10);
    t.handler_timeout = Duration::from_secs(10);
}

async fn start() -> (Harness, PluginId) {
    start_with(|_| {}).await
}

async fn start_with(tune: impl FnOnce(&mut HostConfig) + Send + 'static) -> (Harness, PluginId) {
    // One precompiled runtime.wasm for every test of this binary (compiling it with a debug
    // build of wasmtime takes a while).
    let cache = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("supervisor-sandbox-modules");
    let h = HarnessBuilder::new()
        .configure(move |cfg| {
            let files = harness::sandbox_files(&cache);
            let opts = bathys_sandbox::SpawnOptions { scope: Arc::new(bathys_sandbox::NoScope), ..Default::default() };
            cfg.supervisor.launcher = Arc::new(SandboxLauncher::with_options(files, opts).expect("sandbox launcher"));
            fast(cfg);
            tune(cfg);
        })
        .start()
        .await;
    let m = harness::manifest(
        "io.example.sup.boxed",
        json!({"name": "Boxed", "contributes": {"panels": [{"id": "main", "title": "Main"}], "commands": [{"id": "spin", "title": "Spin"}, {"id": "noop", "title": "Noop"}, {"id": "hog", "title": "Hog"}]}}),
    );
    let id = h.install_dir(&h.write_plugin("boxed", &m, PLUGIN_JS, &[])).await;
    (h, id)
}

/// Start the sandbox once outside the API's request timeout (the first start may precompile
/// runtime.wasm); `false` (with a note) when this machine has no usable sandbox.
async fn warm_up(h: &Harness, id: &PluginId) -> bool {
    let p = CommandRunParams { plugin: id.clone(), id: "noop".into(), ctx: None };
    let r = tokio::time::timeout(Duration::from_secs(300), h.ctx().svc().supervisor.run_command(ConnId(0), &p))
        .await
        .expect("the sandbox starts in time");
    match r {
        Ok(()) => true,
        Err(e) if e.code == ErrorCode::Enotsup => {
            assert!(
                !harness::sandbox_required(),
                "no sandbox isolation here ({}) and BATHYS_TEST_REQUIRE_SANDBOX=1",
                e.message
            );
            eprintln!("SKIP: no sandbox isolation on this machine: {}", e.message);
            false
        }
        Err(e) => panic!("first start failed: {e:?}: {:?}", h.ctx().svc().supervisor.logs(id, None)),
    }
}

/// Open the panel, or `None` (with a note) when this machine has no usable sandbox.
async fn open(c: &mut Client, id: &PluginId) -> Option<(u64, Value)> {
    match c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "main", "ctx": {}})).await {
        Ok(v) => Some((v["inst"].as_u64().unwrap(), v["tree"].clone())),
        Err(e) if e.code == ErrorCode::Enotsup => {
            assert!(
                !harness::sandbox_required(),
                "no sandbox isolation here ({}) and BATHYS_TEST_REQUIRE_SANDBOX=1",
                e.message
            );
            eprintln!("SKIP: no sandbox isolation on this machine: {}", e.message);
            None
        }
        Err(e) => panic!("surface.open failed: {e:?}"),
    }
}

fn texts(tree: &Value) -> Vec<String> {
    tree["children"].as_array().unwrap().iter().filter_map(|n| n["text"].as_str().map(str::to_owned)).collect()
}

async fn logs(h: &Harness, id: &PluginId) -> Vec<String> {
    h.ctx().svc().supervisor.logs(id, Some(500)).unwrap().into_iter().map(|e| e.msg).collect()
}

#[tokio::test]
async fn sandboxed_plugin_main_flow() {
    let (h, id) = start().await;
    if !warm_up(&h, &id).await {
        h.shutdown().await;
        return;
    }
    let mut c = h.connect(ClientKind::Home).await;
    let Some((inst, tree)) = open(&mut c, &id).await else {
        h.shutdown().await;
        return;
    };
    assert_eq!(texts(&tree), ["clicks 0", "1,234.5"]);
    let iso = h.ctx().svc().supervisor.last_isolation().expect("isolation recorded");
    assert!(iso.seccomp, "{iso:?}");
    let health = c.request("health", json!({})).await.unwrap();
    assert_eq!(health["isolation"]["seccomp"], json!(true), "{health}");

    c.request("ui.event", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:1"}))
        .await
        .unwrap();
    let p = c.push_named("surface.tree", Duration::from_secs(20)).await.expect("pushed tree");
    assert_eq!(texts(&p.p["tree"])[0], "clicks 1");

    c.request("surface.close", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst})).await.unwrap();
    for _ in 0..200 {
        if h.ctx().svc().supervisor.status(&id).state == PluginState::Stopped {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Stopped, "idle stop");
    // The state reads Stopped as soon as the stop begins; `deactivate` is answered after that.
    let mut l = logs(&h, &id).await;
    for _ in 0..200 {
        if l.iter().any(|m| m == "deactivate") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        l = logs(&h, &id).await;
    }
    assert!(l.iter().any(|m| m == &format!("closed {inst}")), "{l:?}");
    assert!(l.iter().any(|m| m == "deactivate"), "{l:?}");
    assert!(!l.iter().any(|m| m.starts_with("crash ")), "{l:?}");
    h.shutdown().await;
}

#[tokio::test]
async fn runaway_plugin_traps_and_comes_back() {
    let (h, id) = start().await;
    if !warm_up(&h, &id).await {
        h.shutdown().await;
        return;
    }
    let mut c = h.connect(ClientKind::Home).await;
    let Some((inst, _)) = open(&mut c, &id).await else {
        h.shutdown().await;
        return;
    };
    // An endless loop: the sandbox's watchdog traps it after 2 s of wasm without blocking.
    let e = c.request("command.run", json!({"plugin": id, "id": "spin"})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eplugin, "{e:?}");
    let mut l = logs(&h, &id).await;
    for _ in 0..200 {
        if l.iter().any(|m| m.starts_with("crash 1 ")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        l = logs(&h, &id).await;
    }
    let crash = l.iter().find(|m| m.starts_with("crash 1 ")).unwrap_or_else(|| panic!("{l:?}"));
    assert!(crash.contains("trap: runaway"), "classified from BATHYS-TRAP: {crash}");
    // The open surface is re-rendered by the restarted sandbox.
    let mut back = None;
    while let Some(p) = c.push_named("surface.tree", Duration::from_secs(30)).await {
        if p.p["tree"]["children"][0]["type"] != "callout" {
            back = Some(p);
            break;
        }
    }
    let back = back.expect("re-rendered after the restart");
    assert_eq!(back.p["inst"], json!(inst));
    assert_eq!(texts(&back.p["tree"])[0], "clicks 0");
    h.shutdown().await;
}

/// D-NO-CGROUP-CPU: these sandboxes run without a cgroup scope, so nothing caps their CPU share
/// but hostd. A plugin that keeps a core busy turn after turn (each turn far under the watchdog's
/// 2 s) is ended once it used more than the scope's 50% of a core over the window (shortened to
/// 3 s here), and that counts as a crash. A plugin that only answers stays.
#[tokio::test]
async fn without_a_scope_hostd_ends_a_plugin_that_keeps_a_core_busy() {
    let (h, id) = start_with(|cfg| {
        cfg.supervisor.timing.cpu_window = Duration::from_secs(3);
        cfg.supervisor.timing.cpu_check = Duration::from_millis(200);
    })
    .await;
    if !warm_up(&h, &id).await {
        h.shutdown().await;
        return;
    }
    let iso = h.ctx().svc().supervisor.last_isolation().expect("isolation recorded");
    assert!(!iso.cgroup, "{iso:?}");
    // An open panel keeps the plugin running; answering it for longer than the window is fine.
    let mut c = h.connect(ClientKind::Home).await;
    let Some((inst, _)) = open(&mut c, &id).await else {
        h.shutdown().await;
        return;
    };
    for _ in 0..8 {
        c.request("ui.event", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:1"}))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Running);
    let l = logs(&h, &id).await;
    assert!(!l.iter().any(|m| m.starts_with("crash ")), "{l:?}");

    let hog = CommandRunParams { plugin: id.clone(), id: "hog".into(), ctx: None };
    h.ctx().svc().supervisor.run_command(ConnId(0), &hog).await.expect("hog started");
    let mut l = logs(&h, &id).await;
    for _ in 0..300 {
        if l.iter().any(|m| m.starts_with("crash 1 ")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        l = logs(&h, &id).await;
    }
    let crash = l.iter().find(|m| m.starts_with("crash 1 ")).unwrap_or_else(|| panic!("{l:?}"));
    assert!(crash.contains("of CPU time in"), "{crash}");
    assert!(crash.contains("more than the 50% of one core a cgroup scope (CPUQuota) would allow"), "{crash}");
    h.shutdown().await;
}
