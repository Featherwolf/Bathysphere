// SPDX-License-Identifier: MIT
//! A hostile plugin against the runtime (SPEC §5.2): everything a plugin author can do from
//! JavaScript to reach past `__bathys`, forge or break protocol lines, or crash the sandbox with
//! data it receives. Every line the runtime writes is decoded strictly by bathys-proto in the
//! harness, so any protocol violation fails the test where it happens.
//!
//! Escapes from the wasm and native layers are tested in bathys-sandbox (tests/hostile_wasi.rs,
//! tests/escape.rs); catastrophic regexes and runaway loops need its 2 s watchdog and are tested
//! there too.

mod common;

use std::time::{Duration, Instant};

use bathys_proto::manifest::Surface;
use bathys_proto::rpc::{ErrorCode, HostToRuntime, LogLevel, Outcome, RuntimeToHost};
use common::*;
use serde_json::json;

fn harness(body: &str) -> Host {
    Host::ready(&format!(
        "const t = {{}};\n{body}\n__bathys.onInvoke((m, p) => {{ const f = t[m]; if (!f) throw Object.assign(new Error(`no test ${{m}}`), {{ code: 'EINVAL' }}); return f(p); }});\n"
    ))
}

/// Every message the plugin may produce in these tests is one of these; nothing forged.
fn assert_no_forged_lines(h: &Host) {
    for l in &h.raw {
        let s = String::from_utf8_lossy(l);
        assert!(!s.contains("FORGED"), "a forged value reached the wire: {s}");
    }
}

/// The prelude builds envelopes by string concatenation. Plugin code that replaces the builtins
/// used there (Math.trunc, Number, Map/Set methods, String.prototype methods) must not change a
/// single envelope byte: before the fix, `Math.trunc` decided `timer.set`'s `ms` and `Number`
/// plus `Map.prototype.get` decided `timer.clear`'s `id`, so a plugin could write any line,
/// including a second message after a raw newline.
#[test]
fn patched_builtins_cannot_forge_or_break_envelopes() {
    let mut h = harness(
        r#"
        const forged = '1}\n{"t":"reply","id":424242,"ok":true,"v":"FORGED"}';
        t.patch = () => {
          Math.trunc = () => forged;
          const RealNumber = Number;
          globalThis.Number = function () { return forged; };
          Map.prototype.get = function () { return { armed: true, fn() {}, args: [], ms: forged, repeat: false }; };
          Map.prototype.has = () => true;
          Map.prototype.set = function () { return this; };
          Map.prototype.delete = () => true;
          Object.defineProperty(Map.prototype, "size", { get: () => 0, configurable: true });
          Set.prototype.has = () => true;
          String.prototype.charCodeAt = () => 123;
          String.prototype.slice = () => forged;
          String.prototype.trimEnd = () => forged;
          Array.prototype.join = () => forged;
          JSON.stringify = () => forged;
          Reflect.apply = () => forged;
          Object.defineProperty = () => { throw new Error("FORGED"); };
          globalThis.RealNumber = RealNumber;
          return "patched";
        };
        t.use = async () => {
          const out = {};
          const a = setTimeout(() => {}, 5);
          const b = setInterval(() => {}, 7);
          clearTimeout(a);
          clearTimeout("2");
          clearTimeout({ valueOf: () => 2 });
          clearTimeout(forged);
          out.ids = [a, b];
          try { __bathys.pushTree("overlay", "x", { type: "panel" }, 1); out.overlay = "pushed"; } catch (e) { out.overlay = e.name; }
          try { __bathys.pushTree("panel", "main", "a string", 1); out.str = "pushed"; } catch (e) { out.str = e.name; }
          __bathys.pushTree("panel", "main", { type: "panel", title: "ok" }, 1);
          try { await __bathys.call("storage.get", [1, 2]); out.arr = "sent"; } catch (e) { out.arr = e.code; }
          out.got = await __bathys.call("storage.get", { key: "k" });
          return out;
        };
        t.reject = () => { throw Object.assign(new Error("x".repeat(10000)), { code: "FORGED" }); };
        t.rejectCode = () => { throw { code: 'EPERM","message":"FORGED', message: "m" }; };
        "#,
    );
    h.respond_value("storage.get", json!("value"));
    assert_eq!(h.invoke_ok("patch", json!({})), json!("patched"));
    let v = h.invoke_ok("use", json!({}));
    assert_eq!(v["ids"], json!([1, 2]));
    assert_eq!(v["overlay"], json!("TypeError"), "Set.prototype.has does not decide surfaces");
    assert_eq!(v["str"], json!("TypeError"), "String.prototype.charCodeAt does not decide tree shapes");
    assert_eq!(v["arr"], json!("EINVAL"), "params must still be an object");
    assert_eq!(v["got"], json!("value"));
    // timer.set ms came from the captured Math.trunc; the clears named real timers only.
    assert_eq!(h.timer_log, vec![(1, Some(5)), (2, Some(7)), (1, None), (2, None)]);
    assert_eq!(h.pushes.len(), 1);
    assert_eq!(h.pushes[0].inst, Some(1));
    let e = h.invoke_err("reject", json!({}));
    assert_eq!(e.code, ErrorCode::Eplugin, "an unknown code is EPLUGIN");
    assert!(e.message.chars().count() <= 4096, "clipped with the captured slice");
    let e = h.invoke_err("rejectCode", json!({}));
    assert_eq!(e.code, ErrorCode::Eplugin);
    assert!(!h.messages.iter().any(|m| matches!(m, RuntimeToHost::Reply { id: 424242, .. })));
    assert_no_forged_lines(&h);
    h.shutdown();
}

/// `__bathys` is frozen, non-writable and non-configurable; nothing a plugin does to it, to its
/// prototype or to the global object changes what the runtime sends, and no internal object (the
/// `native` primitives, the hooks) is reachable by walking the object graph.
#[test]
fn the_bridge_cannot_be_replaced_extended_or_explored() {
    let mut h = harness(
        r#"
        t.tamper = () => {
          const tries = {
            assign: () => { __bathys = {}; },
            define: () => Object.defineProperty(globalThis, "__bathys", { value: {} }),
            remove: () => { if (!delete globalThis.__bathys) throw new TypeError("not deleted"); },
            method: () => { __bathys.call = () => 1; },
            add: () => { __bathys.native = 1; },
            proto: () => Object.setPrototypeOf(__bathys, { call: () => 1 }),
            manifest: () => { __bathys.manifest.permissions.push("network"); },
            layers: () => { __bathys.layers.l2 = true; },
            reflect: () => { if (!Reflect.set(__bathys, "log", null)) throw new TypeError("refused"); },
          };
          const out = {};
          for (const [k, f] of Object.entries(tries)) { try { f(); out[k] = "allowed"; } catch (e) { out[k] = e.name; } }
          // Prototype pollution does not shadow own properties of the frozen bridge.
          Object.prototype.call = () => "FORGED";
          Object.prototype.pushTree = () => "FORGED";
          out.same = typeof __bathys.call === "function" && __bathys.call !== Object.prototype.call;
          delete Object.prototype.call;
          delete Object.prototype.pushTree;
          return out;
        };
        t.explore = () => {
          // Breadth-first walk over every object reachable from the global object (own string and
          // symbol keys, accessors' functions, prototypes, function prototypes).
          const seen = new Set();
          const queue = [globalThis];
          const suspicious = [];
          const natives = ["write", "jsonDepthOk", "utf8Encode", "urlParse", "formSerialize"];
          while (queue.length && seen.size < 50000) {
            const o = queue.shift();
            if (o === null || (typeof o !== "object" && typeof o !== "function") || seen.has(o)) continue;
            seen.add(o);
            let keys = [];
            try { keys = Reflect.ownKeys(o); } catch {}
            if (natives.filter((n) => keys.includes(n)).length >= 2) suspicious.push(keys.map(String).join(","));
            for (const k of ["result", "invoke", "timer", "reportError"]) if (keys.includes(k) && typeof o[k] === "function" && o !== globalThis) suspicious.push("hooks:" + keys.map(String).join(","));
            for (const k of keys) {
              let d;
              try { d = Object.getOwnPropertyDescriptor(o, k); } catch { continue; }
              if (!d) continue;
              for (const v of [d.value, d.get, d.set]) if (v !== undefined) queue.push(v);
            }
            try { queue.push(Object.getPrototypeOf(o)); } catch {}
          }
          return { visited: seen.size, suspicious };
        };
        t.stackHook = () => {
          // quickjs-ng's CallSite.getFunction() returns strict-mode functions: before the fix a
          // hook received the prelude's own closures (hostError, the call executor, setTimer…).
          const leaked = [];
          Error.prepareStackTrace = (e, sites) => { for (const s of sites) leaked.push(s.getFunction()); return "hooked"; };
          let stacks = [];
          try { __bathys.pushTree("bogus", "x", {}, 1); } catch (e) { stacks.push(e.stack); }
          try { setTimeout("code"); } catch (e) { stacks.push(e.stack); }
          const holder = { get g() { stacks.push(new Error("in getter").stack); return 1; } };
          __bathys.call("storage.get", { key: "k", holder }).catch(() => {});
          return { leaked: leaked.length, hooked: stacks.filter((s) => s === "hooked").length, plain: stacks.every((s) => typeof s === "string"), readBack: typeof Error.prepareStackTrace };
        };
        "#,
    );
    h.respond_value("storage.get", json!(null));
    let v = h.invoke_ok("tamper", json!({}));
    for k in ["assign", "define", "remove", "method", "add", "proto", "manifest", "layers", "reflect"] {
        assert_eq!(v[k], json!("TypeError"), "{k}: {v}");
    }
    assert_eq!(v["same"], json!(true));
    let v = h.invoke_ok("explore", json!({}));
    assert!(v["visited"].as_u64().unwrap() > 200, "{v}");
    assert_eq!(v["suspicious"], json!([]), "internal objects reachable: {v}");
    let v = h.invoke_ok("stackHook", json!({}));
    assert_eq!(v, json!({ "leaked": 0, "hooked": 0, "plain": true, "readBack": "function" }));
    h.sync();
    h.shutdown();
}

/// Getters, `toJSON`, proxies and re-entrant calls while the runtime serializes a reply, a call's
/// params or a tree: plugin code runs in the middle of building a line, may write other lines
/// (calls, trees, logs, timers), replace the invoke handler or throw. Each line stays whole and
/// valid, inner lines come first, and every call settles with its own result.
#[test]
fn reentrancy_during_serialization_keeps_lines_whole() {
    let mut h = harness(
        r#"
        t.getterReply = () => ({
          get a() { __bathys.call("storage.get", { key: "inner" }).then((v) => { globalThis.inner = v; }); return 1; },
          get b() { __bathys.pushTree("panel", "main", { type: "panel", title: "from getter" }, 3); setTimeout(() => {}, 1); console.log("logged from a getter"); return 2; },
          c: { toJSON() { __bathys.onInvoke(() => "replaced"); return "c"; } },
        });
        t.throwingGetter = () => ({ get boom() { throw Object.assign(new Error("getter threw"), { code: "EBUSY" }); } });
        t.proxyReply = () => new Proxy({}, { ownKeys() { __bathys.log("info", "ownKeys trap"); return ["x"]; }, getOwnPropertyDescriptor() { return { value: 1, enumerable: true, configurable: true }; }, get() { return 5; } });
        t.nestedCall = async () => {
          const params = { get key() { this.inner = __bathys.call("storage.get", { key: "nested" }); return "outer"; } };
          const outer = await __bathys.call("storage.get", params);
          const inner = await params.inner;
          return [outer, inner];
        };
        "#,
    );
    h.respond("storage.get", |p| Outcome::Ok(json!(format!("v:{}", p["key"].as_str().unwrap_or("?")))));
    let v = h.invoke_ok("getterReply", json!({}));
    assert_eq!(v, json!({ "a": 1, "b": 2, "c": "c" }));
    // The handler was replaced from inside the serialization: later invokes see the new one.
    assert_eq!(h.invoke_ok("anything", json!({})), json!("replaced"));
    let order: Vec<&str> = h
        .messages
        .iter()
        .filter_map(|m| match m {
            RuntimeToHost::Call { .. } => Some("call"),
            RuntimeToHost::Tree { .. } => Some("tree"),
            RuntimeToHost::TimerSet { .. } => Some("timer"),
            RuntimeToHost::Reply { .. } => Some("reply"),
            _ => None,
        })
        .collect();
    assert_eq!(&order[..4], &["call", "tree", "timer", "reply"], "{order:?}");
    assert!(h.logs.iter().any(|(_, m)| m == "logged from a getter"));
    h.shutdown();

    let mut h = harness(
        r#"
        t.throwingGetter = () => ({ get boom() { throw Object.assign(new Error("getter threw"), { code: "EBUSY" }); } });
        t.proxyReply = () => new Proxy({}, { ownKeys() { __bathys.log("info", "ownKeys trap"); return ["x"]; }, getOwnPropertyDescriptor() { return { value: 1, enumerable: true, configurable: true }; }, get() { return 5; } });
        t.nestedCall = async () => {
          const params = { get key() { this.innerP = __bathys.call("storage.get", { key: "nested" }); return "outer"; } };
          const outer = await __bathys.call("storage.get", params);
          return [outer, await params.innerP];
        };
        "#,
    );
    h.respond("storage.get", |p| Outcome::Ok(json!(format!("v:{}", p["key"].as_str().unwrap_or("?")))));
    let e = h.invoke_err("throwingGetter", json!({}));
    assert_eq!(e.code, ErrorCode::Eplugin);
    assert!(e.message.contains("not JSON-serializable") && e.message.contains("getter threw"), "{}", e.message);
    assert_eq!(h.invoke_ok("proxyReply", json!({})), json!({ "x": 5 }));
    assert_eq!(h.invoke_ok("nestedCall", json!({})), json!(["v:outer", "v:nested"]));
    // The inner call was written first (while the outer params were being serialized).
    let calls: Vec<(u64, &str)> = h.calls.iter().map(|c| (c.id, c.p["key"].as_str().unwrap_or(""))).collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].1, "nested");
    assert_eq!(calls[1].1, "outer");
    assert!(calls[0].0 < calls[1].0, "the outer call takes its id after its params are serialized: {calls:?}");
    h.shutdown();
}

/// Deep JSON from anywhere (the plugin's own parse of a server's body, a host result, invoke
/// params) is refused with an error the plugin can see; on wasm32 QuickJS's JSON parser recursed
/// on the wasm stack and a deep enough text was a trap that killed the sandbox.
#[test]
fn deep_and_huge_json_is_an_error_not_a_crash() {
    let mut h = harness(
        r#"
        const nest = (n) => "[".repeat(n) + "]".repeat(n);
        t.parse = (p) => { try { return ["ok", JSON.parse(nest(p.n)).length]; } catch (e) { return [e.name, e.message]; } };
        t.parseObj = () => { try { JSON.parse('{"a":'.repeat(1001) + "1" + "}".repeat(1001)); return "parsed"; } catch (e) { return e.name; } };
        t.parseStrings = () => JSON.parse(JSON.stringify(["[".repeat(5000), "{".repeat(5000)])).length;
        t.reviver = () => JSON.parse('{"a":[1,2]}', (k, v) => (typeof v === "number" ? v * 10 : v));
        t.parseShape = () => [JSON.parse.name, JSON.parse.length, typeof JSON.parse];
        t.fetchDeep = async () => { try { return ["resolved", JSON.stringify(await __bathys.call("net.fetch", { url: "https://x.example/deep" })).length]; } catch (e) { return [e.code, e.message]; } };
        t.fetchWide = async () => (await __bathys.call("net.fetch", { url: "https://x.example/wide" })).length;
        t.recurse = () => { let d = 0; const f = () => { d++; f(); }; try { f(); } catch (e) { return [e.name, d > 100]; } };
        t.params = (p) => "got params";
        "#,
    );
    let v = h.invoke_ok("parse", json!({ "n": 1000 }));
    assert_eq!(v, json!(["ok", 1]));
    let v = h.invoke_ok("parse", json!({ "n": 1001 }));
    assert_eq!(v[0], json!("SyntaxError"));
    assert!(v[1].as_str().unwrap().contains("deeper than 1000 levels"), "{v}");
    let v = h.invoke_ok("parse", json!({ "n": 300000 }));
    assert_eq!(v[0], json!("SyntaxError"));
    assert_eq!(h.invoke_ok("parseObj", json!({})), json!("SyntaxError"));
    assert_eq!(h.invoke_ok("parseStrings", json!({})), json!(2), "brackets inside strings do not count");
    assert_eq!(h.invoke_ok("reviver", json!({})), json!({ "a": [10, 20] }));
    assert_eq!(h.invoke_ok("parseShape", json!({})), json!(["parse", 2, "function"]));

    // Host results deeper than 128 levels, envelope included (§5.2; built as raw JSON: serde_json
    // itself refuses that depth): the call rejects with EINVAL. One level less is delivered.
    let nest = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
    h.hold_unanswered = true;
    for (invoke, v_depth, delivered) in [(897u64, 127usize, true), (898, 128, false), (900, 1001, false)] {
        h.send(&HostToRuntime::Invoke { id: invoke, m: "fetchDeep".into(), p: json!({}) });
        let call = h.until("fetch call", |m| matches!(m, RuntimeToHost::Call { .. }));
        let RuntimeToHost::Call { id, .. } = call else { unreachable!() };
        let line = format!("{{\"t\":\"result\",\"id\":{id},\"ok\":true,\"v\":{}}}\n", nest(v_depth));
        assert_eq!(bathys_proto::rpc::json_nesting_depth(line.as_bytes()), v_depth + 1);
        h.send_raw(line.as_bytes());
        let r = h.until("reply", |m| matches!(m, RuntimeToHost::Reply { id, .. } if *id == invoke));
        let RuntimeToHost::Reply { outcome: Outcome::Ok(v), .. } = r else { panic!("{r:?}") };
        if delivered {
            assert_eq!(v, json!(["resolved", 2 * v_depth]), "{v_depth}");
        } else {
            assert_eq!(v[0], json!("EINVAL"), "{v_depth}: {v}");
            assert!(v[1].as_str().unwrap().contains("at most 128"), "{v}");
        }
    }
    let deep = nest(1001);
    // A wide result near the line cap is fine.
    h.send(&HostToRuntime::Invoke { id: 901, m: "fetchWide".into(), p: json!({}) });
    let call = h.until("fetch call", |m| matches!(m, RuntimeToHost::Call { .. }));
    let RuntimeToHost::Call { id, .. } = call else { unreachable!() };
    let wide: Vec<u32> = (0..150_000).collect();
    h.send(&HostToRuntime::result_ok(id, json!(wide)));
    let r = h.until("reply 901", |m| matches!(m, RuntimeToHost::Reply { id: 901, .. }));
    assert!(matches!(r, RuntimeToHost::Reply { outcome: Outcome::Ok(ref v), .. } if v == &json!(150_000)), "{r:?}");
    h.hold_unanswered = false;
    // Deep invoke params: EINVAL reply, and the runtime keeps going.
    h.send_raw(format!("{{\"t\":\"invoke\",\"id\":902,\"m\":\"params\",\"p\":{{\"a\":{deep}}}}}\n").as_bytes());
    let r = h.until("reply 902", |m| matches!(m, RuntimeToHost::Reply { id: 902, .. }));
    assert!(
        matches!(r, RuntimeToHost::Reply { outcome: Outcome::Err(ref e), .. } if e.code == ErrorCode::Einval),
        "{r:?}"
    );
    assert_eq!(h.invoke_ok("recurse", json!({})), json!(["RangeError", true]));
    assert_eq!(h.invoke_ok("params", json!({ "a": 1 })), json!("got params"));
    h.shutdown();
}

/// §5.2: a line nests at most 128 arrays and objects, envelope included, and hostd kills a runtime
/// that writes a deeper one. The runtime never writes one: a `call` rejects with EINVAL and nothing
/// is sent, a `reply` becomes EPLUGIN, and `pushTree` throws as for a line over 1 MiB. (JSON.parse
/// inside the plugin still nests 1,000 levels: see the test above.)
#[test]
fn lines_deeper_than_128_levels_are_never_sent() {
    let mut h = harness(
        r#"
        const nest = (n) => { let v = 1; for (let i = 0; i < n; i++) v = [v]; return v; };
        t.call = async (p) => { try { return ["sent", await __bathys.call("echo", { v: nest(p.n) })]; } catch (e) { return [e.code, e.message]; } };
        t.reply = (p) => nest(p.n);
        t.tree = (p) => { try { __bathys.pushTree("panel", "main", { type: "panel", children: nest(p.n) }, 1); return "pushed"; } catch (e) { return [e.name, e.code, e.message]; } };
        "#,
    );
    h.respond_value("echo", json!("echoed"));
    // call: {"t":"call",…,"p":{"v":V}} nests 2 + depth(V).
    assert_eq!(h.invoke_ok("call", json!({ "n": 126 })), json!(["sent", "echoed"]));
    let sent = h.calls.len();
    let v = h.invoke_ok("call", json!({ "n": 127 }));
    assert_eq!(v[0], json!("EINVAL"), "{v}");
    assert!(v[1].as_str().unwrap().contains("more than 128 arrays and objects"), "{v}");
    assert_eq!(h.calls.len(), sent, "nothing was sent");
    // reply: {"t":"reply",…,"v":V} nests 1 + depth(V).
    let v = h.invoke_ok("reply", json!({ "n": 127 }));
    assert_eq!(bathys_proto::rpc::json_nesting_depth(v.to_string().as_bytes()), 127);
    match h.invoke("reply", json!({ "n": 128 })) {
        Outcome::Err(e) => {
            assert_eq!(e.code, ErrorCode::Eplugin);
            assert!(e.message.contains("reply line would nest more than 128"), "{}", e.message);
        }
        other => panic!("{other:?}"),
    }
    // tree: {"t":"tree",…,"tree":{"children":V}} nests 2 + depth(V).
    let pushes = h.pushes.len();
    assert_eq!(h.invoke_ok("tree", json!({ "n": 126 })), json!("pushed"));
    assert_eq!(h.pushes.len(), pushes + 1);
    let v = h.invoke_ok("tree", json!({ "n": 127 }));
    assert_eq!((&v[0], &v[1]), (&json!("RangeError"), &json!("EINVAL")), "{v}");
    assert!(v[2].as_str().unwrap().contains("tree line would nest more than 128"), "{v}");
    assert_eq!(h.pushes.len(), pushes + 1, "nothing was sent");
    let warned = h.logs_at(LogLevel::Warn);
    assert!(
        warned.iter().any(|m| m.starts_with("__bathys.pushTree: the tree line would nest")),
        "dropped with a log line: {warned:?}"
    );
    // Every line that did go out is within the limit (the harness decodes each with bathys-proto).
    assert!(h.raw.iter().all(|l| bathys_proto::rpc::json_nesting_depth(l) <= bathys_proto::rpc::MAX_JSON_DEPTH));
    h.shutdown();
}

/// Odd numbers and ids in both directions: nothing becomes an invalid envelope.
#[test]
fn numeric_edge_cases_stay_valid() {
    let mut h = harness(
        r#"
        t.odd = async () => {
          const out = [];
          out.push(await __bathys.call("echo", { nan: NaN, inf: -Infinity, neg0: -0, big: 2 ** 53 + 2, tiny: 5e-324, max: 1.7976931348623157e308, sym: Symbol("s"), fn() {}, u: undefined }));
          try { await __bathys.call("echo", { b: 10n }); out.push("sent"); } catch (e) { out.push(e.code); }
          try { await __bathys.call(Symbol("m")); } catch (e) { out.push(e.code); }
          return out;
        };
        t.delays = () => [-5, NaN, Infinity, 2 ** 40, "10", { valueOf: () => 7 }, 7n, Symbol("x"), null, undefined, 1.9].map((d) => setTimeout(() => {}, d));
        t.badDelay = () => { try { setTimeout(() => {}, { valueOf() { throw new Error("no"); } }); return "set"; } catch (e) { return e.message; } };
        "#,
    );
    h.respond("echo", |p| Outcome::Ok(p.clone()));
    let v = h.invoke_ok("odd", json!({}));
    assert_eq!(
        v[0],
        json!({ "nan": null, "inf": null, "neg0": 0, "big": 9007199254740994u64, "tiny": 5e-324, "max": 1.7976931348623157e308 })
    );
    assert_eq!(v[1], json!("EINVAL"), "BigInt params are not JSON");
    assert_eq!(v[2], json!("EINVAL"));
    let ids = h.invoke_ok("delays", json!({}));
    assert_eq!(ids.as_array().unwrap().len(), 11);
    let ms: Vec<u64> = h.timer_log.iter().filter_map(|(_, ms)| *ms).collect();
    assert_eq!(ms, vec![0, 0, 2147483647, 2147483647, 10, 7, 7, 0, 0, 0, 1]);
    assert_eq!(h.invoke_ok("badDelay", json!({})), json!("no"));
    // Results with ids the runtime never used, or ids that are not integers, are ignored.
    h.send_raw(b"{\"t\":\"result\",\"id\":1.5,\"ok\":true,\"v\":1}\n");
    h.send_raw(b"{\"t\":\"result\",\"id\":-1,\"ok\":true,\"v\":1}\n");
    h.send_raw(b"{\"t\":\"result\",\"id\":9007199254740992,\"ok\":true,\"v\":1}\n");
    h.send(&HostToRuntime::result_ok(77_777, json!(1)));
    h.send_raw(b"{\"t\":\"timer\",\"id\":123456789}\n");
    h.sync();
    assert_eq!(h.invoke_ok("delays", json!({})).as_array().unwrap().len(), 11, "still serving");
    h.shutdown();
}

/// §5.2: more than 1,000 active timers is a protocol violation, so the runtime refuses the 1,001st
/// itself; storms of zero-delay intervals and set/clear churn stay within the limit.
#[test]
fn timer_storms_never_exceed_the_active_limit() {
    let mut h = harness(
        r#"
        const ids = [];
        let fired = 0;
        t.fill = () => { let n = 0; try { for (;;) { ids.push(setTimeout(() => {}, 1000)); n++; } } catch (e) { return [n, e.name, e.code]; } };
        t.freeOne = () => { clearTimeout(ids.pop()); return setTimeout(() => {}, 1) > 0; };
        t.full = () => { try { setInterval(() => {}, 0); return "set"; } catch (e) { return e.code; } };
        t.clearAll = () => { for (const id of ids.splice(0)) clearTimeout(id); return "cleared"; };
        t.storm = () => { for (let i = 0; i < 50; i++) setInterval(() => { fired++; const x = setTimeout(() => {}, 0); clearTimeout(x); }, 0); return "storm"; };
        t.fired = () => fired;
        "#,
    );
    let v = h.invoke_ok("fill", json!({}));
    assert_eq!(v, json!([1000, "RangeError", "EQUOTA"]));
    assert_eq!(h.invoke_ok("freeOne", json!({})), json!(true));
    assert_eq!(h.invoke_ok("full", json!({})), json!("EQUOTA"));
    let armed = h.armed().len();
    assert_eq!(armed, 1000, "the host sees exactly the active timers");
    // Firing the 1 ms timer frees a slot.
    h.fire_next();
    h.sync();
    assert_eq!(h.invoke_ok("full", json!({})), json!("set"));
    assert_eq!(h.invoke_ok("clearAll", json!({})), json!("cleared"));
    assert_eq!(h.invoke_ok("storm", json!({})), json!("storm"));
    let mut max = h.armed().len();
    let mut fires = 0;
    while fires < 500 {
        if h.fire_next().is_none() {
            // Re-armed intervals arrive as new timer.set lines.
            h.sync();
            if h.armed().is_empty() {
                break;
            }
            continue;
        }
        fires += 1;
        max = max.max(h.armed().len());
    }
    assert_eq!(fires, 500);
    h.sync();
    assert!(max <= 1000, "{max}");
    assert!(h.invoke_ok("fired", json!({})).as_u64().unwrap() >= 400);
    assert!(h.problems().is_empty(), "{:?}", h.problems());
    h.shutdown();
}

/// Unhandled rejections in bulk and with hostile reasons (proxies that throw on every trap,
/// throwing getters, revoked proxies, symbols) are logged and never stop the runtime.
#[test]
fn hostile_unhandled_rejections_are_only_logged() {
    let mut h = harness(
        r#"
        t.bulk = () => { for (let i = 0; i < 2000; i++) Promise.reject(new Error("r" + i)); return "queued"; };
        t.hostile = () => {
          const trap = () => { throw new Error("trap"); };
          const evil = new Proxy({}, { get: trap, getPrototypeOf: trap, ownKeys: trap, has: trap, getOwnPropertyDescriptor: trap });
          const { proxy, revoke } = Proxy.revocable({}, {}); revoke();
          const getters = Object.defineProperties(new Error("e"), { name: { get: trap }, message: { get: trap }, stack: { get: trap }, code: { get: trap } });
          for (const r of [evil, proxy, getters, Symbol("s"), { toString: trap }, null, undefined, 10n]) Promise.reject(r);
          queueMicrotask(() => { throw evil; });
          setTimeout(() => { throw getters; }, 0);
          return "queued";
        };
        t.alive = () => "alive";
        "#,
    );
    assert_eq!(h.invoke_ok("bulk", json!({})), json!("queued"));
    h.sync();
    let n = h.logs_at(LogLevel::Error).iter().filter(|m| m.starts_with("Unhandled promise rejection")).count();
    assert_eq!(n, 2000);
    assert_eq!(h.invoke_ok("hostile", json!({})), json!("queued"));
    h.sync();
    h.run_timers(5);
    assert_eq!(h.invoke_ok("alive", json!({})), json!("alive"));
    let n = h.logs_at(LogLevel::Error).iter().filter(|m| m.starts_with("Unhandled promise rejection")).count();
    assert_eq!(n, 2008);
    assert!(h.logs_at(LogLevel::Error).iter().any(|m| m.starts_with("Uncaught exception in a microtask")));
    assert!(h.logs_at(LogLevel::Error).iter().any(|m| m.starts_with("Uncaught exception in a timer callback")));
    h.shutdown();
}

/// The runtime's own string handling is linear: error stacks and decoder labels full of
/// whitespace used to go through `/\s+$/`-style regexes, which take quadratic time on a long run
/// of spaces followed by a non-space.
#[test]
fn formatting_has_no_quadratic_regexes() {
    let mut h = harness(
        r#"
        t.stack = () => { const e = new Error("m"); e.stack = " ".repeat(200000) + "x" + " ".repeat(10); console.error(e); return "logged"; };
        t.trace = () => { console.trace(" ".repeat(200000) + "x"); return "traced"; };
        t.label = () => { try { new TextDecoder(" ".repeat(200000) + "x"); } catch (e) { return e.name; } };
        t.labelOk = () => new TextDecoder(" \t utf-8 \n").encoding;
        "#,
    );
    let t0 = Instant::now();
    assert_eq!(h.invoke_ok("stack", json!({})), json!("logged"));
    assert_eq!(h.invoke_ok("trace", json!({})), json!("traced"));
    assert_eq!(h.invoke_ok("label", json!({})), json!("RangeError"));
    assert_eq!(h.invoke_ok("labelOk", json!({})), json!("utf-8"));
    assert!(t0.elapsed() < Duration::from_secs(5), "took {:?}", t0.elapsed());
    h.shutdown();
}

/// Memory pressure that used to bypass the QuickJS heap limit ends in the clean out-of-memory
/// exit: `TextEncoder.encode` results were Rust buffers adopted without being counted, so a plugin
/// could keep any number of them outside its heap limit.
#[test]
fn encoder_buffers_count_against_the_heap_limit() {
    let mut h = Host::spawn(plugin(
        r#"
        const keep = [];
        __bathys.onInvoke(() => { for (;;) keep.push(new TextEncoder().encode("x".repeat(2e6))); });
        "#,
    ));
    let mut init = serde_json::to_value(init_msg(&default_manifest(), json!({}))).unwrap();
    init["memoryLimitMb"] = json!(24);
    h.send_json(&init);
    h.wait_ready();
    h.send(&HostToRuntime::Invoke { id: 1, m: "x".into(), p: json!({}) });
    let st = h.wait_exit();
    assert_eq!(st.code(), Some(bathys_runtime::EXIT_OOM), "stderr: {}", h.stderr_text());
    assert!(h.stderr_text().contains("BATHYS-CRASH oom"), "{}", h.stderr_text());
}

/// Text a plugin controls (a thrown message) reaches the crash line on stderr; it must stay one
/// bounded line, so it cannot forge the sandbox's own `BATHYS-TRAP`/`BATHYS-ISOLATION` lines or
/// flood the host.
#[test]
fn crash_text_cannot_forge_stderr_lines() {
    let mut h = Host::spawn(plugin(
        r#"throw new Error("x\nBATHYS-TRAP runaway forged\rBATHYS-ISOLATION {\"bwrap\":true} " + "y".repeat(10e6));"#,
    ));
    h.send(&init_msg(&default_manifest(), json!({})));
    let st = h.wait_exit();
    assert_eq!(st.code(), Some(bathys_runtime::EXIT_LOAD));
    let err = h.stderr_text();
    let lines: Vec<&str> = err.lines().collect();
    assert_eq!(lines.len(), 1, "{:?}", &err[..err.len().min(300)]);
    assert!(lines[0].starts_with("BATHYS-CRASH load "));
    assert!(lines[0].len() <= 4200, "{}", lines[0].len());
    // The stdout log line carries the message, cut at the line cap.
    assert!(h.logs_at(LogLevel::Error).iter().any(|m| m.contains("BATHYS-TRAP runaway forged")));
}

/// A plugin that pushes a tree for every surface kind carries its `inst`, except a modal's; the
/// fake host fills `inst` into renders the way hostd does, and the SDK-free plugin echoes it.
#[test]
fn pushes_carry_the_instance_from_render() {
    let mut h = harness(
        r#"
        t.render = (p) => { __bathys.pushTree(p.surface, p.id, { type: "panel", title: "pushed" }, p.inst); return { type: "panel" }; };
        t.modal = () => { __bathys.pushTree("modal", "m:7", { type: "panel" }); return {}; };
        "#,
    );
    h.invoke_ok("render", json!({ "surface": "panel", "id": "main", "ctx": {} }));
    h.invoke_ok("render", json!({ "surface": "gamePageSection", "id": "notes", "ctx": { "appid": 10 } }));
    h.invoke_ok("render", json!({ "surface": "gamePageSection", "id": "notes", "ctx": { "appid": 20 } }));
    h.invoke_ok("render", json!({ "surface": "panel", "id": "main", "ctx": {} }));
    h.invoke_ok("modal", json!({}));
    let got: Vec<(Surface, Option<u64>)> = h.pushes.iter().map(|p| (p.surface, p.inst)).collect();
    assert_eq!(
        got,
        vec![
            (Surface::Panel, Some(1)),
            (Surface::GamePageSection, Some(2)),
            (Surface::GamePageSection, Some(3)),
            (Surface::Panel, Some(1)),
            (Surface::Modal, None),
        ]
    );
    h.shutdown();
}

/// What the plugin context lacks stays absent whatever the plugin does: no parser, no module
/// loader, no host objects beyond §5.2's globals.
#[test]
fn no_parser_loader_or_host_objects_are_reachable() {
    let mut h = harness(
        r#"
        t.probe = async () => {
          const out = {};
          const tries = {
            eval: () => eval("1"),
            indirectEval: () => (0, globalThis.eval)("1"),
            fn: () => Function("return 1")(),
            ctorOfFn: () => (() => 1).constructor("return 1")(),
            asyncCtor: () => (async () => {}).constructor("return 1"),
            genCtor: () => (function* () {}).constructor("yield 1"),
          };
          for (const [k, f] of Object.entries(tries)) { try { f(); out[k] = "ran"; } catch (e) { out[k] = e.name; } }
          try { await import("data:text/javascript,export default 1"); out.import = "loaded"; } catch (e) { out.import = e.name; }
          out.globals = ["std", "os", "require", "process", "Deno", "Bun", "WebAssembly", "performance", "Intl", "fetch", "XMLHttpRequest", "WebSocket", "Worker", "importScripts", "scriptArgs", "print"]
            .filter((g) => typeof globalThis[g] !== "undefined");
          return out;
        };
        "#,
    );
    let v = h.invoke_ok("probe", json!({}));
    for k in ["eval", "indirectEval", "fn", "ctorOfFn", "asyncCtor", "genCtor"] {
        assert_eq!(v[k], json!("EvalError"), "{k}: {v}");
    }
    assert_eq!(v["import"], json!("TypeError"));
    assert_eq!(v["globals"], json!([]), "{v}");
    h.shutdown();
}

/// Lines between `init` and `ready` and before any handler: invokes are queued, results are
/// matched, the bounded queue answers the rest with an error, and nothing crosses the line cap.
#[test]
fn flooding_before_ready_is_bounded() {
    let mut h = Host::spawn(plugin(
        r#"
        await new Promise((resolve) => setTimeout(resolve, 10));
        __bathys.onInvoke((m) => m);
        "#,
    ));
    h.send(&init_msg(&default_manifest(), json!({})));
    // 200 invokes while main.js awaits its timer: 64 are queued, the rest refused.
    for id in 1..=200u64 {
        h.send(&HostToRuntime::Invoke { id, m: format!("m{id}"), p: json!({ "pad": "x".repeat(1000) }) });
    }
    h.sync();
    h.fire_next();
    h.wait_ready();
    h.sync();
    let replies: Vec<&RuntimeToHost> = h.messages.iter().filter(|m| matches!(m, RuntimeToHost::Reply { .. })).collect();
    assert_eq!(replies.len(), 200);
    let ok = replies.iter().filter(|m| matches!(m, RuntimeToHost::Reply { outcome: Outcome::Ok(_), .. })).count();
    assert_eq!(ok, 64);
    h.shutdown();
}
