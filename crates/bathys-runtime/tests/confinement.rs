// SPDX-License-Identifier: MIT
//! What plugin code cannot do (§5.2): no eval or Function constructors, no module loader beyond
//! main.js, a capped heap (a memory bomb is a clean crash), a capped stack, and only the globals
//! the spec lists.

mod common;

use bathys_proto::rpc::{LogLevel, RuntimeToHost};
use common::*;
use serde_json::json;

fn harness(body: &str) -> Host {
    Host::ready(&format!("const t = {{}};\n{body}\n__bathys.onInvoke((m, p) => t[m](p));\n"))
}

#[test]
fn eval_and_function_constructors_are_blocked() {
    let mut h = harness(
        r#"
        const attempt = (f) => { try { const r = f(); return "ran: " + String(r); } catch (e) { return e.name; } };
        t.all = () => ({
          eval: attempt(() => eval("1 + 1")),
          indirectEval: attempt(() => (0, eval)("1 + 1")),
          globalEval: attempt(() => globalThis["ev" + "al"]("1")),
          Function: attempt(() => new Function("return 1")()),
          FunctionCall: attempt(() => Function("return 1")()),
          ctorOfFn: attempt(() => (function () {}).constructor("return 1")()),
          ctorOfArrow: attempt(() => (() => 0).constructor("return 1")()),
          async: attempt(() => (async function () {}).constructor("return 1")),
          generator: attempt(() => (function* () {}).constructor("yield 1")),
          asyncGenerator: attempt(() => (async function* () {}).constructor("yield 1")),
          reflect: attempt(() => Reflect.construct(Function, ["return 1"])),
          protoWalk: attempt(() => Object.getPrototypeOf(async () => {}).constructor("return 1")),
          stringTimer: attempt(() => setTimeout("1 + 1", 0)),
          stringInterval: attempt(() => setInterval("1 + 1", 0)),
        });
        t.stillFunctions = () => ({
          instanceofFunction: (() => 1) instanceof Function,
          classes: (() => { class A { m() { return 2; } } return new A().m(); })(),
          bind: ((a, b) => a + b).bind(null, 1)(2),
          toString: typeof (function f() {}).toString(),
          regexp: new RegExp("a+", "g").test("caab"),
          json: JSON.parse('{"a":[1]}').a[0],
        });
        t.tamper = () => {
          // Restoring a parser from the prototype chain is impossible: the plugin context has none.
          let restored = "no";
          try {
            const desc = Object.getOwnPropertyDescriptor(Function.prototype, "constructor");
            Object.defineProperty(Function.prototype, "constructor", { value: desc.value });
            restored = "redefined";
          } catch (e) { restored = e.name; }
          return restored;
        };
        "#,
    );
    let v = h.invoke_ok("all", json!({}));
    for (k, val) in v.as_object().unwrap() {
        let expect = if k.starts_with("string") { "TypeError" } else { "EvalError" };
        assert_eq!(val, expect, "{k}");
    }
    assert_eq!(
        h.invoke_ok("stillFunctions", json!({})),
        json!({ "instanceofFunction": true, "classes": 2, "bind": 3, "toString": "string", "regexp": true, "json": 1 })
    );
    // Redefining with the same value is allowed on a non-configurable, non-writable property, and
    // the value is still the blocked function.
    assert_eq!(h.invoke_ok("tamper", json!({})), json!("redefined"));
    assert_eq!(h.invoke_ok("all", json!({}))["ctorOfFn"], json!("EvalError"));
    h.shutdown();
}

#[test]
fn the_plugin_context_has_no_parser_even_with_the_original_constructor() {
    // Capture the real constructors before the prelude replaced them? Impossible: the prelude runs
    // first. The engine-level guarantee is checked through the error QuickJS raises when anything
    // reaches its compiler: dynamic import of a data module would need it.
    let mut h = harness(
        r#"
        t.go = async () => {
          const out = {};
          for (const spec of ["./other.js", "data:text/javascript,export default 1", "bathys:prelude", "/plugin/main.js", "../main.js"]) {
            try { await import(spec); out[spec] = "loaded"; } catch (e) { out[spec] = e.name + ": " + e.message; }
          }
          // main.js importing itself is ordinary ES semantics (no code is loaded): the namespace is the
          // module already evaluated.
          const self = await import("./main.js");
          out.self = Object.keys(self).length === 0 ? "same module" : "other";
          return out;
        };
        "#,
    );
    let mut v = h.invoke_ok("go", json!({}));
    assert_eq!(v.as_object_mut().unwrap().remove("self"), Some(json!("same module")));
    for (spec, res) in v.as_object().unwrap() {
        let res = res.as_str().unwrap();
        assert!(res.starts_with("TypeError: dynamic import("), "{spec}: {res}");
        assert!(res.contains("is not supported"), "{spec}: {res}");
    }
    h.shutdown();
}

#[test]
fn static_imports_fail_clearly() {
    let mut h = Host::spawn(plugin("import { x } from './util.js';\n__bathys.onInvoke(() => x);\n"));
    h.send(&init_msg(&default_manifest(), json!({})));
    let st = h.wait_exit();
    assert_eq!(st.code(), Some(bathys_runtime::EXIT_LOAD));
    let last = h.logs.last().expect("crash line").1.clone();
    assert!(
        last.starts_with(
            "runtime: load: main.js failed to compile: TypeError: static import of \"util.js\" is not supported"
        ),
        "{last}"
    );
    assert!(last.contains("SPEC §3.1"), "{last}");
    assert!(h.stderr_text().starts_with("BATHYS-CRASH load "), "{}", h.stderr_text());
    assert!(!h.messages.contains(&RuntimeToHost::Ready));
}

#[test]
fn syntax_errors_and_top_level_throws_fail_loading() {
    let mut h = Host::spawn(plugin("this is not javascript;"));
    h.send(&init_msg(&default_manifest(), json!({})));
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_LOAD));
    let last = &h.logs.last().unwrap().1;
    assert!(last.contains("SyntaxError"), "{last}");
    assert!(last.contains("main.js:1"), "{last}");

    let mut h = Host::spawn(plugin("console.log('before');\nthrow new RangeError('top level');\n"));
    h.send(&init_msg(&default_manifest(), json!({})));
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_LOAD));
    assert_eq!(h.logs[0], (LogLevel::Info, "before".into()));
    let last = &h.logs.last().unwrap().1;
    assert!(last.starts_with("runtime: load: main.js threw: RangeError: top level"), "{last}");
    // The evaluation promise's rejection is reported once, as the crash, not as "unhandled".
    assert!(!h.logs.iter().any(|(_, m)| m.contains("Unhandled promise rejection")));

    let mut h = Host::spawn(plugin("await Promise.reject(new Error('async top level'));"));
    h.send(&init_msg(&default_manifest(), json!({})));
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_LOAD));
    assert!(h.logs.last().unwrap().1.contains("async top level"));
}

#[test]
fn missing_or_unsafe_main_and_bad_init() {
    // main.js missing.
    let dir = tempfile::tempdir().unwrap();
    let mut h = Host::spawn(dir);
    h.send(&init_msg(&default_manifest(), json!({})));
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_LOAD));
    assert!(h.logs.last().unwrap().1.contains("cannot open"), "{:?}", h.logs);

    // manifest.main escaping the package.
    let mut h = Host::spawn(plugin("1"));
    let mut m = default_manifest();
    m["main"] = json!("../main.js");
    h.send_json(&json!({ "t": "init", "manifest": m, "api": "1.0.0", "locale": "en", "layers": {}, "settings": {} }));
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_PROTOCOL));
    assert!(h.stderr_text().starts_with("BATHYS-CRASH protocol "));

    // First line is not init.
    let mut h = Host::spawn(plugin("1"));
    h.send_json(&json!({ "t": "timer", "id": 1 }));
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_PROTOCOL));
    assert!(h.logs.last().unwrap().1.contains("first message must be init"));

    // EOF before init.
    let mut h = Host::spawn(plugin("1"));
    h.close_stdin();
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_PROTOCOL));

    // memoryLimitMb out of range.
    let mut h = Host::spawn(plugin("1"));
    let mut init = serde_json::to_value(init_msg(&default_manifest(), json!({}))).unwrap();
    init["memoryLimitMb"] = json!(8);
    h.send_json(&init);
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_PROTOCOL));

    // Bad command line.
    let mut h = Host::spawn_args(&["--bogus"], None);
    assert_eq!(h.wait_exit().code(), Some(bathys_runtime::EXIT_USAGE));
}

fn bomb(js: &str) -> Host {
    let mut h = Host::spawn(plugin(js));
    let mut init = serde_json::to_value(init_msg(&default_manifest(), json!({}))).unwrap();
    init["memoryLimitMb"] = json!(24); // 16 MiB QuickJS heap
    h.send_json(&init);
    h
}

fn assert_oom(h: &mut Host) {
    let st = h.wait_exit();
    assert_eq!(st.code(), Some(bathys_runtime::EXIT_OOM), "stderr: {}", h.stderr_text());
    let last = &h.logs.last().expect("crash line").1;
    assert!(
        last.starts_with("runtime: oom: out of memory: the plugin's QuickJS heap reached its limit of 16384 KiB"),
        "{last}"
    );
    assert!(h.stderr_text().contains("BATHYS-CRASH oom out of memory"), "{}", h.stderr_text());
}

#[test]
fn memory_bomb_at_top_level_is_a_clean_crash() {
    let mut h = bomb("const keep = []; for (;;) keep.push(new Array(100000).fill(1.5));");
    assert_oom(&mut h);
}

#[test]
fn memory_bomb_caught_by_the_plugin_still_crashes() {
    // The plugin swallows the OOM error and keeps allocating; the runtime stops it anyway.
    let mut h = bomb(
        r#"
        __bathys.onInvoke(() => {
          const keep = [];
          for (;;) { try { keep.push("x".repeat(1 << 20) + keep.length); } catch (e) { /* ignore */ } }
        });
        "#,
    );
    h.wait_ready();
    h.send(&bathys_proto::rpc::HostToRuntime::Invoke { id: 1, m: "render".into(), p: json!({}) });
    assert_oom(&mut h);
    assert!(!h.messages.iter().any(|m| matches!(m, RuntimeToHost::Reply { .. })), "no reply after OOM");
}

#[test]
fn memory_bomb_in_a_timer_and_in_one_allocation() {
    let mut h = bomb(
        "__bathys.onInvoke(() => 1); setTimeout(() => { globalThis.big = new ArrayBuffer(64 * 1024 * 1024); }, 1);",
    );
    h.wait_ready();
    h.sync();
    assert_eq!(h.armed().len(), 1, "the timer was set while main.js evaluated");
    h.fire_next();
    assert_oom(&mut h);
}

#[test]
fn heap_limit_allows_normal_work_below_it() {
    let mut h = bomb(
        r#"
        __bathys.onInvoke(() => {
          // ~8 MiB of garbage in cycles, released between calls: the GC keeps up.
          for (let i = 0; i < 40; i++) { const a = { b: new Array(20000).fill(i) }; a.self = a; }
          return "fine";
        });
        "#,
    );
    h.wait_ready();
    for _ in 0..5 {
        assert_eq!(h.invoke_ok("x", json!({})), json!("fine"));
    }
    h.shutdown();
}

#[test]
fn deep_recursion_is_a_catchable_range_error_natively() {
    let mut h = harness(
        r#"
        t.recurse = () => {
          let depth = 0;
          const f = () => { depth++; f(); };
          try { f(); } catch (e) { return { name: e.name, message: e.message, depth }; }
        };
        "#,
    );
    let v = h.invoke_ok("recurse", json!({}));
    assert_eq!(v["name"], json!("RangeError"), "{v}");
    // 512 KiB of native stack: a few hundred frames in a debug build of QuickJS, thousands in release.
    let depth = v["depth"].as_u64().unwrap();
    eprintln!("recursion depth before RangeError: {depth}");
    assert!(depth > 200, "{v}");
    // Still healthy afterwards.
    assert_eq!(h.invoke_ok("recurse", json!({}))["name"], json!("RangeError"));
    h.shutdown();
}

#[test]
fn global_surface_is_what_the_spec_lists() {
    let mut h = harness(
        r#"
        t.globals = () => {
          const names = Object.getOwnPropertyNames(globalThis);
          const types = {};
          for (const n of ["console", "setTimeout", "clearTimeout", "setInterval", "clearInterval", "queueMicrotask",
                           "TextEncoder", "TextDecoder", "atob", "btoa", "structuredClone", "URL", "URLSearchParams", "__bathys",
                           "Intl", "eval", "Function", "process", "require", "fetch", "performance", "window", "document",
                           "navigator", "WebAssembly", "std", "os", "print", "scriptArgs", "gc", "XMLHttpRequest", "WebSocket"]) {
            types[n] = typeof globalThis[n];
          }
          const standard = new Set(["Object","Function","Array","Number","parseFloat","parseInt","Infinity","NaN","undefined",
            "Boolean","String","Symbol","Date","Promise","RegExp","Error","AggregateError","EvalError","RangeError","ReferenceError",
            "SyntaxError","TypeError","URIError","globalThis","JSON","Math","Reflect","Proxy","Map","Set","WeakMap","WeakSet",
            "WeakRef","FinalizationRegistry","ArrayBuffer","SharedArrayBuffer","DataView","Atomics","BigInt","BigInt64Array",
            "BigUint64Array","Float32Array","Float64Array","Int8Array","Int16Array","Int32Array","Uint8Array","Uint8ClampedArray",
            "Uint16Array","Uint32Array","Float16Array","decodeURI","decodeURIComponent","encodeURI","encodeURIComponent","escape",
            "unescape","isFinite","isNaN","eval","queueMicrotask","Iterator","InternalError","SuppressedError","DisposableStack",
            "AsyncDisposableStack"]);
          const runtime = new Set(["console","setTimeout","clearTimeout","setInterval","clearInterval","TextEncoder","TextDecoder",
            "atob","btoa","structuredClone","URL","URLSearchParams","__bathys","t"]);
          const extra = names.filter((n) => !standard.has(n) && !runtime.has(n));
          return { types, extra };
        };
        "#,
    );
    let v = h.invoke_ok("globals", json!({}));
    let types = &v["types"];
    for n in ["console", "TextEncoder", "TextDecoder", "URL", "URLSearchParams", "__bathys"] {
        assert!(types[n] == "object" || types[n] == "function", "{n}: {}", types[n]);
    }
    for n in [
        "setTimeout",
        "clearTimeout",
        "setInterval",
        "clearInterval",
        "queueMicrotask",
        "atob",
        "btoa",
        "structuredClone",
        "eval",
        "Function",
    ] {
        assert_eq!(types[n], "function", "{n}");
    }
    for n in [
        "Intl",
        "process",
        "require",
        "fetch",
        "performance",
        "window",
        "document",
        "navigator",
        "WebAssembly",
        "std",
        "os",
        "print",
        "scriptArgs",
        "gc",
        "XMLHttpRequest",
        "WebSocket",
    ] {
        assert_eq!(types[n], "undefined", "{n} must not exist");
    }
    assert_eq!(v["extra"], json!([]), "unexpected globals");
    h.shutdown();
}
