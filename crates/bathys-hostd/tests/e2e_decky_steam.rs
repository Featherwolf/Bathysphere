// SPDX-License-Identifier: GPL-2.0-or-later
//! End to end, a Decky-style fork that uses Steam through `SteamClient` (`tests/fixtures/e2e/decky-steam`, built
//! with `bathys-plugin build --decky`), run with the real runtime and sandbox and a fake shim link (§7.2): consent
//! shows its Steam write by the reviewed reason; its open tab registers for app lifetime notifications, gets the
//! shim's callback and unregisters when it closes; a press runs the reviewed write, and arguments its rules do not
//! allow are refused before the shim sees them.

mod e2e_support;
mod harness;

use std::time::Duration;

use serde_json::{json, Value};

use bathys_hostd::steam::shim::{FakeShimLink, ShimRequest};
use bathys_hostd::types::ClientKind;
use bathys_proto::shim::ShimCallback;
use e2e_support::{build_fork, install, Pushes};
use harness::Client;

const ID: &str = "io.github.featherwolf.e2e.decky.steam";
const PUSH: Duration = Duration::from_secs(30);

fn nodes(tree: &Value) -> Vec<&Value> {
    let kids = tree["children"].as_array().into_iter().flatten();
    std::iter::once(tree).chain(kids.flat_map(nodes)).collect()
}

fn line<'a>(tree: &'a Value, prefix: &str) -> &'a str {
    nodes(tree).into_iter().filter_map(|n| n["text"].as_str()).find(|t| t.starts_with(prefix)).unwrap_or_default()
}

async fn wait(pushes: &mut Pushes, home: &mut Client, want: &str) -> Value {
    let prefix = want.split_inclusive(": ").next().unwrap_or_default();
    pushes.tree(home, ID, PUSH, want, |t| line(t, prefix) == want).await
}

async fn press(c: &mut Client, inst: &Value, tree: &Value, label: &str) {
    let button = nodes(tree).into_iter().find(|n| n["type"] == "button" && n["label"] == label);
    let handler = button.unwrap_or_else(|| panic!("no button {label} in {tree}"))["onClick"].clone();
    let p = json!({"plugin": ID, "surface": "quickAccessTab", "id": "main", "inst": inst, "handler": handler});
    c.request("ui.event", p).await.unwrap_or_else(|e| panic!("press {label}: {e:?}"));
}

/// The requests of `kind` the shim got, once there are `n` (within 30 s).
async fn shim_got(link: &FakeShimLink, n: usize, kind: fn(&ShimRequest) -> bool) -> Vec<ShimRequest> {
    for _ in 0..600 {
        let got: Vec<ShimRequest> = link.requests().into_iter().filter(&kind).collect();
        if got.len() >= n {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the shim did not get {n} such requests: {:?}", link.requests());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_decky_fork_registers_for_a_steam_callback_and_runs_a_reviewed_write_after_a_press() {
    e2e_support::artifacts();
    let out = tempfile::tempdir().unwrap();
    let fork = build_fork("decky-steam", out.path());
    let link = FakeShimLink::connected();
    link.respond(|_| Ok(Value::Null));
    let shim = link.clone();
    let h = e2e_support::host(None).configure(move |c| c.steam.link_override = Some(shim)).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    let req = install(&mut home, &fork).await;
    let ids: Vec<&str> = req["lines"].as_array().unwrap().iter().map(|l| l["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["source.local", "fork.local", "prompt.can", "steam.apps.read", "steam.shim", "steam.writes"]);
    let writes = req["lines"].as_array().unwrap().iter().find(|l| l["id"] == "steam.writes").unwrap();
    assert_eq!(writes["values"]["changes"], json!(["Change the resolution a game runs at"]));

    // The open tab registers; the shim's callback reaches the plugin's callback.
    let r = home
        .request("surface.open", json!({"plugin": ID, "surface": "quickAccessTab", "id": "main", "ctx": {}}))
        .await
        .unwrap();
    let (inst, tree) = (r["inst"].clone(), r["tree"].clone());
    let is_register = |r: &ShimRequest| matches!(r, ShimRequest::Register { .. });
    let ShimRequest::Register { handle, method, args } = shim_got(&link, 1, is_register).await.remove(0) else {
        unreachable!()
    };
    assert_eq!((method.as_str(), args), ("GameSessions.RegisterForAppLifetimeNotifications", vec![]));
    let n = json!([{"unAppID": 570, "nInstanceID": 7, "bRunning": true}]);
    h.ctx()
        .svc()
        .steam
        .steam_callback(ShimCallback { handles: vec![handle], args: serde_json::from_value(n).unwrap() })
        .await;
    let mut pushes = Pushes::new();
    let tree = if line(&tree, "app: ") == "app: 570 running" {
        tree
    } else {
        wait(&mut pushes, &mut home, "app: 570 running").await
    };

    // A press runs the reviewed write; arguments its rules do not allow never reach the shim.
    press(&mut home, &inst, &tree, "Deck").await;
    let tree = wait(&mut pushes, &mut home, "resolution: 1280x800").await;
    let is_call = |r: &ShimRequest| matches!(r, ShimRequest::Call { .. });
    let calls = shim_got(&link, 1, is_call).await;
    assert_eq!(
        calls,
        [ShimRequest::Call {
            method: "Apps.SetAppResolutionOverride".into(),
            args: vec![json!(570), json!("1280x800")]
        }]
    );
    press(&mut home, &inst, &tree, "Bad").await;
    wait(&mut pushes, &mut home, "resolution: refused: EINVAL").await;
    assert_eq!(link.requests().into_iter().filter(is_call).count(), 1);

    // Closing the tab unregisters.
    home.request("surface.close", json!({"plugin": ID, "surface": "quickAccessTab", "id": "main", "inst": inst}))
        .await
        .unwrap();
    let is_unregister = |r: &ShimRequest| matches!(r, ShimRequest::Unregister { .. });
    assert_eq!(shim_got(&link, 1, is_unregister).await, [ShimRequest::Unregister { handle }]);
    h.shutdown().await;
}
