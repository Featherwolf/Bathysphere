// SPDX-License-Identifier: GPL-2.0-or-later
//! Steam writes and registrations (§7.2) as plugins running in the native `bathys-runtime` see them, with hostd's
//! shim link replaced by a fake one: a registration's handle, `steam.callback` only to the plugins that registered
//! and at most 10 a second each (the rest in order later), `steam.unregister`, the end of a sandbox ending its
//! registrations, a consent from before 1.2.0 covering neither registrations nor writes, and a write only as
//! `steamWrites` allow: after a press or from an open surface, in the background when declared, with its arguments'
//! rules and to an app of the fake Steam that is not Home. A callback that names Home is not delivered, and a
//! registration whose request failed is undone in the shim. Needs `cargo build -p bathys-runtime`.

mod harness;

use std::sync::Arc;
use std::time::Duration;

use bathys_hostd::steam::shim::{FakeShimLink, ShimRequest};
use bathys_hostd::types::{rpc_err, AppId, ClientKind, ErrorCode, PluginId};
use bathys_proto::shim::ShimCallback;
use harness::{manifest, Harness, HarnessBuilder};
use serde_json::{json, Value};

/// A plugin that registers for app lifetime notifications on `register`, logs each callback, unregisters on
/// `unregister`, and makes the write: as the commands `write` and `home` (to Home's app id), and from its panel's button.
const MAIN: &str = r#"
const b = globalThis.__bathys;
let handle;
async function step(name, method, params) {
  let r;
  try { r = { ok: await b.call(method, params) }; } catch (e) { r = { err: e.code }; }
  b.log("info", "STEP " + name + " " + JSON.stringify(r));
  return r;
}
const write = (args) => step("write", "steam.call", { method: "Apps.SetAppResolutionOverride", args });
b.onInvoke(async (m, p) => {
  if (m === "steam.callback") { b.log("info", "CALLBACK " + JSON.stringify(p)); return {}; }
  if (m === "render") return { type: "panel", children: [{ type: "button", label: "Go", onClick: "h:1" }] };
  if (m === "ui.event") { await write([620, "1280x800"]); return {}; }
  if (m !== "command") return {};
  if (p.id === "register") handle = (await step("register", "steam.call", { method: "GameSessions.RegisterForAppLifetimeNotifications" })).ok?.handle;
  if (p.id === "unregister") await step("unregister", "steam.unregister", { handle });
  if (p.id === "write") await write([620, "Native"]);
  if (p.id === "home") await write([70, "Native"]);
  return {};
});
"#;

fn plugin(h: &Harness, id: &str, extra: Value) -> std::path::PathBuf {
    let commands = ["register", "unregister", "write", "home"].map(|c| json!({"id": c, "title": c}));
    let mut m = manifest(
        id,
        json!({"api": "^1.2", "permissions": ["steam.shim", "steam.apps.read"],
        "contributes": {"commands": commands, "panels": [{"id": "main", "title": "Main"}]}}),
    );
    m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    h.write_plugin(id, &m, MAIN, &[])
}

/// The plugin's log lines that start with `prefix`, without it, once there are `n` (within 10 s).
async fn lines(h: &Harness, id: &PluginId, prefix: &str, n: usize) -> Vec<String> {
    let mut c = h.connect(ClientKind::Cli).await;
    let mut got = Vec::new();
    for _ in 0..200 {
        let v = c.request("plugin.logs", json!({"id": id, "lines": 500})).await.unwrap();
        got = v
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["msg"].as_str()?.strip_prefix(prefix).map(str::to_owned))
            .collect();
        if got.len() >= n {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    got
}

async fn run(home: &mut harness::Client, id: &PluginId, command: &str) {
    home.request("command.run", json!({"plugin": id, "id": command})).await.unwrap();
}

fn registered(link: &FakeShimLink) -> Vec<u64> {
    link.requests()
        .into_iter()
        .filter_map(|r| if let ShimRequest::Register { handle, .. } = r { Some(handle) } else { None })
        .collect()
}

fn unregistered(link: &FakeShimLink) -> Vec<u64> {
    link.requests()
        .into_iter()
        .filter_map(|r| if let ShimRequest::Unregister { handle } = r { Some(handle) } else { None })
        .collect()
}

async fn host(link: Arc<FakeShimLink>) -> Harness {
    HarnessBuilder::new()
        .native_runtime()
        .fake_steam()
        .configure(move |c| c.steam.link_override = Some(link))
        .start()
        .await
}

#[tokio::test]
async fn callbacks_reach_the_plugins_that_registered_within_their_rate_until_they_end() {
    let link = FakeShimLink::connected();
    let h = host(link.clone()).await;
    let a = h.install_dir(&plugin(&h, "io.example.reg.a", json!({}))).await;
    let b = h.install_dir(&plugin(&h, "io.example.reg.b", json!({}))).await;
    let quiet = h.install_dir(&plugin(&h, "io.example.reg.quiet", json!({}))).await;
    let mut home = h.connect(ClientKind::Home).await;
    run(&mut home, &a, "register").await;
    run(&mut home, &b, "register").await;
    run(&mut home, &quiet, "write").await;
    let ha = lines(&h, &a, "STEP register ", 1).await;
    let hb = lines(&h, &b, "STEP register ", 1).await;
    let handle = |l: &[String]| serde_json::from_str::<Value>(&l[0]).unwrap()["ok"]["handle"].as_u64().unwrap();
    let (ha, hb) = (handle(&ha), handle(&hb));
    assert_ne!(ha, hb, "each plugin its own handle");
    assert_eq!(registered(&link), [ha, hb], "the shim is asked once per registration");

    // The shim sends a callback for the handles that share it: each plugin gets it with its own handle.
    let steam = h.ctx().svc().steam.clone();
    let args = json!([{"unAppID": 570, "nInstanceID": 1, "bRunning": true, "strToken": "x"}]);
    steam
        .steam_callback(ShimCallback { handles: vec![ha, hb, 9999], args: serde_json::from_value(args).unwrap() })
        .await;
    let got = lines(&h, &a, "CALLBACK ", 1).await;
    let want = json!({"method": "GameSessions.RegisterForAppLifetimeNotifications", "handle": ha,
                      "args": [{"unAppID": 570, "nInstanceID": 1, "bRunning": true}]});
    assert_eq!(serde_json::from_str::<Value>(&got[0]).unwrap(), want, "never-list keys are left out");
    assert_eq!(lines(&h, &b, "CALLBACK ", 1).await.len(), 1);
    // One that names Home is not (§8.3), as an app id or a game id's string.
    steam.note_home_appid(AppId(3_000_000_001));
    steam.steam_callback(ShimCallback { handles: vec![hb], args: vec![json!({"unAppID": 3_000_000_001u32})] }).await;
    steam.steam_callback(ShimCallback { handles: vec![hb], args: vec![json!(1), json!("12884901892328521728")] }).await;

    // At most 10 a second per plugin; the rest wait, in order.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    for i in 0..15 {
        steam.steam_callback(ShimCallback { handles: vec![ha], args: vec![json!(i)] }).await;
    }
    assert_eq!(lines(&h, &a, "CALLBACK ", 11).await.len(), 11);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(lines(&h, &a, "CALLBACK ", 0).await.len(), 11, "10 of the 15 sent within a second");
    let args: Vec<Value> = lines(&h, &a, "CALLBACK ", 16).await[1..]
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["args"][0].clone())
        .collect();
    assert_eq!(args, (0..15).map(|i| json!(i)).collect::<Vec<_>>(), "the other 5 a second later");

    // Unregistering ends one plugin's delivery.
    run(&mut home, &a, "unregister").await;
    assert_eq!(lines(&h, &a, "STEP unregister ", 1).await, [r#"{"ok":{}}"#]);
    assert_eq!(unregistered(&link), [ha]);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    steam.steam_callback(ShimCallback { handles: vec![ha, hb], args: vec![json!("late")] }).await;
    assert_eq!(lines(&h, &b, "CALLBACK ", 2).await.len(), 2, "the callbacks that name Home never came");
    assert_eq!(lines(&h, &a, "CALLBACK ", 17).await.len(), 16, "nothing after unregister");
    assert!(lines(&h, &quiet, "CALLBACK ", 1).await.is_empty(), "only to the plugins that registered");

    // Stopping its sandbox ends the others' (disable stops it).
    home.request("plugin.disable", json!({"id": b})).await.unwrap();
    for _ in 0..100 {
        if unregistered(&link).contains(&hb) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(unregistered(&link), [ha, hb]);
    h.shutdown().await;
}

#[tokio::test]
async fn writes_run_only_as_steam_writes_allow_and_a_consent_before_1_2_covers_none() {
    let link = FakeShimLink::connected();
    link.respond(|_| Ok(Value::Null));
    let h = host(link.clone()).await;
    let writes = json!({"steamWrites": [{"method": "Apps.SetAppResolutionOverride"}]});
    let p = h.install_dir(&plugin(&h, "io.example.write.a", writes)).await;
    let mut home = h.connect(ClientKind::Home).await;
    // A command is no user action for a write, and nothing of the plugin is open.
    run(&mut home, &p, "write").await;
    assert_eq!(lines(&h, &p, "STEP write ", 1).await, [r#"{"err":"EPERM"}"#]);
    // From its open panel, after a press.
    let r =
        home.request("surface.open", json!({"plugin": p, "surface": "panel", "id": "main", "ctx": {}})).await.unwrap();
    let p2 = json!({"plugin": p, "surface": "panel", "id": "main", "inst": r["inst"], "handler": "h:1"});
    home.request("ui.event", p2).await.unwrap();
    assert_eq!(lines(&h, &p, "STEP write ", 2).await[1], r#"{"ok":null}"#);
    let calls: Vec<ShimRequest> =
        link.requests().into_iter().filter(|r| matches!(r, ShimRequest::Call { .. })).collect();
    assert_eq!(
        calls,
        [ShimRequest::Call {
            method: "Apps.SetAppResolutionOverride".into(),
            args: vec![json!(620), json!("1280x800")]
        }]
    );
    // A write declared for the background runs without either.
    let background = json!({"steamWrites": [{"method": "Apps.SetAppResolutionOverride", "background": true}]});
    let bg = h.install_dir(&plugin(&h, "io.example.write.bg", background)).await;
    run(&mut home, &bg, "write").await;
    assert_eq!(lines(&h, &bg, "STEP write ", 1).await, [r#"{"ok":null}"#]);
    // Its app id names an app of this device, never Home (§7.2, §8.3).
    h.ctx().svc().steam.note_home_appid(AppId(70));
    run(&mut home, &bg, "home").await;
    assert_eq!(lines(&h, &bg, "STEP write ", 2).await[1], r#"{"err":"ENOENT"}"#);
    assert_eq!(link.requests().into_iter().filter(|r| matches!(r, ShimRequest::Call { .. })).count(), 2);

    // A consent given before 1.2.0 covers no registration and no write.
    h.ctx().state().update(|d| Ok(d.file.consented_api.remove(&p))).unwrap();
    run(&mut home, &p, "register").await;
    assert_eq!(lines(&h, &p, "STEP register ", 1).await, [r#"{"err":"EPERM"}"#]);
    assert!(registered(&link).is_empty());
    h.shutdown().await;
}

#[tokio::test]
async fn a_registration_whose_request_failed_is_undone_in_the_shim() {
    let link = FakeShimLink::connected();
    link.respond(|r| match r {
        ShimRequest::Register { .. } => Err(rpc_err(ErrorCode::Etimedout, "the shim answered late")),
        _ => Ok(Value::Null),
    });
    let h = host(link.clone()).await;
    let p = h.install_dir(&plugin(&h, "io.example.reg.late", json!({}))).await;
    let mut home = h.connect(ClientKind::Home).await;
    run(&mut home, &p, "register").await;
    assert_eq!(lines(&h, &p, "STEP register ", 1).await, [r#"{"err":"ETIMEDOUT"}"#]);
    for _ in 0..100 {
        if !unregistered(&link).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(unregistered(&link), registered(&link), "the shim may have registered it before the reply was lost");
    h.shutdown().await;
}
