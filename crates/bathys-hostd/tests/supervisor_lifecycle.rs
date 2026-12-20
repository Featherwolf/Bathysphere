// SPDX-License-Identifier: GPL-2.0-or-later
//! The supervisor end to end with the real plugin runtime (the native `bathys-runtime` binary):
//! lazy start, surfaces over the API, `ui.event` and pushed trees, shared instances, modals,
//! ctx re-renders, idle stop, manifest events, `settings.changed`, delivered trees and error
//! cards, stop on disable, safe mode, and fault injection: hung handlers and renders, late
//! replies, a flooding plugin, out-of-memory crashes with backoff and suspension.

mod harness;

use std::time::Duration;

use bathys_hostd::events::{Event, Received};
use bathys_hostd::types::{
    ClientKind, ConnId, DeactivateReason, ErrorCode, FocusCtx, PluginId, Surface, SurfaceKind, SurfaceRef,
};
use bathys_hostd::HostConfig;
use bathys_proto::api::{CommandRunParams, PluginState};
use bathys_proto::rpc::{AppId, HostEvent};
use harness::{assert_code, Client, Harness, HarnessBuilder};
use serde_json::{json, Value};

/// A raw `__bathys` plugin with test behaviours chosen by surface id, handler or command id.
const KITCHEN_JS: &str = r#"
const B = globalThis.__bathys;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let clicks = 0;
const ctxs = {};
function tree(inst) {
  return { type: "panel", title: "Kitchen", children: [
    { type: "text", text: "clicks " + clicks },
    { type: "text", text: "ctx " + JSON.stringify(ctxs[inst] || null) },
    { type: "button", label: "Click", onClick: "h:1" },
    { type: "toggle", label: "T", value: false, onChange: "h:2" },
    { type: "text", text: "Played {}", date: 1795780800 },
    { type: "setting", key: "mode" },
    { type: "image", src: "data:image/png;base64,iVBORw0KGgo=", alt: "" },
    { type: "textField", label: "Token", value: "s3cret", secret: true },
    { type: "button", label: "Busy", onClick: "h:7" },
    { type: "slider", label: "S", min: 0, max: 10, step: 1, value: 1, onChange: "h:8" },
    { type: "button", label: "Ask", onClick: "h:10" },
  ]};
}
B.onInvoke(async (m, p) => {
  switch (m) {
    case "activate": B.log("info", "activate " + JSON.stringify(p.settings)); return {};
    case "deactivate": B.log("info", "deactivate"); return {};
    case "render":
      ctxs[p.inst] = p.ctx;
      if (p.id === "slow") await sleep(700);
      if (p.id === "hang") await new Promise(() => {});
      if (p.id === "huge") return { type: "panel", children: Array.from({ length: 200 }, () => ({ type: "text", text: "x".repeat(4000) })) };
      if (p.id === "bad") return { type: "panel", children: [{ type: "panel" }] };
      return tree(p.inst);
    case "ui.event":
      B.log("info", "ui.event " + p.surface + " " + p.handler + " " + JSON.stringify(p.value === undefined ? null : p.value));
      if (p.handler === "h:1") { clicks++; B.pushTree(p.surface, p.id, tree(p.inst), p.inst); }
      if (p.handler === "h:7") {
        // A modal with a busy (indeterminate) progress bar: `progress.value` is null.
        const busy = { type: "panel", title: "Working", children: [{ type: "progress", label: "Busy", value: null }] };
        const r = await B.call("ui.modal.open", { surface: p.surface, id: p.id, inst: p.inst, tree: busy });
        B.log("info", "busy modal " + JSON.stringify(r));
      }
      if (p.handler === "h:10") await B.call("ui.confirm", { title: "Sure?", body: "b", ok: "OK" }).catch(() => {});
      return {};
    case "surface.closed": B.log("info", "closed " + p.surface + " " + p.id + " " + (p.inst === undefined ? "-" : p.inst)); return {};
    case "event": B.log("info", "event " + p.name + " " + JSON.stringify(p.payload)); return {};
    case "settings.changed": B.log("info", "settings.changed " + p.key + "=" + JSON.stringify(p.value)); return {};
    case "command":
      if (p.id === "hang") await new Promise(() => {});
      if (p.id === "flood-logs") for (let i = 0; i < 500; i++) B.log("info", "flood " + i);
      if (p.id === "flood-trees") for (let i = 1; i <= 300; i++) { clicks = i; for (const k of Object.keys(ctxs)) B.pushTree("panel", "main", tree(+k), +k); }
      if (p.id === "oom") { const a = []; for (;;) a.push(new Array(1 << 20).fill(7)); }
      if (p.id === "throw") throw Object.assign(new Error("nope"), { code: "EBUSY" });
      if (p.id === "log-ctx") B.log("info", "command ctx " + JSON.stringify(p.ctx));
      if (p.id === "log-zone") B.log("info", "zone " + JSON.stringify([B.utcOffsetMin, B.utcOffsets]));
      return {};
  }
  return {};
});
"#;

fn kitchen_manifest(id: &str, background: bool) -> Value {
    harness::manifest(
        id,
        json!({
            "name": "Kitchen",
            "contributes": {
                "panels": [
                    {"id": "main", "title": "Main"}, {"id": "slow", "title": "Slow"}, {"id": "hang", "title": "Hang"},
                    {"id": "huge", "title": "Huge"}, {"id": "bad", "title": "Bad"}
                ],
                "commands": [
                    {"id": "hang", "title": "Hang"}, {"id": "flood-logs", "title": "Logs"}, {"id": "flood-trees", "title": "Trees"},
                    {"id": "oom", "title": "OOM"}, {"id": "throw", "title": "Throw"}, {"id": "log-ctx", "title": "Ctx"},
                    {"id": "log-zone", "title": "Zone"}
                ],
                "background": background
            },
            "events": ["session.resume"],
            "settings": [{"key": "mode", "type": "select", "label": "Mode", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}], "default": "a"}]
        }),
    )
}

fn fast(cfg: &mut HostConfig) {
    let t = &mut cfg.supervisor.timing;
    t.idle_stop = Duration::from_millis(600);
    t.idle_check = Duration::from_millis(50);
    t.backoff = [Duration::from_millis(50), Duration::from_millis(100), Duration::from_millis(150)];
    t.render_timeout = Duration::from_millis(400);
    t.handler_timeout = Duration::from_millis(500);
    t.deactivate_timeout = Duration::from_millis(500);
    t.exit_grace = Duration::from_millis(500);
}

async fn start() -> (Harness, PluginId) {
    let h = HarnessBuilder::new().native_runtime().configure(fast).start().await;
    let dir = h.write_plugin("kitchen", &kitchen_manifest("io.example.sup.kitchen", false), KITCHEN_JS, &[]);
    let id = h.install_dir(&dir).await;
    (h, id)
}

/// The connection id of the newest client that said hello.
fn newest_conn(h: &Harness) -> ConnId {
    h.ctx().clients().list().iter().filter(|c| c.kind.is_some()).map(|c| c.conn).max().expect("a client")
}

async fn open(c: &mut Client, id: &PluginId, surface: &str) -> (u64, Value) {
    let v =
        c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": surface, "ctx": {}})).await.unwrap();
    (v["inst"].as_u64().unwrap(), v["tree"].clone())
}

fn texts(tree: &Value) -> Vec<String> {
    tree["children"]
        .as_array()
        .map(|c| c.iter().filter_map(|n| n["text"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

async fn logs(h: &Harness, id: &PluginId) -> Vec<String> {
    h.ctx().svc().supervisor.logs(id, Some(2000)).unwrap().into_iter().map(|e| e.msg).collect()
}

async fn wait_log(h: &Harness, id: &PluginId, needle: &str) -> Vec<String> {
    for _ in 0..200 {
        let l = logs(h, id).await;
        if l.iter().any(|m| m.contains(needle)) {
            return l;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no log line containing {needle:?}: {:#?}", logs(h, id).await);
}

async fn wait_state(h: &Harness, id: &PluginId, want: PluginState) {
    for _ in 0..200 {
        if h.ctx().svc().supervisor.status(id).state == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("state {:?}, wanted {want:?}", h.ctx().svc().supervisor.status(id).state);
}

#[tokio::test]
async fn open_click_push_close() {
    let (h, id) = start().await;
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Stopped, "lazy: nothing runs yet");
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, tree) = open(&mut c, &id, "main").await;
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Running);
    let t = texts(&tree);
    assert_eq!(t[0], "clicks 0");
    assert_eq!(t[1], "ctx {}", "panels get the {{appid?}} ctx");
    assert_eq!(t[2], "Played Nov 27, 2026", "date formatted by hostd in the init locale (UTC in tests)");
    let img = &tree["children"][6]["src"];
    assert!(img.as_str().unwrap().starts_with("data-sha256:"), "{img}");
    assert_eq!(tree["children"][7]["value"], json!("s3cret"), "Home gets secret values (only shim-l3 does not)");
    let sup = h.ctx().svc().supervisor.clone();
    let r = img.as_str().unwrap();
    assert!(sup.delivered_media(&id, r));
    assert_eq!(
        sup.delivered_data_url(&id, r.trim_start_matches("data-sha256:")).as_deref(),
        Some("data:image/png;base64,iVBORw0KGgo=")
    );
    let r#ref = SurfaceRef { plugin: id.clone(), surface: Surface::Panel, id: "main".into(), inst: Some(inst) };
    assert!(sup.is_open(&r#ref));
    assert!(sup.has_open_surface(&id) && sup.has_home_or_overlay_surface(&id));

    // A click: the plugin pushes a new tree.
    let ev = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:1"});
    c.request("ui.event", ev.clone()).await.unwrap();
    let p = c.push_named("surface.tree", Duration::from_secs(5)).await.expect("pushed tree");
    assert_eq!(p.p["inst"], json!(inst));
    assert_eq!(texts(&p.p["tree"])[0], "clicks 1");
    // Handler and value checks; another connection may not use this instance.
    let mut bad = ev.clone();
    bad["handler"] = json!("h:77");
    assert_code(c.request("ui.event", bad).await, ErrorCode::Einval);
    let mut val = ev.clone();
    val["value"] = json!(1);
    assert_code(c.request("ui.event", val).await, ErrorCode::Einval);
    let tog = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:2", "value": true});
    c.request("ui.event", tog).await.unwrap();
    let mut other = h.connect(ClientKind::Web).await;
    assert_code(other.request("ui.event", ev.clone()).await, ErrorCode::Eperm);
    assert_code(
        other.request("surface.close", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst})).await,
        ErrorCode::Eperm,
    );
    // ui.setting: the key must be in the delivered tree.
    let set = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "key": "mode", "value": "b"});
    c.request("ui.setting", set).await.unwrap();
    wait_log(&h, &id, "settings.changed mode=\"b\"").await;
    let nope = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "key": "nope", "value": "b"});
    assert_code(c.request("ui.setting", nope).await, ErrorCode::Einval);

    c.request("surface.close", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst})).await.unwrap();
    let l = wait_log(&h, &id, &format!("closed panel main {inst}")).await;
    assert!(l.iter().any(|m| m == "ui.event panel h:1 null"), "{l:?}");
    assert!(l.iter().any(|m| m == "ui.event panel h:2 true"), "{l:?}");
    assert!(!sup.is_open(&r#ref) && !sup.has_open_surface(&id));
    assert!(!sup.delivered_media(&id, r), "media is served only while delivered");
    assert_code(c.request("ui.event", ev).await, ErrorCode::Eperm);
    // Unknown surfaces and plugins.
    assert_code(
        c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "zzz", "ctx": {}})).await,
        ErrorCode::Enoent,
    );
    assert_code(
        c.request(
            "surface.open",
            json!({"plugin": "io.example.not.installed", "surface": "panel", "id": "main", "ctx": {}}),
        )
        .await,
        ErrorCode::Enoent,
    );
    h.shutdown().await;
}

#[tokio::test]
async fn instances_are_shared_and_close_after_the_last_connection() {
    let (h, id) = start().await;
    let mut a = h.connect(ClientKind::Home).await;
    let mut b = h.connect(ClientKind::Overlay).await;
    let (ia, _) = open(&mut a, &id, "main").await;
    let (ib, tb) = open(&mut b, &id, "main").await;
    assert_eq!(ia, ib, "one instance per (plugin, surface, id)");
    assert_eq!(texts(&tb)[0], "clicks 0", "a joiner gets the latest tree");
    a.request("ui.event", json!({"plugin": id, "surface": "panel", "id": "main", "inst": ia, "handler": "h:1"}))
        .await
        .unwrap();
    for c in [&mut a, &mut b] {
        let p = c.push_named("surface.tree", Duration::from_secs(5)).await.expect("both connections get the tree");
        assert_eq!(texts(&p.p["tree"])[0], "clicks 1");
    }
    // b may click a handler of the tree it received.
    b.request("ui.event", json!({"plugin": id, "surface": "panel", "id": "main", "inst": ia, "handler": "h:1"}))
        .await
        .unwrap();
    a.request("surface.close", json!({"plugin": id, "surface": "panel", "id": "main", "inst": ia})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!logs(&h, &id).await.iter().any(|m| m.starts_with("closed ")), "b still shows it");
    // b goes away without closing: the instance closes with it.
    drop(b);
    wait_log(&h, &id, &format!("closed panel main {ia}")).await;
    // A new opener gets a new instance.
    let (ic, _) = open(&mut a, &id, "main").await;
    assert!(ic > ia);
    h.shutdown().await;
}

#[tokio::test]
async fn idle_stop_and_lazy_restart() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, _) = open(&mut c, &id, "main").await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Running, "an open surface keeps it running");
    c.request("surface.close", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst})).await.unwrap();
    wait_state(&h, &id, PluginState::Stopped).await;
    // The state reads Stopped as soon as the stop begins; `deactivate` is answered after that.
    let l = wait_log(&h, &id, "deactivate").await;
    assert!(l.iter().any(|m| m == "deactivate"), "a clean stop deactivates: {l:?}");
    assert!(l.iter().any(|m| m == "stopping: idle"), "{l:?}");
    assert!(!l.iter().any(|m| m.starts_with("crash ")), "{l:?}");
    let (inst2, tree) = open(&mut c, &id, "main").await;
    assert!(inst2 > inst, "inst is never reused");
    assert_eq!(texts(&tree)[0], "clicks 0", "a fresh run");
    h.shutdown().await;
}

#[tokio::test]
async fn hung_render_and_handlers_time_out_without_a_crash() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    assert_code(
        c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "hang", "ctx": {}})).await,
        ErrorCode::Etimedout,
    );
    assert_code(c.request("command.run", json!({"plugin": id, "id": "hang"})).await, ErrorCode::Etimedout);
    // A slow render (700 ms against 400 ms) times out, then its reply arrives late.
    assert_code(
        c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "slow", "ctx": {}})).await,
        ErrorCode::Etimedout,
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    let list = c.request("plugins.list", json!({})).await.unwrap();
    assert_eq!(list[0]["lateReplies"], json!(1), "{list}");
    assert_eq!(list[0]["state"], json!("running"), "timeouts are not crashes");
    // A rejected handler's code reaches the requester.
    assert_code(c.request("command.run", json!({"plugin": id, "id": "throw"})).await, ErrorCode::Ebusy);
    let (_, tree) = open(&mut c, &id, "main").await;
    assert_eq!(texts(&tree)[0], "clicks 0", "the plugin still works");
    let l = logs(&h, &id).await;
    assert!(l.iter().any(|m| m.contains("`render` timed out")), "{l:?}");
    assert!(!l.iter().any(|m| m.starts_with("crash ")), "{l:?}");
    h.shutdown().await;
}

#[tokio::test]
async fn invalid_and_oversized_trees_draw_error_cards() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (_, huge) = open(&mut c, &id, "huge").await;
    assert_eq!(huge["title"], json!("Kitchen"));
    assert_eq!(huge["children"][0], json!({"type": "badge", "text": "Error", "tone": "bad"}));
    assert!(texts(&huge)[1].contains("at most 524288 allowed"), "{huge}");
    let (_, bad) = open(&mut c, &id, "bad").await;
    assert!(texts(&bad)[1].contains("/children/0"), "the first error's pointer: {bad}");
    let l = logs(&h, &id).await;
    assert!(l.iter().filter(|m| m.starts_with("invalid UI tree")).count() >= 2, "{l:?}");
    h.shutdown().await;
}

#[tokio::test]
async fn flooding_plugin_is_rate_limited() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, _) = open(&mut c, &id, "main").await;
    c.request("command.run", json!({"plugin": id, "id": "flood-logs"})).await.unwrap();
    // 300 trees as fast as the plugin can push them.
    let t0 = std::time::Instant::now();
    c.request("command.run", json!({"plugin": id, "id": "flood-trees"})).await.unwrap();
    let mut got = Vec::new();
    while let Some(p) = c.push_named("surface.tree", Duration::from_millis(1500)).await {
        got.push((t0.elapsed(), texts(&p.p["tree"])[0].clone()));
        if got.last().is_some_and(|(_, t)| t == "clicks 300") {
            break;
        }
    }
    assert_eq!(got.last().map(|g| g.1.as_str()), Some("clicks 300"), "latest wins: {got:?}");
    assert!(got.len() <= 25, "at most 10 trees per second reach a renderer: {} pushes", got.len());
    let first_second = got.iter().filter(|(t, _)| *t < Duration::from_millis(900)).count();
    assert!(first_second <= 10, "{first_second} trees in under a second");
    // The log keeps 50 lines per second and records the rest as dropped.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    c.request(
        "ui.event",
        json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:2", "value": false}),
    )
    .await
    .unwrap();
    let l = wait_log(&h, &id, "log lines dropped").await;
    let kept = l.iter().filter(|m| m.starts_with("flood ")).count();
    assert!(kept <= 50 && kept > 0, "{kept} flood lines kept");
    assert!(l.iter().any(|m| m == &format!("{} log lines dropped (at most 50 per second)", 500 - kept)), "{l:?}");
    h.shutdown().await;
}

#[tokio::test]
async fn crashes_restart_open_surfaces_then_suspend() {
    let (h, id) = start().await;
    let mut sub = h.ctx().subscribe("test");
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, _) = open(&mut c, &id, "main").await;
    c.request("ui.event", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:1"}))
        .await
        .unwrap();
    c.push_named("surface.tree", Duration::from_secs(5)).await.unwrap();
    for n in 1..=4 {
        // Out of memory kills the runtime: a crash. The open surface shows a restart card, then
        // the re-rendered tree of the new run, with the same inst.
        assert_code(c.request("command.run", json!({"plugin": id, "id": "oom"})).await, ErrorCode::Eplugin);
        let mut saw_card = false;
        let mut back = None;
        while let Some(p) = c.push_named("surface.tree", Duration::from_secs(10)).await {
            assert_eq!(p.p["inst"], json!(inst));
            let t = &p.p["tree"];
            if t["children"][0]["type"] == "callout" {
                saw_card = true;
            } else {
                back = Some(texts(t));
                break;
            }
        }
        assert!(saw_card, "crash {n}: restart card");
        assert_eq!(back.unwrap()[0], "clicks 0", "crash {n}: re-rendered by the new run");
        let l = logs(&h, &id).await;
        assert!(l.iter().any(|m| m.starts_with(&format!("crash {n} "))), "{l:?}");
        assert!(l.iter().any(|m| m.contains("out of memory")), "{l:?}");
    }
    assert_code(c.request("command.run", json!({"plugin": id, "id": "oom"})).await, ErrorCode::Eplugin);
    wait_state(&h, &id, PluginState::Suspended).await;
    let toast = c.push_named("toast", Duration::from_secs(5)).await.expect("the user is told");
    assert_eq!(toast.p["title"], json!("Stopped after repeated crashes"));
    let state: Value = serde_json::from_slice(&std::fs::read(h.paths.state_file()).unwrap()).unwrap();
    assert_eq!(state["suspended"], json!([id]), "persisted");
    assert_code(
        c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "main", "ctx": {}})).await,
        ErrorCode::Eperm,
    );
    let mut deactivated = false;
    while let Some(r) = sub.try_recv() {
        if let Received::Event(Event::PluginDeactivated { plugin, reason: DeactivateReason::CrashSuspended }) = r {
            deactivated |= plugin == id;
        }
    }
    assert!(deactivated, "PluginDeactivated(CrashSuspended) emitted");
    // The user enables it again.
    h.ctx().svc().supervisor.clear_suspension(&id).await;
    let (_, tree) = open(&mut c, &id, "main").await;
    assert_eq!(texts(&tree)[0], "clicks 0");
    h.shutdown().await;
}

#[tokio::test]
async fn crash_looping_background_plugin_is_suspended() {
    let h = HarnessBuilder::new().native_runtime().configure(fast).start().await;
    let js = "const a = []; for (;;) a.push(new Array(1 << 20).fill(1));";
    let dir = h.write_plugin("loop", &kitchen_manifest("io.example.sup.loop", true), js, &[]);
    let id = h.install_dir(&dir).await;
    // Installing it emitted PluginsChanged: background plugins start, crash, restart with backoff.
    wait_state(&h, &id, PluginState::Suspended).await;
    let l = logs(&h, &id).await;
    for n in 1..=5 {
        assert!(l.iter().any(|m| m.starts_with(&format!("crash {n} "))), "crash {n}: {l:?}");
    }
    assert!(l.iter().any(|m| m == "suspended after repeated crashes"), "{l:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        !l.iter().any(|m| m.starts_with("crash 6 ")) && !logs(&h, &id).await.iter().any(|m| m.starts_with("crash 6 ")),
        "no restarts after suspension"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn background_plugin_starts_and_stays() {
    let h = HarnessBuilder::new().native_runtime().configure(fast).start().await;
    let dir = h.write_plugin("bg", &kitchen_manifest("io.example.sup.bg", true), KITCHEN_JS, &[]);
    let id = h.install_dir(&dir).await;
    wait_state(&h, &id, PluginState::Running).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Running, "background plugins never idle-stop");
    h.shutdown().await;
}

#[tokio::test]
async fn manifest_events_start_the_sandbox_and_subscriptions_do_not() {
    let (h, id) = start().await;
    h.ctx().emit(Event::Plugin(HostEvent::SessionSuspend));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Stopped, "not in manifest events: no start");
    h.ctx().emit(Event::Plugin(HostEvent::SessionResume));
    let l = wait_log(&h, &id, "event session.resume {}").await;
    assert!(l.iter().any(|m| m.starts_with("activate ")), "{l:?}");
    // Now running: a runtime subscription delivers too; the others do not.
    h.ctx().svc().supervisor.set_subscriptions(&id, vec!["session.suspend".into()]).unwrap();
    h.ctx().emit(Event::Plugin(HostEvent::SessionSuspend));
    h.ctx().emit(Event::Plugin(HostEvent::OverlayShown));
    wait_log(&h, &id, "event session.suspend {}").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!logs(&h, &id).await.iter().any(|m| m.contains("overlay.shown")));
    // steam.apps.running needs steam.apps.read, which this plugin does not have.
    h.ctx().emit(Event::Plugin(HostEvent::AppsRunning { appids: vec![AppId(440)] }));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!logs(&h, &id).await.iter().any(|m| m.contains("steam.apps.running")));
    h.shutdown().await;
}

#[tokio::test]
async fn focus_changes_rerender_open_panels() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, _) = open(&mut c, &id, "main").await;
    h.ctx().emit(Event::FocusChanged { ctx: FocusCtx { appid: Some(AppId(440)) } });
    h.ctx().emit(Event::FocusChanged { ctx: FocusCtx { appid: Some(AppId(570)) } });
    let p = c.push_named("surface.tree", Duration::from_secs(5)).await.expect("re-rendered");
    assert_eq!(p.p["inst"], json!(inst));
    assert_eq!(texts(&p.p["tree"])[1], r#"ctx {"appid":570}"#, "debounced: only the latest ctx renders");
    assert!(c.push_named("surface.tree", Duration::from_millis(500)).await.is_none(), "one render for both changes");
    h.shutdown().await;
}

#[tokio::test]
async fn modals_dialog_targets_and_paused_timeouts() {
    let (h, id) = start().await;
    let mut web = h.connect(ClientKind::Web).await;
    let (inst, _) = open(&mut web, &id, "main").await;
    let web_conn = newest_conn(&h);
    let sup = h.ctx().svc().supervisor.clone();
    // A route page opens in Home or the overlay, never in the web UI (§5.6): none is open yet.
    assert_code(sup.route_targets(&id, "big").map(|v| json!(v.len())), ErrorCode::Ebusy);
    let mut home = h.connect(ClientKind::Home).await;
    let (_, _) = open(&mut home, &id, "main").await;
    let home_conn = newest_conn(&h);
    use bathys_hostd::supervisor::DialogTarget;
    assert_eq!(sup.dialog_target(&id, DialogTarget::AnyRenderer), Some(home_conn), "the most recent opener");
    web.request(
        "ui.event",
        json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:2", "value": true}),
    )
    .await
    .unwrap();
    assert_eq!(sup.dialog_target(&id, DialogTarget::AnyRenderer), Some(web_conn), "the most recent interaction");
    assert_eq!(sup.dialog_target(&id, DialogTarget::HomeOrOverlay), Some(home_conn), "hardware confirms only in Home");
    assert_eq!(sup.route_targets(&id, "big").unwrap(), vec![home_conn], "pages from the web open in Home");

    let parent = SurfaceRef { plugin: id.clone(), surface: Surface::Panel, id: "main".into(), inst: Some(inst) };
    let modal_tree =
        json!({"type": "panel", "title": "Sure?", "children": [{"type": "button", "label": "OK", "onClick": "h:9"}]});
    let mid = sup.open_modal(&parent, modal_tree.clone()).await.unwrap();
    assert_eq!(mid, "m:1");
    assert_code(sup.open_modal(&parent, modal_tree).await.map(Value::from), ErrorCode::Ebusy);
    let p = web
        .push_named("modal.open", Duration::from_secs(5))
        .await
        .expect("modal on the parent's most recent connection");
    assert_eq!(p.p["modalId"], json!("m:1"));
    assert_eq!(p.p["inst"], json!(inst));
    assert_eq!(p.p["pluginName"], json!("Kitchen"));
    assert_eq!(
        sup.dialog_target(&id, DialogTarget::AnyRenderer),
        Some(web_conn),
        "a dialog over a modal goes to its connection"
    );
    // A modal ui.event from its connection only.
    let mev = json!({"plugin": id, "surface": "modal", "id": "m:1", "handler": "h:9"});
    assert_code(home.request("ui.event", mev.clone()).await, ErrorCode::Eperm);
    web.request("ui.event", mev).await.unwrap();
    wait_log(&h, &id, "ui.event modal h:9 null").await;

    // While the modal is open, a hung command's 500 ms clock does not run.
    let sup2 = sup.clone();
    let id2 = id.clone();
    let cmd = tokio::spawn(async move {
        let t0 = std::time::Instant::now();
        let r = sup2
            .run_command(ConnId(home_conn.0), &CommandRunParams { plugin: id2, id: "hang".into(), ctx: None })
            .await;
        (r, t0.elapsed())
    });
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!cmd.is_finished(), "paused while the modal is open");
    sup.close_modal(&id, "m:1").await.unwrap();
    let (r, took) = cmd.await.unwrap();
    assert_eq!(r.unwrap_err().code, ErrorCode::Etimedout);
    assert!(took >= Duration::from_millis(1600), "{took:?}");
    web.push_named("modal.closed", Duration::from_secs(5)).await.expect("modal.closed");
    wait_log(&h, &id, "closed modal m:1 -").await;
    sup.close_modal(&id, "m:1").await.expect("an already closed modal is fine");
    assert_eq!(sup.close_modal(&id, "m:2").await.unwrap_err().code, ErrorCode::Einval, "never issued");
    assert_eq!(sup.close_modal(&id, "m:01").await.unwrap_err().code, ErrorCode::Einval);
    h.shutdown().await;
}

/// §5.3: no modal opens while a host dialog of the plugin is open (`EBUSY`), so the dialog stays on top.
#[tokio::test]
async fn no_modal_opens_while_a_host_dialog_of_the_plugin_is_open() {
    let (h, id) = start().await;
    let mut web = h.connect(ClientKind::Web).await;
    let (inst, _) = open(&mut web, &id, "main").await;
    let sup = h.ctx().svc().supervisor.clone();
    let parent = SurfaceRef { plugin: id.clone(), surface: Surface::Panel, id: "main".into(), inst: Some(inst) };
    let modal_tree = json!({"type": "panel", "title": "Sure?", "children": [{"type": "text", "text": "x"}]});
    let ask = json!({"id": 900, "op": "ui.event", "p": {"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:10"}});
    web.send_text(&ask.to_string()).await;
    let d = web.push_named("dialog.open", Duration::from_secs(5)).await.expect("the host dialog");
    assert_code(sup.open_modal(&parent, modal_tree.clone()).await.map(Value::from), ErrorCode::Ebusy);
    web.request("dialog.answer", json!({"dialogId": d.p["dialogId"], "value": false})).await.unwrap();
    let after = sup.open_modal(&parent, modal_tree).await.map(Value::from);
    assert!(after.as_ref().map_or_else(|e| e.code != ErrorCode::Ebusy, |_| true), "{after:?}");
    h.shutdown().await;
}

/// §5.3: a modal the user dismissed opens again only after a user activation: they closed it (also by the id of one the
/// plugin had just closed), closed its parent, or their connection went. The plugin's own close and a slider's change
/// change nothing.
#[tokio::test]
async fn a_modal_the_user_closed_opens_again_only_after_a_press() {
    let (h, id) = start().await;
    let mut web = h.connect(ClientKind::Web).await;
    let (inst, _) = open(&mut web, &id, "main").await;
    let sup = h.ctx().svc().supervisor.clone();
    let parent = |inst| SurfaceRef { plugin: id.clone(), surface: Surface::Panel, id: "main".into(), inst: Some(inst) };
    let tree = json!({"type": "panel", "title": "Again", "children": []});
    let ev = |inst: u64, handler: &str, value: Option<Value>| {
        let mut e = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": handler});
        if let Some(v) = value {
            e["value"] = v;
        }
        e
    };
    let m1 = sup.open_modal(&parent(inst), tree.clone()).await.unwrap();
    sup.close_modal(&id, &m1).await.unwrap();
    let m2 = sup.open_modal(&parent(inst), tree.clone()).await.expect("the plugin's own close does not count");
    sup.close_modal(&id, &m2).await.unwrap();
    let b = json!({"plugin": id, "surface": "modal", "id": m2});
    assert_code(web.request("surface.close", b).await, ErrorCode::Eperm);
    assert_code(sup.open_modal(&parent(inst), tree.clone()).await.map(Value::from), ErrorCode::Eperm);
    web.request("ui.event", ev(inst, "h:8", Some(json!(3)))).await.unwrap();
    assert_code(sup.open_modal(&parent(inst), tree.clone()).await.map(Value::from), ErrorCode::Eperm);
    web.request("ui.event", ev(inst, "h:1", None)).await.unwrap();
    let m3 = sup.open_modal(&parent(inst), tree.clone()).await.expect("a press lets it open again");
    web.request("surface.close", json!({"plugin": id, "surface": "modal", "id": m3})).await.unwrap();
    assert_code(sup.open_modal(&parent(inst), tree.clone()).await.map(Value::from), ErrorCode::Eperm);
    web.request("ui.event", ev(inst, "h:1", None)).await.unwrap();
    sup.open_modal(&parent(inst), tree.clone()).await.unwrap();
    // Its parent closed under it.
    web.request("surface.close", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst})).await.unwrap();
    let (inst, _) = open(&mut web, &id, "main").await;
    assert_code(sup.open_modal(&parent(inst), tree.clone()).await.map(Value::from), ErrorCode::Eperm);
    web.request("ui.event", ev(inst, "h:1", None)).await.unwrap();
    let m = sup.open_modal(&parent(inst), tree.clone()).await.unwrap();
    // The connection that showed it went.
    let mut home = h.connect(ClientKind::Home).await;
    let (inst2, _) = open(&mut home, &id, "main").await;
    drop(web);
    let modal = SurfaceRef { plugin: id.clone(), surface: Surface::Modal, id: m, inst: None };
    for _ in 0..500 {
        if !sup.is_open(&modal) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_code(sup.open_modal(&parent(inst2), tree).await.map(Value::from), ErrorCode::Eperm);
    h.shutdown().await;
}

/// §5.3: a crash with the plugin's confirm open dismisses nothing (the restarted run opens a modal without a press);
/// the user closing its last surface with the confirm open does.
#[tokio::test]
async fn a_dialog_a_crash_closes_is_not_dismissed() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, _) = open(&mut c, &id, "main").await;
    let sup = h.ctx().svc().supervisor.clone();
    let parent = |inst| SurfaceRef { plugin: id.clone(), surface: Surface::Panel, id: "main".into(), inst: Some(inst) };
    let tree = json!({"type": "panel", "title": "Again", "children": []});
    let ask = |n: u64, inst: u64| {
        json!({"id": n, "op": "ui.event", "p": {"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:10"}})
            .to_string()
    };
    c.send_text(&ask(900, inst)).await;
    c.push_named("dialog.open", Duration::from_secs(5)).await.expect("its confirm");
    let oom = CommandRunParams { plugin: id.clone(), id: "oom".into(), ctx: None };
    assert_code(sup.run_command(newest_conn(&h), &oom).await.map(|()| Value::Null), ErrorCode::Eplugin);
    while let Some(p) = c.push_named("surface.tree", Duration::from_secs(10)).await {
        if p.p["tree"]["children"][0]["type"] != "callout" {
            break;
        }
    }
    let m = sup.open_modal(&parent(inst), tree.clone()).await.expect("a crash dismisses nothing");
    sup.close_modal(&id, &m).await.unwrap();
    c.send_text(&ask(901, inst)).await;
    c.push_named("dialog.open", Duration::from_secs(5)).await.expect("its confirm");
    c.request("surface.close", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst})).await.unwrap();
    let (inst, _) = open(&mut c, &id, "main").await;
    assert_code(sup.open_modal(&parent(inst), tree).await.map(Value::from), ErrorCode::Eperm);
    h.shutdown().await;
}

/// §5.3: a press counts from when hostd takes it, not once the plugin's run is there to receive it, so a dismissal
/// after it holds while the run restarts.
#[tokio::test]
async fn a_press_before_a_dismissal_does_not_lift_it() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, _) = open(&mut c, &id, "main").await;
    let (sup, conn) = (h.ctx().svc().supervisor.clone(), newest_conn(&h));
    let parent = SurfaceRef { plugin: id.clone(), surface: Surface::Panel, id: "main".into(), inst: Some(inst) };
    let tree = json!({"type": "panel", "title": "Again", "children": []});
    let m = sup.open_modal(&parent, tree.clone()).await.unwrap();
    sup.close_modal(&id, &m).await.unwrap();
    // A crash: the run restarts after its backoff, and the press on the panel's last tree waits for it.
    assert_code(c.request("command.run", json!({"plugin": id, "id": "oom"})).await, ErrorCode::Eplugin);
    let press: bathys_proto::api::UiEventParams =
        serde_json::from_value(json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:1"}))
            .unwrap();
    let pressing = tokio::spawn({
        let sup = sup.clone();
        async move { sup.ui_event(conn, &press).await }
    });
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!pressing.is_finished(), "still waiting for the run");
    // B by the modal's id, after the press: a dismissal.
    assert_code(c.request("surface.close", json!({"plugin": id, "surface": "modal", "id": m})).await, ErrorCode::Eperm);
    pressing.await.unwrap().unwrap();
    assert_code(sup.open_modal(&parent, tree).await.map(Value::from), ErrorCode::Eperm);
    h.shutdown().await;
}

#[tokio::test]
async fn stop_plugin_closes_surfaces_with_a_card() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, _) = open(&mut c, &id, "main").await;
    h.ctx().svc().supervisor.stop_plugin(&id, DeactivateReason::Disabled).await;
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Stopped);
    let p = c.push_named("surface.tree", Duration::from_secs(5)).await.expect("final card");
    assert_eq!(p.p["tree"]["children"][0]["text"], json!("Kitchen was turned off."));
    assert_code(
        c.request("ui.event", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:1"}))
            .await,
        ErrorCode::Eperm,
    );
    // Disabling through state + registry: the registry no longer lets it run.
    h.ctx()
        .state()
        .update(|d| {
            d.set_enabled(&id, false);
            Ok(())
        })
        .unwrap();
    h.ctx().svc().registry.reload().await.unwrap();
    assert_code(
        c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "main", "ctx": {}})).await,
        ErrorCode::Eperm,
    );
    h.shutdown().await;
}

#[tokio::test]
async fn disabling_a_running_plugin_stops_it() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    open(&mut c, &id, "main").await;
    h.ctx()
        .state()
        .update(|d| {
            d.set_enabled(&id, false);
            Ok(())
        })
        .unwrap();
    h.ctx().svc().registry.reload().await.unwrap();
    // PluginsChanged → the supervisor re-checks running plugins (fail closed).
    wait_state(&h, &id, PluginState::Stopped).await;
    let p = c.push_named("surface.tree", Duration::from_secs(5)).await.expect("final card");
    assert_eq!(p.p["tree"]["children"][0]["text"], json!("Kitchen was turned off."));
    h.shutdown().await;
}

#[tokio::test]
async fn commands_get_the_focus_ctx_and_logs_are_served() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Cli).await;
    c.request("command.run", json!({"plugin": id, "id": "log-ctx"})).await.unwrap();
    wait_log(&h, &id, "command ctx {}").await;
    assert_code(c.request("command.run", json!({"plugin": id, "id": "nope"})).await, ErrorCode::Enoent);
    let v = c.request("plugin.logs", json!({"id": id, "lines": 3})).await.unwrap();
    assert!(v.as_array().unwrap().len() <= 3);
    assert!(v[0]["ts"].as_u64().is_some() && v[0]["level"].is_string());
    assert_code(c.request("plugin.logs", json!({"id": "io.example.not.here"})).await, ErrorCode::Enoent);
    // Logs survive a host restart.
    let (_, root) = h.stop().await;
    let h2 = HarnessBuilder::reuse(root).native_runtime().configure(fast).start().await;
    let l = logs(&h2, &id).await;
    assert!(l.iter().any(|m| m == "command ctx {}"), "{l:?}");
    h2.shutdown().await;
}

/// §5.6: a page opened by a menu entry or command, with none of the plugin open, opens where that was chosen.
#[tokio::test]
async fn a_page_opens_where_a_command_ran_with_nothing_of_the_plugin_open() {
    let (h, id) = start().await;
    let sup = h.ctx().svc().supervisor.clone();
    let mut home = h.connect(ClientKind::Home).await;
    assert_code(sup.route_targets(&id, "big").map(|v| json!(v.len())), ErrorCode::Einval);
    home.request("command.run", json!({"plugin": id, "id": "log-ctx"})).await.unwrap();
    let home_conn = newest_conn(&h);
    assert_eq!(sup.route_targets(&id, "big").unwrap(), vec![home_conn]);
    // Open in another window: still where it was chosen last.
    let mut overlay = h.connect(ClientKind::Overlay).await;
    let _ = open(&mut overlay, &id, "main").await;
    assert_eq!(sup.route_targets(&id, "big").unwrap(), vec![newest_conn(&h)]);
    home.request("command.run", json!({"plugin": id, "id": "log-ctx"})).await.unwrap();
    assert_eq!(sup.route_targets(&id, "big").unwrap(), vec![home_conn]);
    drop(overlay);
    drop(home);
    for _ in 0..100 {
        if sup.route_targets(&id, "big").is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_code(sup.route_targets(&id, "big").map(|v| json!(v.len())), ErrorCode::Einval);
    h.shutdown().await;
}

#[tokio::test]
async fn safe_mode_runs_no_plugin() {
    let h = HarnessBuilder::new().native_runtime().configure(fast).safe_mode().start().await;
    let id = h
        .install_dir(&h.write_plugin("kitchen", &kitchen_manifest("io.example.sup.safe", true), KITCHEN_JS, &[]))
        .await;
    let mut c = h.connect(ClientKind::Home).await;
    assert_code(
        c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "main", "ctx": {}})).await,
        ErrorCode::Eperm,
    );
    h.ctx().emit(Event::Plugin(HostEvent::SessionResume));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.ctx().svc().supervisor.status(&id).state, PluginState::Stopped, "not even background or events");
    h.shutdown().await;
}

#[test]
fn surface_kind_names_match() {
    // Guard for the json! literals above.
    assert_eq!(SurfaceKind::Panel.as_str(), "panel");
}

/// NULL-IN-TREES-PROTO: `progress.value: null` (a busy bar) is valid wherever a tree travels.
/// A plugin's `ui.modal.open` with one is accepted (proto's `NullRule::Tree`) and the
/// `modal.open` push delivers it unchanged.
#[tokio::test]
async fn a_modal_with_a_busy_progress_bar_is_accepted_and_delivered() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, tree) = open(&mut c, &id, "main").await;
    assert_eq!(tree["children"][8]["onClick"], json!("h:7"));
    let ev = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:7"});
    c.request("ui.event", ev).await.unwrap();
    let p = c.push_named("modal.open", Duration::from_secs(5)).await.expect("the modal is pushed");
    let bar = &p.p["tree"]["children"][0];
    assert_eq!(bar["type"], json!("progress"));
    assert!(bar.get("value").is_some_and(Value::is_null), "the busy bar keeps value null: {bar}");
    let l = wait_log(&h, &id, "busy modal").await;
    assert!(l.iter().any(|m| m == "busy modal {\"modalId\":\"m:1\"}"), "{l:?}");
    // The push is a valid modal.open push as clients decode it.
    bathys_proto::api::check_push(&p).expect("a valid modal.open push");
    h.shutdown().await;
}

/// §6.2 `setting`: after `plugin.settings.set` from another client (or `ui.setting`), hostd
/// delivers the newest tree of every open instance showing that key again, with the new value.
#[tokio::test]
async fn a_setting_change_redelivers_trees_that_show_it() {
    let (h, id) = start().await;
    let mut c = h.connect(ClientKind::Home).await;
    let (inst, tree) = open(&mut c, &id, "main").await;
    assert_eq!(tree["children"][5]["key"], json!("mode"));
    assert_eq!(tree["children"][5]["value"], json!("a"), "the default");
    let mut cli = h.connect(ClientKind::Cli).await;
    cli.request("plugin.settings.set", json!({"id": id, "key": "mode", "value": "b"})).await.unwrap();
    let p = c.push_named("surface.tree", Duration::from_secs(5)).await.expect("re-delivered");
    assert_eq!(p.p["inst"], json!(inst));
    assert_eq!(p.p["tree"]["children"][5]["value"], json!("b"));
    assert_eq!(p.p["tree"]["children"][5]["control"], json!("select"));
    let set = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "key": "mode", "value": "a"});
    c.request("ui.setting", set).await.unwrap();
    let p = c.push_named("surface.tree", Duration::from_secs(5)).await.expect("re-delivered after ui.setting");
    assert_eq!(p.p["tree"]["children"][5]["value"], json!("a"));
    h.shutdown().await;
}

async fn open_one(c: &mut Client, (id, panel): &(PluginId, String)) -> Result<Value, bathys_hostd::types::RpcError> {
    c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": panel, "ctx": {}})).await
}

/// §8.2 `surface.open`: one connection shows at most 64 surface instances; the 65th is `EBUSY`,
/// joining one it shows is fine, other connections are not affected, closing one makes room.
#[tokio::test]
async fn a_connection_shows_at_most_64_surfaces() {
    const PANEL_JS: &str = r#"
const B = globalThis.__bathys;
B.onInvoke(async (m) => (m === "render" ? { type: "panel", children: [{ type: "text", text: "p" }] } : {}));
"#;
    let h = HarnessBuilder::new().native_runtime().configure(fast).start().await;
    let per = bathys_proto::manifest::MAX_CONTRIBUTIONS_PER_KIND;
    let cap = bathys_hostd::supervisor::surfaces::MAX_INSTANCES_PER_CONN;
    let mut targets = Vec::new();
    for n in 0..cap.div_ceil(per) + 1 {
        let panels: Vec<Value> = (0..per).map(|i| json!({"id": format!("p{i}"), "title": format!("P{i}")})).collect();
        let m = harness::manifest(&format!("io.example.sup.many{n}"), json!({"contributes": {"panels": panels}}));
        let id = h.install_dir(&h.write_plugin(&format!("many{n}"), &m, PANEL_JS, &[])).await;
        targets.extend((0..per).map(|i| (id.clone(), format!("p{i}"))));
    }
    let mut c = h.connect(ClientKind::Home).await;
    let mut first = None;
    for t in &targets[..cap] {
        let v = open_one(&mut c, t).await.unwrap_or_else(|e| panic!("{t:?}: {e:?}"));
        first.get_or_insert(v["inst"].as_u64().unwrap());
    }
    let e = assert_code(open_one(&mut c, &targets[cap]).await, ErrorCode::Ebusy);
    assert!(e.message.contains("64"), "{e:?}");
    open_one(&mut c, &targets[0]).await.expect("joining an instance it shows");
    let mut other = h.connect(ClientKind::Web).await;
    open_one(&mut other, &targets[cap]).await.expect("another connection has its own cap");
    let (id0, p0) = &targets[0];
    c.request("surface.close", json!({"plugin": id0, "surface": "panel", "id": p0, "inst": first.unwrap()}))
        .await
        .unwrap();
    open_one(&mut c, &targets[cap]).await.expect("closing one makes room");
    h.shutdown().await;
}

/// §5.2: hostd follows the device's time zone (here `TZ`; on a device `/etc/localtime`), and a change reaches the
/// running plugin as `zone`: `__bathys.utcOffsetMin` and `utcOffsets` from then on.
#[tokio::test]
async fn a_time_zone_change_reaches_the_running_plugin() {
    std::env::set_var("TZ", "UTC0");
    let h = HarnessBuilder::new()
        .native_runtime()
        .configure(|c| {
            fast(c);
            c.supervisor.time_zone = None;
            c.supervisor.timing.zone_check = Duration::from_millis(50);
        })
        .start()
        .await;
    let dir = h.write_plugin("kitchen", &kitchen_manifest("io.example.sup.zone", false), KITCHEN_JS, &[]);
    let id = h.install_dir(&dir).await;
    let mut c = h.connect(ClientKind::Home).await;
    c.request("command.run", json!({"plugin": id, "id": "log-zone"})).await.unwrap();
    wait_log(&h, &id, "zone [0,null]").await;
    std::env::set_var("TZ", "EST5");
    tokio::time::sleep(Duration::from_millis(300)).await;
    c.request("command.run", json!({"plugin": id, "id": "log-zone"})).await.unwrap();
    wait_log(&h, &id, "zone [-300,null]").await;
    std::env::remove_var("TZ");
    h.shutdown().await;
}
