// SPDX-License-Identifier: MIT
//! Plugins built with @bathysphere/sdk (bundled by tests/fixtures/build.mjs) running in the real
//! runtime:
//!
//! * the SDK's own sandbox-test plugin, with the expectations of packages/sdk/test/sandbox.test.ts;
//! * the SDK's fixture plugin: every tree it renders and every broker call its host.* wrappers make
//!   must be identical to what the SDK produced under Node (schemas/fixtures/...);
//! * a plugin that drives every invoke method, timers, pushes and calls end to end;
//! * start-up time and idle memory figures.

mod common;

use std::time::Instant;

use bathys_proto::rpc::{ErrorCode, LogLevel, Outcome, RpcError, RuntimeToHost};
use common::flows::{self, storage, text_by_key};
use common::*;
use serde_json::{json, Value};

/// packages/sdk/test/sandbox.test.ts expectations in the native runtime.
#[test]
fn sdk_sandbox_test_expectations_hold_in_the_runtime() {
    flows::sdk_sandbox_test_expectations(&Host::spawn);
}

/// packages/sdk/scripts/gen-fixtures.mjs replayed through the native runtime.
#[test]
fn sdk_fixture_plugin_renders_and_calls_exactly_as_under_node() {
    flows::sdk_fixture_conformance(&Host::spawn);
}

fn kitchen() -> Host {
    let mut h = Host::spawn(fixture_plugin("kitchen"));
    let manifest = json!({
        "manifestVersion": 1,
        "id": "io.github.test.kitchen",
        "name": "Kitchen",
        "version": "1.0.0",
        "description": "Every invoke method",
        "authors": ["test"],
        "license": "MIT",
        "api": "^1.0",
        "main": "main.js",
        "contributes": {
            "panels": [{ "id": "main", "title": "Kitchen" }],
            "quickAccessTabs": [{ "id": "qam", "title": "Globals" }],
            "gamePageSections": [{ "id": "notes", "title": "Notes" }],
            "commands": [{ "id": "save", "title": "Save" }, { "id": "fail", "title": "Fail" }],
            "libraryContextMenu": [{ "id": "open-notes", "label": "Notes" }]
        },
        "permissions": ["storage", "notifications", "steam.apps.read"],
        "settings": [{ "key": "fontSize", "type": "slider", "label": "Font size", "min": 10, "max": 24, "step": 1, "default": 14 }]
    });
    let store = storage(&mut h, json!({ "ticks": 5 }));
    drop(store);
    h.respond("storage.get", |p| match p["key"].as_str().unwrap() {
        "ticks" => Outcome::Ok(json!(5)),
        _ => Outcome::Err(RpcError::new(ErrorCode::Eperm, "no")),
    });
    h.respond_value("toasts.show", json!({}));
    h.respond_value("events.subscribe", json!({}));
    h.send(&init_msg(&manifest, json!({ "fontSize": 16 })));
    h.wait_ready();
    h
}

#[test]
fn kitchen_plugin_drives_every_invoke_method() {
    let mut h = kitchen();
    assert_eq!(h.invoke_ok("activate", json!({ "settings": { "fontSize": 16 } })), json!({}));
    let tree = h.invoke_ok("render", json!({ "surface": "panel", "id": "main", "ctx": {} }));
    bathys_proto::ui::validate_tree(&tree).unwrap();
    assert_eq!(text_by_key(&tree, "ticks"), "Ticks: 5");
    assert_eq!(text_by_key(&tree, "font"), "Font: 16");
    assert_eq!(text_by_key(&tree, "apps"), "Started: none");

    // ui.event: the button starts an interval; each firing re-renders and pushes.
    let start = find_key(&tree, "start").unwrap()["onClick"].clone();
    h.pushes.clear();
    h.invoke_ok("ui.event", json!({ "surface": "panel", "id": "main", "handler": start }));
    h.sync();
    assert_eq!(h.armed().len(), 1, "one interval armed");
    assert_eq!(h.timer_log.last().unwrap().1, Some(100));
    assert_eq!(h.run_timers(10), 3, "the interval stops itself after three firings");
    let ticks: Vec<String> = h.pushes.iter().map(|p| text_by_key(&p.tree, "ticks")).collect();
    assert_eq!(ticks, vec!["Ticks: 5", "Ticks: 6", "Ticks: 7", "Ticks: 8"], "autoRefresh push, then one per firing");
    assert!(h.armed().is_empty());

    // ui.event with a value (slider) and settings.changed.
    let last = h.pushes.last().unwrap().tree.clone();
    let size = find_key(&last, "size").unwrap()["onChange"].clone();
    h.invoke_ok("ui.event", json!({ "surface": "panel", "id": "main", "handler": size, "value": 20 }));
    h.sync();
    assert_eq!(text_by_key(&h.pushes.last().unwrap().tree, "font"), "Font: 20");
    h.invoke_ok("settings.changed", json!({ "key": "fontSize", "value": 12, "settings": { "fontSize": 12 } }));
    h.sync();
    assert_eq!(text_by_key(&h.pushes.last().unwrap().tree, "font"), "Font: 12");

    // event (the plugin subscribed at load).
    assert!(h.calls.iter().any(|c| c.m == "events.subscribe" && c.p == json!({ "names": ["app.started"] })));
    h.invoke_ok("event", json!({ "name": "app.started", "payload": { "appid": 730 } }));
    h.sync();
    assert_eq!(text_by_key(&h.pushes.last().unwrap().tree, "apps"), "Started: 730");

    // The other surfaces.
    let qam = h.invoke_ok("render", json!({ "surface": "quickAccessTab", "id": "qam", "ctx": {} }));
    let lines: Vec<String> = (0..6).map(|i| text_by_key(&qam, &format!("g{i}"))).collect();
    assert_eq!(
        lines,
        vec![
            "url https://example.com/b/c?x=1&y=two&q=a+b%26c#frag".to_owned(),
            "host example.com path /b/c y=two".to_owned(),
            "utf8 104,195,169 back h\u{e9}".to_owned(),
            "base64 YmF0aHlz bathys".to_owned(),
            "clone {\"a\":[1,{\"b\":\"c\"}],\"d\":\"1970-01-01T00:00:00.000Z\"} true".to_owned(),
            "intl undefined".to_owned(),
        ]
    );
    let section =
        h.invoke_ok("render", json!({ "surface": "gamePageSection", "id": "notes", "ctx": { "appid": 570 } }));
    assert_eq!(section["title"], json!("App 570"));

    // command, menu.
    h.calls.clear();
    h.respond_value("storage.set", json!({}));
    h.invoke_ok("command", json!({ "id": "save", "ctx": {} }));
    let calls: Vec<(String, Value)> = h.calls.iter().map(|c| (c.m.clone(), c.p.clone())).collect();
    assert_eq!(
        calls,
        vec![
            ("storage.set".into(), json!({ "key": "ticks", "value": 8 })),
            ("toasts.show".into(), json!({ "title": "Saved 8" }))
        ]
    );
    // §5.2 v1.1: a rejection whose `code` is a protocol code keeps it (the host's EPERM here).
    let e = h.invoke_err("command", json!({ "id": "fail", "ctx": {} }));
    assert_eq!(e.code, ErrorCode::Eperm);
    assert_eq!(e.message, "no");
    h.invoke_ok("menu", json!({ "id": "open-notes", "ctx": { "appid": 440 } }));
    assert!(h.calls.iter().any(|c| c.m == "toasts.show" && c.p == json!({ "title": "Menu 440" })));

    // surface.closed: later refreshes of the panel push nothing.
    h.invoke_ok("surface.closed", json!({ "surface": "panel", "id": "main" }));
    let before = h.pushes.len();
    h.invoke_ok("event", json!({ "name": "app.started", "payload": { "appid": 10 } }));
    h.sync();
    assert_eq!(h.pushes.len(), before);

    // deactivate, then shutdown.
    assert_eq!(h.invoke_ok("deactivate", json!({})), json!({}));
    let tree = h.invoke_ok("render", json!({ "surface": "panel", "id": "main", "ctx": {} }));
    assert_eq!(text_by_key(&tree, "deactivated"), "Deactivated: true");
    // The command failure is logged by the SDK; nothing else is a problem.
    let problems: Vec<String> = h.problems().into_iter().filter(|p| !p.contains("command \"fail\"")).collect();
    assert!(problems.is_empty(), "{problems:?}");
    let h = h.shutdown();
    assert!(h
        .messages
        .iter()
        .all(|m| !matches!(m, RuntimeToHost::Log { level: LogLevel::Error, msg } if msg.starts_with("runtime:"))));
}

#[test]
fn checked_in_bundles_match_the_sdk() {
    let node = std::env::var_os("NODE").map(std::path::PathBuf::from).unwrap_or_else(|| "node".into());
    let esbuild = repo_root().join("node_modules").join("esbuild");
    if !esbuild.exists() || std::process::Command::new(&node).arg("--version").output().is_err() {
        eprintln!("skipping: node or node_modules/esbuild not available");
        return;
    }
    let out = std::process::Command::new(&node)
        .arg(fixtures_dir().join("build.mjs"))
        .arg("--check")
        .current_dir(repo_root())
        .output()
        .expect("run build.mjs");
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

fn vm_rss_kib(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Start-up time (spawn → `ready`) and idle memory of an SDK plugin; printed for reports
/// (`cargo test -p bathys-runtime --release --test sdk -- --nocapture startup`).
#[test]
fn startup_time_and_idle_memory() {
    let mut samples = Vec::new();
    let mut last = None;
    for _ in 0..5 {
        let t0 = Instant::now();
        let mut h = Host::spawn(fixture_plugin("sdk-sample-plugin"));
        h.respond_value("events.subscribe", json!({}));
        h.send(&init_msg(&default_manifest(), json!({})));
        h.wait_ready();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        h.sync();
        last = Some(h);
    }
    let mut h = last.unwrap();
    let ready_line = h.logs_at(LogLevel::Debug).into_iter().find(|m| m.starts_with("runtime: ready in ")).unwrap();
    let heap_kib: u64 = ready_line.split("QuickJS heap ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    let rss = vm_rss_kib(h.pid());
    samples.sort_by(f64::total_cmp);
    eprintln!(
        "bathys-runtime ({} build): spawn→ready median {:.1} ms (min {:.1}, max {:.1}); {ready_line}; idle VmRSS {} KiB",
        if cfg!(debug_assertions) { "debug" } else { "release" },
        samples[samples.len() / 2],
        samples[0],
        samples[samples.len() - 1],
        rss.map_or("?".into(), |r| r.to_string())
    );
    assert!(heap_kib < 4096, "idle QuickJS heap {heap_kib} KiB");
    if let Some(rss) = rss {
        assert!(rss < 64 * 1024, "idle RSS {rss} KiB");
    }
    h.send(&bathys_proto::rpc::HostToRuntime::Shutdown);
    assert_eq!(h.wait_exit().code(), Some(0));
}
