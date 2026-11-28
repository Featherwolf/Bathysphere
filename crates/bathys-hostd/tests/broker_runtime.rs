// SPDX-License-Identifier: GPL-2.0-or-later
//! The broker end to end: a plugin running in the native `bathys-runtime` calls the core
//! methods through the real supervisor (§5.2 `call` lines) and reports what it got in its log.
//! Covers the dispatcher's static gate, storage, secrets, files, assets, settings, toasts and the
//! activation rule as a plugin sees them. Needs `cargo build -p bathys-runtime`.

mod harness;

use std::time::Duration;

use bathys_hostd::types::{ClientKind, Permission, PluginId};
use harness::{manifest, Harness, HarnessBuilder};
use serde_json::{json, Value};

const MAIN: &str = r#"
const b = globalThis.__bathys;
const out = {};
async function step(name, method, params) {
  try { out[name] = { ok: await b.call(method, params) }; }
  catch (e) { out[name] = { err: e.code }; }
}
b.onInvoke(async (m, p) => {
  if (m !== "command") return {};
  await step("info", "plugin.info", {});
  await step("settings", "settings.get", {});
  await step("set", "storage.set", { key: "notes", value: { n: [1, 2, 3], s: "é" } });
  await step("get", "storage.get", { key: "notes" });
  await step("keys", "storage.keys", {});
  await step("secretSet", "secrets.set", { key: "token", value: "s3cret-value" });
  await step("secretGet", "secrets.get", { key: "token" });
  await step("write", "fs.write", { path: "dir/a.txt", data: "hello files" });
  await step("read", "fs.read", { path: "dir/a.txt", offset: 6 });
  await step("list", "fs.list", { path: "dir" });
  await step("traversal", "fs.read", { path: "../storage.json" });
  await step("asset", "plugin.asset.read", { path: "assets/hello.txt" });
  await step("assetDenied", "plugin.asset.read", { path: "main.js" });
  await step("toast", "toasts.show", { title: "Hi" });
  await step("clipboard", "clipboard.write", { text: "x" });
  await step("unknown", "nope.method", {});
  await step("badParams", "storage.get", { key: "k", extra: 1 });
  await step("notGranted", "net.fetch", { url: "https://api.example.com/" });
  b.log("info", "RESULT " + JSON.stringify(out));
  return {};
});
"#;

async fn result(h: &Harness, id: &PluginId) -> Value {
    let mut c = h.connect(ClientKind::Cli).await;
    for _ in 0..200 {
        let v = c.request("plugin.logs", json!({"id": id, "lines": 500})).await.unwrap();
        for e in v.as_array().unwrap() {
            if let Some(r) = e["msg"].as_str().and_then(|m| m.strip_prefix("RESULT ")) {
                return serde_json::from_str(r).unwrap();
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the plugin never reported");
}

#[tokio::test]
async fn a_plugin_uses_the_core_methods_through_the_runtime() {
    let h = HarnessBuilder::new().native_runtime().start().await;
    let m = manifest(
        "io.example.broker.e2e",
        json!({
            "permissions": ["storage", "secrets", "files.plugin", "notifications", "clipboard.write", "network"],
            "network": ["api.example.com"],
            "settings": [{"key": "mode", "type": "select", "label": "Mode", "options": [{"value": "a", "label": "A"}], "default": "a"}],
            "contributes": {"commands": [{"id": "go", "title": "Go"}]}
        }),
    );
    let dir = h.write_plugin("e2e", &m, MAIN, &[("assets/hello.txt", b"asset text")]);
    // Everything requested is granted except network.
    let granted = vec![
        Permission::Storage,
        Permission::Secrets,
        Permission::FilesPlugin,
        Permission::Notifications,
        Permission::ClipboardWrite,
    ];
    let id = h.install_dir_with(&dir, Some(granted), true).await;
    let mut home = h.connect(ClientKind::Home).await;
    home.request("command.run", json!({"plugin": id, "id": "go"})).await.unwrap();
    let r = result(&h, &id).await;

    assert_eq!(r["info"]["ok"]["id"], json!("io.example.broker.e2e"));
    assert_eq!(r["info"]["ok"]["dataDir"], json!("(virtual)"));
    assert_eq!(r["settings"]["ok"], json!({"mode": "a"}));
    assert_eq!(r["set"]["ok"], json!({}));
    assert_eq!(r["get"]["ok"], json!({"n": [1, 2, 3], "s": "é"}));
    assert_eq!(r["keys"]["ok"], json!(["notes"]));
    assert_eq!(r["secretGet"]["ok"], json!("s3cret-value"));
    assert_eq!(r["read"]["ok"], json!("files"));
    assert_eq!(r["list"]["ok"], json!([{"name": "a.txt", "dir": false, "size": 11}]));
    assert_eq!(r["traversal"]["err"], json!("EINVAL"));
    assert_eq!(r["asset"]["ok"], json!("asset text"));
    assert_eq!(r["assetDenied"]["err"], json!("EPERM"));
    assert_eq!(r["toast"]["ok"], json!({}));
    assert_eq!(r["clipboard"]["err"], json!("EPERM"), "a command is no activation for clipboard.write");
    assert_eq!(r["unknown"]["err"], json!("EINVAL"));
    assert_eq!(r["badParams"]["err"], json!("EINVAL"));
    assert_eq!(r["notGranted"]["err"], json!("EPERM"));

    let toast = home.push_named("toast", Duration::from_secs(5)).await.expect("toast push");
    assert_eq!(toast.p["title"], json!("Hi"));
    assert_eq!(toast.p["pluginName"], json!("Test Plugin"));

    // The secret is sealed on disk; the value appears in no log.
    let paths = h.ctx().paths().clone();
    let raw = std::fs::read(paths.plugin_secrets_file(&id)).unwrap();
    assert!(!raw.windows(6).any(|w| w == b"s3cret"));
    let hostd_log = std::fs::read_to_string(paths.hostd_log_file()).unwrap_or_default();
    assert!(!hostd_log.contains("s3cret-value"), "hostd never logs secret values");
    h.shutdown().await;
}

/// A panel with a rich-text link and a slider. Every `ui.event` (the slider: no user
/// activation) makes the plugin try the activation-gated methods it holds and report.
const LINK_JS: &str = r#"
const b = globalThis.__bathys;
let n = 0;
b.onInvoke(async (m, p) => {
  if (m === "render") return { type: "panel", children: [
    { type: "richText", html: '<p><a href="https://example.com/docs">Docs</a></p>' },
    { type: "slider", label: "S", min: 0, max: 10, step: 1, value: 1, onChange: "h:1" },
  ]};
  if (m === "ui.event") {
    const out = {};
    for (const [k, method, params] of [["clipboard", "clipboard.write", { text: "x" }],
                                       ["openUrl", "ui.openUrl", { url: "https://example.com/other" }]]) {
      try { out[k] = { ok: await b.call(method, params) }; } catch (e) { out[k] = { err: e.code }; }
    }
    n++;
    b.log("info", "RESULT" + n + " " + JSON.stringify(out));
    return {};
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

/// Attack on the activation rule (§5.3): one `link.open` press is the activation of its own
/// `ui.openUrl` flow. It must not leave a second activation behind that the plugin could spend
/// on `clipboard.write`, another `ui.openUrl` or `steam.apps.launch` without a user action.
#[tokio::test]
async fn a_link_press_is_spent_on_its_own_sheet() {
    let h = HarnessBuilder::new().native_runtime().start().await;
    let m = manifest(
        "io.example.broker.link",
        json!({
            "permissions": ["ui.openUrl", "clipboard.write"],
            "contributes": {"panels": [{"id": "main", "title": "Main"}]}
        }),
    );
    let dir = h.write_plugin("link", &m, LINK_JS, &[]);
    let id = h.install_dir_with(&dir, Some(vec![Permission::UiOpenUrl, Permission::ClipboardWrite]), true).await;
    let mut home = h.connect(ClientKind::Home).await;
    let open = home.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "main", "ctx": {}})).await;
    let open = open.unwrap();
    let inst = open["inst"].as_u64().unwrap();
    let text = open["tree"].to_string();
    assert!(text.contains("https://example.com/docs"), "the link is in the delivered doc: {text}");

    // Baseline: the slider is no activation.
    let ev = json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": "h:1", "value": 2});
    home.request("ui.event", ev.clone()).await.unwrap();
    let r = result_n(&h, &id, 1).await;
    assert_eq!(r["clipboard"]["err"], json!("EPERM"), "{r}");
    assert_eq!(r["openUrl"]["err"], json!("EPERM"), "{r}");

    // Press the link, close its sheet, then move the slider again.
    home.send_text(
        &json!({"id": 700, "op": "link.open", "p": {"plugin": id, "surface": "panel", "id": "main", "inst": inst,
            "href": "https://example.com/docs"}})
        .to_string(),
    )
    .await;
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("the openUrl sheet");
    assert_eq!(d.p["kind"], json!("openUrl"));
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    home.request("dialog.answer", json!({"dialogId": dialog_id, "value": false})).await.unwrap();
    assert_eq!(home.response(700).await.unwrap(), json!({"opened": false}));
    home.request("ui.event", ev).await.unwrap();
    let r = result_n(&h, &id, 2).await;
    assert_eq!(r["clipboard"]["err"], json!("EPERM"), "the link press was already spent: {r}");
    assert_eq!(r["openUrl"]["err"], json!("EPERM"), "{r}");
    h.shutdown().await;
}
