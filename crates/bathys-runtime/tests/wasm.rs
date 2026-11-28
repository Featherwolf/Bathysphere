// SPDX-License-Identifier: MIT
//! The shipping artifact, `runtime.wasm` (wasm32-wasip1, release-wasm profile), run under Node's
//! WASI preview1 (tests/wasm-host.mjs) with the package preopened at `/plugin`: the same protocol
//! and SDK conformance flows as the native tests.
//!
//! These tests need the artifact and Node; they are skipped (with a note) when either is missing:
//!   cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm
//! `BATHYS_RUNTIME_WASM` overrides the artifact path, `NODE` the node binary. Under wasmtime
//! (bathys-sandbox) the module behaves the same except for the limits wasmtime adds (linear memory
//! cap, epoch deadline, stack size).

mod common;

use std::path::{Path, PathBuf};

use bathys_proto::rpc::{ErrorCode, LogLevel, RuntimeToHost};
use common::*;
use serde_json::json;
use tempfile::TempDir;

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Is `wasm` older than any file under `src/` (or the manifest)?
fn older_than_sources(wasm: &Path) -> bool {
    fn newest(dir: &Path) -> std::time::SystemTime {
        let mut t = std::time::SystemTime::UNIX_EPOCH;
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let m = if p.is_dir() { newest(&p) } else { e.metadata().and_then(|m| m.modified()).unwrap_or(t) };
            t = t.max(m);
        }
        t
    }
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = newest(&crate_dir.join("src")).max(
        std::fs::metadata(crate_dir.join("Cargo.toml"))
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH),
    );
    std::fs::metadata(wasm).and_then(|m| m.modified()).map(|w| w < src).unwrap_or(true)
}

fn setup() -> Option<(PathBuf, PathBuf)> {
    let wasm = std::env::var_os("BATHYS_RUNTIME_WASM").map(PathBuf::from).unwrap_or_else(|| {
        let target =
            std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| repo_root().join("target"));
        target.join("wasm32-wasip1").join("release-wasm").join("bathys-runtime.wasm")
    });
    let node = std::env::var_os("NODE").map(PathBuf::from).or_else(|| find_in_path("node"));
    if wasm.is_file() && std::env::var_os("BATHYS_RUNTIME_WASM").is_none() && older_than_sources(&wasm) {
        eprintln!("skipping: {} is older than the runtime's sources; rebuild it", wasm.display());
        return None;
    }
    match (wasm.is_file(), node) {
        (true, Some(node)) => Some((node, wasm)),
        (false, _) => {
            eprintln!(
                "skipping: {} not built (cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm)",
                wasm.display()
            );
            None
        }
        (_, None) => {
            eprintln!("skipping: node not found");
            None
        }
    }
}

fn spawner(node: &Path, wasm: &Path) -> impl Fn(TempDir) -> Host {
    let (node, wasm) = (node.to_path_buf(), wasm.to_path_buf());
    move |dir| Host::spawn_wasm(&node, &wasm, dir)
}

#[test]
fn wasm_protocol_smoke() {
    let Some((node, wasm)) = setup() else { return };
    let spawn = spawner(&node, &wasm);
    let mut h = spawn(plugin(
        r#"
        const v = await __bathys.call("storage.get", { key: "boot" });
        console.log("booted", v);
        __bathys.onInvoke(async (m, p) => {
          if (m === "echo") return p;
          if (m === "timer") return await new Promise((r) => setTimeout(() => r("fired"), 25));
          if (m === "tree") { __bathys.pushTree("panel", "main", { type: "panel", title: "t" + String.fromCharCode(0xd800) }, 1); return 1; }
          if (m === "eval") { try { eval("1"); } catch (e) { return e.name; } }
          if (m === "import") { try { await import("./x.js"); } catch (e) { return e.name; } }
          if (m === "globals") return [new URL("https://example.com/a/../b?x=1").href, btoa("hi"), new TextDecoder().decode(new TextEncoder().encode("€")), typeof Intl];
          if (m === "deny") throw Object.assign(new Error("no"), { code: "EPERM" });
          if (m === "deep") { let d = 0; const f = () => { d++; f(); }; try { f(); } catch (e) { return [e.name, d]; } }
        });
        "#,
    ));
    h.respond_value("storage.get", json!("yes"));
    h.send(&init_msg(&default_manifest(), json!({})));
    h.wait_ready();
    assert_eq!(h.logs[0], (LogLevel::Info, "booted yes".to_owned()));
    assert_eq!(h.invoke_ok("echo", json!({ "a": [1, "b"] })), json!({ "a": [1, "b"] }));
    h.send(&bathys_proto::rpc::HostToRuntime::Invoke { id: 99, m: "timer".into(), p: json!({}) });
    h.until("timer.set", |m| matches!(m, RuntimeToHost::TimerSet { ms: 25, .. }));
    h.fire_next();
    let r = h.until("reply", |m| matches!(m, RuntimeToHost::Reply { id: 99, .. }));
    assert_eq!(r, RuntimeToHost::reply_ok(99, json!("fired")));
    assert_eq!(h.invoke_ok("tree", json!({})), json!(1));
    assert_eq!(h.pushes[0].tree["title"], json!("t\u{FFFD}"));
    assert_eq!(h.invoke_ok("eval", json!({})), json!("EvalError"));
    assert_eq!(h.invoke_ok("import", json!({})), json!("TypeError"));
    assert_eq!(
        h.invoke_ok("globals", json!({})),
        json!(["https://example.com/b?x=1", "aGk=", "\u{20ac}", "undefined"])
    );
    assert_eq!(h.invoke_err("deny", json!({})).code, ErrorCode::Eperm);
    h.sync();
    let ready = h.logs_at(LogLevel::Debug).into_iter().find(|m| m.starts_with("runtime: ready in ")).unwrap();
    let h = h.shutdown();
    let mem = h.stderr_text().lines().find(|l| l.starts_with("wasm linear memory: ")).map(str::to_owned);
    eprintln!("wasm under node: {ready}; {}", mem.unwrap_or_default());
}

/// Runaway recursion in runtime.wasm is a catchable `RangeError`, as natively: `stack::arm` turns
/// QuickJS's stack check on below the 512 KiB shadow stack, which used to overflow into an
/// out-of-bounds trap that killed the sandbox. Deep JSON is refused before the parser recurses on
/// the wasm stack. The runtime keeps serving afterwards.
#[test]
fn wasm_runaway_recursion_is_a_catchable_range_error() {
    let Some((node, wasm)) = setup() else { return };
    let mut h = Host::spawn_wasm(
        &node,
        &wasm,
        plugin(
            r#"
            __bathys.onInvoke((m) => {
              if (m === "uncaught") { const f = (n) => f(n + 1) + 1; return f(0); }
              if (m === "caught") { let d = 0; const f = () => { d++; f(); }; try { f(); } catch (e) { return [e.name, e.message, d]; } }
              if (m === "json") { try { JSON.parse("[".repeat(300000)); } catch (e) { return [e.name, e.message]; } }
              if (m === "jsonOk") return JSON.stringify(structuredClone(JSON.parse("[".repeat(1000) + "]".repeat(1000)))).length;
              return "alive";
            });
            "#,
        ),
    );
    h.send(&init_msg(&default_manifest(), json!({})));
    h.wait_ready();
    assert!(!h.logs.iter().any(|(_, m)| m.contains("will trap")), "{:?}", h.logs);
    let e = h.invoke_err("uncaught", json!({}));
    assert_eq!(e.code, ErrorCode::Eplugin);
    assert!(e.message.contains("Maximum call stack size exceeded"), "{}", e.message);
    let v = h.invoke_ok("caught", json!({}));
    assert_eq!(v[0], json!("RangeError"));
    let depth = v[2].as_u64().unwrap();
    eprintln!("wasm recursion depth before the RangeError: {depth}");
    assert!(depth > 500, "{depth}");
    let v = h.invoke_ok("json", json!({}));
    assert_eq!(v[0], json!("SyntaxError"));
    assert!(v[1].as_str().unwrap().contains("deeper than 1000 levels"), "{v}");
    assert_eq!(h.invoke_ok("jsonOk", json!({})), json!(2000));
    assert_eq!(h.invoke_ok("x", json!({})), json!("alive"));
    h.shutdown();
}

#[test]
fn wasm_memory_bomb_is_a_clean_crash() {
    let Some((node, wasm)) = setup() else { return };
    let mut h =
        Host::spawn_wasm(&node, &wasm, plugin("const keep = []; for (;;) keep.push(new Array(100000).fill(1.5));"));
    let mut init = serde_json::to_value(init_msg(&default_manifest(), json!({}))).unwrap();
    init["memoryLimitMb"] = json!(24);
    h.send_json(&init);
    let st = h.wait_exit();
    assert_eq!(st.code(), Some(bathys_runtime::EXIT_OOM), "stderr: {}", h.stderr_text());
    assert!(h.logs.last().unwrap().1.starts_with("runtime: oom: out of memory"), "{:?}", h.logs.last());
}

#[test]
fn wasm_sdk_sandbox_test_expectations() {
    let Some((node, wasm)) = setup() else { return };
    common::flows::sdk_sandbox_test_expectations(&spawner(&node, &wasm));
}

#[test]
fn wasm_sdk_fixture_conformance() {
    let Some((node, wasm)) = setup() else { return };
    common::flows::sdk_fixture_conformance(&spawner(&node, &wasm));
}

/// Linear memory of an idle SDK plugin (the wasm module's high-water mark after `ready`).
#[test]
fn wasm_idle_memory_of_an_sdk_plugin() {
    let Some((node, wasm)) = setup() else { return };
    let mut h = Host::spawn_wasm(&node, &wasm, fixture_plugin("sdk-sample-plugin"));
    h.respond_value("events.subscribe", json!({}));
    h.send(&init_msg(&default_manifest(), json!({})));
    h.wait_ready();
    h.sync();
    let ready = h.logs_at(LogLevel::Debug).into_iter().find(|m| m.starts_with("runtime: ready in ")).unwrap();
    let h = h.shutdown();
    let mem: u64 = h
        .stderr_text()
        .lines()
        .find_map(|l| l.strip_prefix("wasm linear memory: "))
        .and_then(|l| l.strip_suffix(" bytes"))
        .and_then(|n| n.parse().ok())
        .expect("memory line");
    eprintln!("wasm SDK plugin under node: {ready}; linear memory {} KiB", mem / 1024);
    assert!(mem < 16 * 1024 * 1024, "idle linear memory {mem}");
}
