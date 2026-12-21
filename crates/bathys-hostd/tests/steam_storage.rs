// SPDX-License-Identifier: GPL-2.0-or-later
//! `steam.storage.*` through a real sandbox and fake Steam (§5.3): sizes per app, and a clear that needs a user
//! action and the user's yes in a host dialog naming the games.

mod harness;

use std::fs;
use std::time::Duration;

use bathys_hostd::types::{ClientKind, Permission, PluginId};
use harness::{manifest, Harness, HarnessBuilder};
use serde_json::{json, Value};

const JS: &str = r#"
const b = globalThis.__bathys;
let n = 0;
b.onInvoke(async (m, p) => {
  if (m === "render") return { type: "panel", children: [
    { type: "button", label: "Clean", onClick: "h:1" },
    { type: "slider", label: "S", min: 0, max: 10, step: 1, value: 1, onChange: "h:2" },
  ]};
  if (m === "ui.event") {
    const out = {};
    for (const [k, method, params] of [["usage", "steam.storage.usage", { kind: "compatData" }],
                                       ["clear", "steam.storage.clear", { kind: "compatData", appids: [620] }]]) {
      try { out[k] = { ok: await b.call(method, params) }; } catch (e) { out[k] = { err: e.code }; }
    }
    n++;
    b.log("info", "RESULT" + n + " " + JSON.stringify(out));
  }
  return {};
});
"#;

async fn result_n(h: &Harness, id: &PluginId, n: u32) -> Value {
    let mut c = h.connect(ClientKind::Cli).await;
    let tag = format!("RESULT{n} ");
    for _ in 0..200 {
        let v = c.request("plugin.logs", json!({"id": id, "lines": 500})).await.unwrap();
        for e in v.as_array().unwrap() {
            if let Some(r) = e["msg"].as_str().and_then(|m| m.strip_prefix(&tag)) {
                return serde_json::from_str(r).unwrap();
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the plugin never reported {tag}");
}

/// A press sent without waiting for its answer, which comes after the dialog; the dialog it opens.
async fn ask(home: &mut harness::Client, id: u64, ev: Value) -> bathys_proto::api::Push {
    home.send_text(&json!({"id": id, "op": "ui.event", "p": ev}).to_string()).await;
    home.push_named("dialog.open", Duration::from_secs(5)).await.expect("the host's confirm")
}

#[tokio::test]
async fn a_clear_needs_a_press_and_the_users_yes() {
    let h = HarnessBuilder::new().native_runtime().fake_steam().start().await;
    let data = h.steam.as_ref().unwrap().root.join("steamapps/compatdata");
    fs::create_dir_all(data.join("620/pfx")).unwrap();
    fs::write(data.join("620/pfx/save.dat"), vec![0u8; 1500]).unwrap();
    fs::create_dir_all(data.join("570")).unwrap();
    let m = manifest(
        "io.example.steam.storage",
        json!({"permissions": ["steam.storage"], "contributes": {"panels": [{"id": "main", "title": "Main"}]}}),
    );
    let dir = h.write_plugin("storage", &m, JS, &[]);
    let id = h.install_dir_with(&dir, Some(vec![Permission::SteamStorage]), true).await;
    let mut home = h.connect(ClientKind::Home).await;
    let open = home.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "main", "ctx": {}})).await;
    let inst = open.unwrap()["inst"].as_u64().unwrap();
    let ev = |handler: &str| {
        let mut e = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": handler});
        if handler == "h:2" {
            e["value"] = json!(2);
        }
        e
    };

    // A slider is no user action: nothing is asked, nothing deleted.
    home.request("ui.event", ev("h:2")).await.unwrap();
    let r = result_n(&h, &id, 1).await;
    assert_eq!(r["usage"]["ok"]["apps"], json!([{"appid": 620, "bytes": 1500}, {"appid": 570, "bytes": 0}]));
    assert_eq!(r["clear"]["err"], json!("EPERM"), "{r}");

    // A press asks; No deletes nothing.
    let d = ask(&mut home, 801, ev("h:1")).await;
    assert_eq!(
        (d.p["kind"].clone(), d.p["title"].clone(), d.p["destructive"].clone()),
        (json!("confirm"), json!("Delete game data?"), json!(true))
    );
    let body = d.p["body"].as_str().unwrap();
    assert!(body.contains("1.5 KB") && body.contains("not in Steam Cloud"), "{body}");
    assert_eq!(d.p["lines"].as_array().unwrap().len(), 1, "{}", d.p);
    let dialog = d.p["dialogId"].as_str().unwrap().to_owned();
    home.request("dialog.answer", json!({"dialogId": dialog, "value": false})).await.unwrap();
    let r = result_n(&h, &id, 2).await;
    assert_eq!(r["clear"]["ok"], json!({"appids": [], "bytes": 0}));
    assert!(data.join("620/pfx/save.dat").exists());

    // Yes deletes that game's folder only.
    let d = ask(&mut home, 802, ev("h:1")).await;
    let dialog = d.p["dialogId"].as_str().unwrap().to_owned();
    let yes = json!({"dialogId": dialog, "value": true});
    assert!(home.request("dialog.answer", yes.clone()).await.is_err(), "a yes within the 1 s input delay is refused");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    home.request("dialog.answer", json!({"dialogId": dialog, "value": true})).await.unwrap();
    let r = result_n(&h, &id, 3).await;
    assert_eq!(r["clear"]["ok"], json!({"appids": [620], "bytes": 1500}));
    assert!(!data.join("620").exists() && data.join("570").exists());
    h.shutdown().await;
}
