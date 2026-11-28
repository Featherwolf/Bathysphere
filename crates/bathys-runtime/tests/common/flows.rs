// SPDX-License-Identifier: MIT
//! Conformance flows shared by the native (tests/sdk.rs) and wasm (tests/wasm.rs) runs: each
//! takes the function that spawns a runtime on a package directory.

use std::sync::{Arc, Mutex};

use bathys_proto::manifest::Surface;
use bathys_proto::rpc::{ErrorCode, LogLevel, Outcome};
use serde_json::{json, Map, Value};
use tempfile::TempDir;

use super::*;

pub fn text_of(tree: &Value) -> String {
    find_type(tree, "text").and_then(|t| t["text"].as_str()).unwrap_or_default().to_owned()
}

pub fn text_by_key(tree: &Value, key: &str) -> String {
    find_key(tree, key).and_then(|t| t["text"].as_str()).unwrap_or_else(|| panic!("no text {key} in {tree}")).to_owned()
}

pub fn storage(h: &mut Host, initial: Value) -> Arc<Mutex<Map<String, Value>>> {
    let store = Arc::new(Mutex::new(initial.as_object().cloned().unwrap_or_default()));
    let s = store.clone();
    h.respond("storage.get", move |p| {
        Outcome::Ok(s.lock().unwrap().get(p["key"].as_str().unwrap()).cloned().unwrap_or(Value::Null))
    });
    let s = store.clone();
    h.respond("storage.set", move |p| {
        s.lock().unwrap().insert(p["key"].as_str().unwrap().to_owned(), p["value"].clone());
        Outcome::Ok(json!({}))
    });
    let s = store.clone();
    h.respond("storage.delete", move |p| {
        s.lock().unwrap().remove(p["key"].as_str().unwrap());
        Outcome::Ok(json!({}))
    });
    store
}

/// packages/sdk/test/sandbox.test.ts, "a bundled plugin works in a context with only the
/// runtime's globals", against the real runtime instead of a Node vm context.
pub fn sdk_sandbox_test_expectations(spawn: &dyn Fn(TempDir) -> Host) {
    let mut h = spawn(fixture_plugin("sdk-sample-plugin"));
    let manifest = json!({
        "manifestVersion": 1,
        "id": "io.github.test.counter",
        "name": "Counter",
        "version": "1.0.0",
        "description": "d",
        "authors": ["test"],
        "license": "MIT",
        "api": "^1.0",
        "main": "main.js",
        "contributes": {
            "panels": [{ "id": "main", "title": "Counter" }],
            "gamePageSections": [{ "id": "notes", "title": "Notes" }],
            "commands": [{ "id": "reset", "title": "Reset" }]
        },
        "permissions": ["storage", "notifications", "steam.apps.read"]
    });
    let stored = storage(&mut h, json!({ "count": 2 }));
    h.respond_value("events.subscribe", json!({}));
    h.respond_value("toasts.show", json!({}));
    h.send(&init_msg(&manifest, json!({})));
    h.wait_ready();
    h.sync();
    let subscribes: Vec<&Value> = h.calls.iter().filter(|c| c.m == "events.subscribe").map(|c| &c.p).collect();
    assert_eq!(subscribes, vec![&json!({ "names": ["app.started"] })]);
    assert_eq!(h.logs_at(LogLevel::Warn), Vec::<String>::new());

    h.invoke_ok("activate", json!({ "settings": {} }));
    let tree = h.invoke_ok("render", json!({ "surface": "panel", "id": "main", "ctx": {} }));
    assert_eq!(tree["title"], json!("Counter"));
    assert_eq!(text_of(&tree), "Count: 2");

    let click = find_type(&tree, "button").unwrap()["onClick"].clone();
    h.invoke_ok("ui.event", json!({ "surface": "panel", "id": "main", "handler": click }));
    h.sync();
    assert_eq!(stored.lock().unwrap()["count"], json!(3));
    assert_eq!(text_of(&h.pushes.last().unwrap().tree), "Count: 3");

    let toggle = find_type(&h.pushes.last().unwrap().tree, "toggle").unwrap()["onChange"].clone();
    h.invoke_ok("ui.event", json!({ "surface": "panel", "id": "main", "handler": toggle, "value": true }));
    h.sync();
    assert_eq!(find_type(&h.pushes.last().unwrap().tree, "toggle").unwrap()["value"], json!(true));

    h.invoke_ok("event", json!({ "name": "app.started", "payload": { "appid": 730 } }));
    h.sync();
    let toasts: Vec<&Value> = h.calls.iter().filter(|c| c.m == "toasts.show").map(|c| &c.p).collect();
    assert_eq!(toasts, vec![&json!({ "title": "Started 730" })]);
    let section =
        h.invoke_ok("render", json!({ "surface": "gamePageSection", "id": "notes", "ctx": { "appid": 730 } }));
    assert_eq!(
        section,
        json!({ "type": "panel", "title": "App 730", "children": [{ "type": "text", "text": "last started 730" }] })
    );

    h.invoke_ok("command", json!({ "id": "reset", "ctx": {} }));
    h.sync();
    assert!(!stored.lock().unwrap().contains_key("count"));
    let panel = h.pushes.iter().rev().find(|p| p.surface == Surface::Panel).unwrap();
    assert_eq!(text_of(&panel.tree), "Count: 0");

    let e = h.invoke_err("render", json!({ "surface": "panel", "id": "missing", "ctx": {} }));
    assert_eq!(e.code, ErrorCode::Einval);
    assert!(h.problems().is_empty(), "{:?}", h.problems());
    h.shutdown();
}

pub fn read_json(rel: &str) -> Value {
    let p = repo_root().join(rel);
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

/// packages/sdk/scripts/gen-fixtures.mjs replayed through the runtime: same manifest, layers,
/// results, renders (with their `inst`s), UI event and broker calls; same trees, same calls.
pub fn sdk_fixture_conformance(spawn: &dyn Fn(TempDir) -> Host) {
    let mut h = spawn(fixture_plugin("sdk-fixtures"));
    let manifest = read_json("schemas/fixtures/sdk-sample-manifest.json");
    let m = bathys_proto::Manifest::parse(&manifest.to_string()).expect("sdk-sample-manifest.json");
    let tree_ctx = m.tree_context();
    // The generator's results: the shared file, with the SDK's fallbacks for what it lacks.
    let mut results =
        read_json("packages/sdk/scripts/fixtures/results-fallback.json")["results"].as_object().unwrap().clone();
    results.extend(read_json("schemas/fixtures/broker/results.json")["results"].as_object().unwrap().clone());
    for (m, v) in results {
        h.respond_value(&m, v);
    }
    h.auto_inst = false;
    let mut init = bathys_proto::rpc::HostToRuntime::init(
        m,
        "en",
        bathys_proto::layers::LayerFlags { l0: true, l1: true, l2: true, l3: false },
        Map::new(),
    );
    if let bathys_proto::rpc::HostToRuntime::Init(i) = &mut init {
        i.steam_language = Some("english".into());
    }
    h.send(&init);
    h.wait_ready();
    h.invoke_ok("activate", json!({ "settings": { "showPlaytime": true, "fontSize": 14 } }));

    let renders = h.invoke_ok("test.renders", json!({}));
    let renders = renders.as_array().expect("RENDERS");
    assert!(renders.len() >= 10, "{renders:?}");
    let mut qam = None;
    let mut phase_a = None;
    for r in renders {
        let (name, surface, id, inst, ctx) = (r[0].as_str().unwrap(), &r[1], &r[2], &r[3], &r[4]);
        let tree = h.invoke_ok("render", json!({ "surface": surface, "id": id, "inst": inst, "ctx": ctx }));
        let want = read_json(&format!("schemas/fixtures/ui-trees/sdk-generated/{name}.json"));
        assert_eq!(tree, want, "tree {name} differs from the SDK's Node rendering");
        // The host validates every tree with bathys-proto against the plugin's manifest.
        bathys_proto::ui::validate_tree_with(&tree, &tree_ctx).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        match name {
            "quick-access-tab" => qam = Some((tree, inst.as_u64().unwrap())),
            "phase-a" => phase_a = Some((surface.clone(), id.clone(), inst.clone())),
            _ => {}
        }
    }
    let (qam, qam_inst) = qam.expect("quick-access-tab render");
    let tabs = find_key(&qam, "tabs").expect("tabs node")["onChange"].clone();
    h.pushes.clear();
    h.invoke_ok(
        "ui.event",
        json!({ "surface": "quickAccessTab", "id": "performance", "inst": qam_inst, "handler": tabs, "value": "gpu" }),
    );
    h.sync();
    let pushed = h
        .pushes
        .iter()
        .find(|p| p.surface == Surface::QuickAccessTab && p.id == "performance" && p.inst == Some(qam_inst))
        .expect("pushed tab");
    assert_eq!(
        pushed.tree,
        read_json("schemas/fixtures/ui-trees/sdk-generated/quick-access-tab-after-tab-change.json")
    );

    h.calls.clear();
    let (surface, id, inst) = phase_a.expect("phase-a render");
    h.invoke_ok("test.exerciseHost", json!({ "surface": surface, "id": id, "inst": inst }));
    let got: Vec<Value> = h.calls.iter().map(|c| json!({ "m": c.m, "p": c.p })).collect();
    let want = read_json("schemas/fixtures/broker/sdk-calls.json")["calls"].as_array().unwrap().clone();
    assert_eq!(got.len(), want.len(), "number of broker calls");
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        assert_eq!(g, w, "call #{i}");
    }
    let modal = h.calls.iter().find(|c| c.m == "ui.modal.open").expect("a ui.modal.open call");
    assert_eq!(modal.p["tree"], read_json("schemas/fixtures/ui-trees/sdk-generated/modal.json"));
    let problems: Vec<String> = h.problems();
    assert!(problems.is_empty(), "{problems:?}");
    h.shutdown();
}
