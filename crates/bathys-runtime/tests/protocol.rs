// SPDX-License-Identifier: MIT
//! The §5.2 protocol end to end: every message type in both directions, call/result and
//! invoke/reply pairing, rejection mapping, timers, trees, logs, the 1 MiB line cap, lone
//! surrogates and malformed input.

mod common;

use bathys_proto::manifest::Surface;
use bathys_proto::rpc::{ErrorCode, HostToRuntime, LogLevel, Outcome, RuntimeToHost, MAX_LINE_BYTES};
use common::*;
use serde_json::{json, Value};

/// A raw plugin whose invoke handler runs named test functions.
fn harness(body: &str) -> Host {
    Host::ready(&format!(
        "const t = {{}};\n{body}\n__bathys.onInvoke((m, p) => {{ const f = t[m]; if (!f) throw Object.assign(new Error(`no test ${{m}}`), {{ code: 'EINVAL' }}); return f(p); }});\n"
    ))
}

#[test]
fn init_ready_and_startup_log() {
    let mut h = Host::spawn(plugin("__bathys.onInvoke(() => 1);"));
    h.send(&init_msg(&default_manifest(), json!({ "a": 1 })));
    h.wait_ready();
    // The first message is `ready` for a plugin that logs nothing and calls nothing.
    assert_eq!(h.messages[0], RuntimeToHost::Ready);
    h.sync();
    let debug = h.logs_at(LogLevel::Debug);
    assert!(debug.iter().any(|m| m.starts_with("runtime: ready in ")), "{debug:?}");
    assert!(h.problems().is_empty(), "{:?}", h.problems());
    h.shutdown();
}

#[test]
fn bridge_shape_matches_spec() {
    let mut h = harness(
        r#"
        t.shape = () => {
          const b = globalThis.__bathys;
          return {
            keys: Object.keys(b).sort(),
            version: b.version,
            locale: b.locale,
            api: b.api,
            layers: b.layers,
            id: b.manifest.id,
            frozen: Object.isFrozen(b) && Object.isFrozen(b.manifest) && Object.isFrozen(b.manifest.contributes),
            types: [typeof b.call, typeof b.onInvoke, typeof b.pushTree, typeof b.log],
            writable: Object.getOwnPropertyDescriptor(globalThis, "__bathys").writable,
          };
        };
        "#,
    );
    let v = h.invoke_ok("shape", json!({}));
    assert_eq!(
        v,
        json!({
            "keys": ["api", "call", "layers", "locale", "log", "manifest", "onInvoke", "pushTree", "utcOffsetMin", "utcOffsets", "version"],
            "version": 1,
            "locale": "en",
            "api": bathys_proto::HOST_API_VERSION_STR,
            "layers": { "l0": true, "l1": true, "l2": false, "l3": false },
            "id": "io.github.test.runtime",
            "frozen": true,
            "types": ["function", "function", "function", "function"],
            "writable": false,
        })
    );
    h.shutdown();
}

#[test]
fn init_v11_fields_are_accepted() {
    let mut h = Host::spawn(plugin("__bathys.onInvoke(() => [__bathys.steamLanguage, __bathys.locale]);"));
    let mut init = serde_json::to_value(init_msg(&default_manifest(), json!({}))).unwrap();
    init["steamLanguage"] = json!("german");
    init["locale"] = json!("de");
    init["memoryLimitMb"] = json!(32);
    init["futureField"] = json!({ "x": 1 });
    h.send_json(&init);
    h.wait_ready();
    assert_eq!(h.invoke_ok("x", json!({})), json!(["german", "de"]));
    h.sync();
    let debug = h.logs_at(LogLevel::Debug).join("\n");
    assert!(debug.contains("of 24576 KiB"), "32 MB sandbox -> 24 MiB heap: {debug}");
    h.shutdown();
}

/// Phase D (§5.6): `utcOffsetMin` and `utcOffsets` reach the plugin, for the local `Date` methods of the Decky stand-ins.
#[test]
fn init_utc_offsets_reach_the_plugin() {
    let mut h = Host::spawn(plugin("__bathys.onInvoke(() => [__bathys.utcOffsetMin, __bathys.utcOffsets]);"));
    let mut init = serde_json::to_value(init_msg(&default_manifest(), json!({}))).unwrap();
    init["utcOffsetMin"] = json!(-210);
    init["utcOffsets"] = json!([[0, -210], [1_000, -150]]);
    h.send_json(&init);
    h.wait_ready();
    assert_eq!(h.invoke_ok("x", json!({})), json!([-210, [[0, -210], [1_000, -150]]]));
    // The device's time zone changed: `zone` replaces both, frozen as init's are.
    h.send(&HostToRuntime::Zone { utc_offset_min: 60, utc_offsets: Some(vec![(0, 60), (2_000, 120)]) });
    assert_eq!(h.invoke_ok("x", json!({})), json!([60, [[0, 60], [2_000, 120]]]));
    h.send(&HostToRuntime::Zone { utc_offset_min: 330, utc_offsets: None });
    assert_eq!(h.invoke_ok("x", json!({})), json!([330, null]));
    h.shutdown();
}

#[test]
fn calls_and_results_pair_by_id() {
    let mut h = harness(
        r#"
        t.calls = async () => {
          const [a, b, c] = await Promise.all([
            __bathys.call("storage.get", { key: "a" }),
            __bathys.call("storage.get", { key: "b" }),
            __bathys.call("settings.get"),
          ]);
          let err;
          try { await __bathys.call("storage.get", { key: "denied" }); } catch (e) { err = { code: e.code, message: e.message, isError: e instanceof Error }; }
          let bad;
          try { await __bathys.call("storage.get", { key: "future" }); } catch (e) { bad = e.code; }
          return { a, b, c, err, bad };
        };
        "#,
    );
    h.respond("storage.get", |p| match p["key"].as_str().unwrap() {
        "a" => Outcome::Ok(json!("A")),
        "b" => Outcome::Ok(json!({ "nested": [1, 2.5, null, true] })),
        "denied" => {
            Outcome::Err(bathys_proto::rpc::RpcError::new(ErrorCode::Eperm, "permission storage is not granted"))
        }
        _ => Outcome::Err(bathys_proto::rpc::RpcError::new(ErrorCode::Enotsup, "not here")),
    });
    h.respond_value("settings.get", json!({ "fontSize": 14 }));
    let v = h.invoke_ok("calls", json!({}));
    assert_eq!(
        v,
        json!({
            "a": "A",
            "b": { "nested": [1, 2.5, null, true] },
            "c": { "fontSize": 14 },
            "err": { "code": "EPERM", "message": "permission storage is not granted", "isError": true },
            "bad": "ENOTSUP",
        })
    );
    // Ids are distinct and increasing; params default to {}.
    let ids: Vec<u64> = h.calls.iter().map(|c| c.id).collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);
    assert_eq!(h.calls[2], Call { id: 3, m: "settings.get".into(), p: json!({}) });
    h.shutdown();
}

#[test]
fn results_out_of_order_and_unknown_codes() {
    let mut h = harness(
        r#"
        t.start = () => {
          globalThis.out = [];
          for (const k of ["x", "y", "z"]) __bathys.call("storage.get", { key: k }).then((v) => out.push(v), (e) => out.push(e.code + ":" + e.message));
          return null;
        };
        t.get = () => out;
        "#,
    );
    h.hold_unanswered = true;
    assert_eq!(h.invoke_ok("start", json!({})), Value::Null);
    h.sync();
    assert_eq!(h.held.len(), 3);
    let ids: Vec<u64> = h.held.iter().map(|c| c.id).collect();
    // Answer in reverse order, one with a code the runtime does not know (passed through), one
    // with no `v` (null), plus a result for an id nobody waits for (ignored).
    h.send_json(&json!({ "t": "result", "id": ids[2], "ok": false, "e": { "code": "EFUTURE", "message": "m" } }));
    h.send_json(&json!({ "t": "result", "id": ids[1], "ok": true }));
    h.send(&HostToRuntime::result_ok(999, json!(1)));
    h.send(&HostToRuntime::result_ok(ids[0], json!([1])));
    h.sync();
    assert_eq!(h.invoke_ok("get", json!({})), json!(["EFUTURE:m", null, [1]]));
    assert!(h.problems().is_empty(), "{:?}", h.problems());
    h.shutdown();
}

/// Phase D (§5.5): a `backend.call` result over the inline rule comes as `part` lines whose data, joined in order, is
/// the value's JSON text, then the result with `"v":null`. The parts of two calls may interleave; a part for no
/// pending call is dropped; a result over 16 MiB fails with `EQUOTA` and what follows of it is dropped; the joined
/// text keeps the nesting rule of the line it completes (`EINVAL`); an error result after parts is that error.
#[test]
fn part_lines_join_into_the_result() {
    let mut h = harness(
        r#"
        t.start = () => {
          globalThis.out = {};
          for (const k of ["a", "b", "big", "over", "deep", "deeper", "err"])
            __bathys.call("backend.call", { method: k }).then(
              (v) => (out[k] = k === "big" ? v.length : k.startsWith("deep") ? "joined" : v),
              (e) => (out[k] = e.code));
          return null;
        };
        t.get = () => out;
        "#,
    );
    let part = |h: &mut Host, id: u64, data: &str| h.send(&HostToRuntime::Part { id, data: data.to_owned() });
    part(&mut h, 1, "\"before the call\"");
    h.hold_unanswered = true;
    assert_eq!(h.invoke_ok("start", json!({})), Value::Null);
    h.sync();
    let id: Vec<u64> = h.held.iter().map(|c| c.id).collect();
    assert_eq!(id[0], 1, "the part sent before call 1 was made is dropped");
    part(&mut h, id[0], r#"{"text":"é \"quo"#);
    part(&mut h, id[1], "[1,");
    part(&mut h, id[0], r#"ted\"","n":[1,2"#);
    part(&mut h, id[1], "2]");
    part(&mut h, id[0], "]}");
    h.send(&HostToRuntime::result_ok(id[1], Value::Null));
    h.send(&HostToRuntime::result_ok(id[0], Value::Null));
    let big = format!("\"{}\"", "x".repeat(2 << 20));
    for piece in big.as_bytes().chunks(768 << 10) {
        part(&mut h, id[2], std::str::from_utf8(piece).unwrap());
    }
    h.send(&HostToRuntime::result_ok(id[2], Value::Null));
    let piece = "x".repeat(768 << 10);
    for _ in 0..=(16 << 20) / (768 << 10) {
        part(&mut h, id[3], &piece);
    }
    h.send(&HostToRuntime::result_ok(id[3], Value::Null));
    for (i, n) in [(4, 127), (5, 128)] {
        part(&mut h, id[i], &("[".repeat(n) + &"]".repeat(n)));
        h.send(&HostToRuntime::result_ok(id[i], Value::Null));
    }
    part(&mut h, id[6], "[1");
    h.send(&HostToRuntime::result_err(id[6], ErrorCode::Eplugin, "ValueError: x"));
    h.sync();
    assert_eq!(
        h.invoke_ok("get", json!({})),
        json!({"a": {"text": "é \"quoted\"", "n": [1, 2]}, "b": [1, 2], "big": 2 << 20, "over": "EQUOTA", "deep": "joined",
               "deeper": "EINVAL", "err": "EPLUGIN"})
    );
    assert!(h.problems().is_empty(), "{:?}", h.problems());
    h.shutdown();
}

#[test]
fn invoke_rejections_map_to_protocol_codes() {
    let mut h = harness(
        r#"
        t.ok = (p) => p;
        t.undef = () => undefined;
        t.nul = () => null;
        t.asyncValue = async () => { await null; return { deep: [1, "two"] }; };
        t.eperm = async () => { throw Object.assign(new Error("not allowed"), { code: "EPERM" }); };
        t.einval = () => { throw Object.assign(new Error("bad"), { code: "EINVAL" }); };
        t.unknownCode = () => Promise.reject(Object.assign(new Error("odd"), { code: "EWHAT" }));
        t.nodeCode = () => { throw Object.assign(new Error("eacces"), { code: "EACCES" }); };
        t.plain = () => { throw new TypeError("broken"); };
        t.string = () => { throw "just a string"; };
        t.undefinedReject = () => Promise.reject(undefined);
        t.emptyMessage = () => { throw new RangeError(); };
        t.longMessage = () => { throw new Error("x".repeat(100000)); };
        t.thenable = () => ({ then(res, rej) { rej({ code: "ETIMEDOUT", message: "slow" }); } });
        t.cyclic = () => { const a = {}; a.a = a; return a; };
        t.bigint = () => 1n;
        t.fn = () => () => 1;
        "#,
    );
    assert_eq!(h.invoke_ok("ok", json!({ "a": [1] })), json!({ "a": [1] }));
    // §5.2 v1.1: an invoke that returns nothing replies `{}`; an explicit null stays null.
    assert_eq!(h.invoke_ok("undef", json!({})), json!({}));
    assert_eq!(h.invoke_ok("nul", json!({})), Value::Null);
    assert_eq!(h.invoke_ok("asyncValue", json!({})), json!({ "deep": [1, "two"] }));
    assert_eq!(h.invoke_ok("fn", json!({})), json!({}));
    let cases = [
        ("eperm", ErrorCode::Eperm, "not allowed"),
        ("einval", ErrorCode::Einval, "bad"),
        ("unknownCode", ErrorCode::Eplugin, "odd"),
        ("nodeCode", ErrorCode::Eplugin, "eacces"),
        ("plain", ErrorCode::Eplugin, "broken"),
        ("string", ErrorCode::Eplugin, "just a string"),
        ("undefinedReject", ErrorCode::Eplugin, "undefined"),
        ("emptyMessage", ErrorCode::Eplugin, "RangeError"),
        ("thenable", ErrorCode::Etimedout, "slow"),
        ("missing", ErrorCode::Einval, "no test missing"),
    ];
    for (m, code, message) in cases {
        let e = h.invoke_err(m, json!({}));
        assert_eq!((e.code, e.message.as_str()), (code, message), "{m}");
    }
    let e = h.invoke_err("longMessage", json!({}));
    assert_eq!(e.code, ErrorCode::Eplugin);
    assert_eq!(e.message.chars().count(), 4096, "messages are clipped");
    for m in ["cyclic", "bigint"] {
        let e = h.invoke_err(m, json!({}));
        assert_eq!(e.code, ErrorCode::Eplugin, "{m}");
        assert!(e.message.contains("not JSON-serializable"), "{m}: {}", e.message);
    }
    h.shutdown();
}

/// v1.1 additions: the `ENOENT`/`EBUSY` codes pass through a rejected handler, and `pushTree`
/// accepts the `modal` surface (without `inst`). Checked on the raw lines.
#[test]
fn v11_error_codes_and_modal_surface() {
    let mut h = harness(
        r#"
        t.enoent = () => { throw Object.assign(new Error("gone"), { code: "ENOENT" }); };
        t.ebusy = () => Promise.reject(Object.assign(new Error("later"), { code: "EBUSY" }));
        t.modal = () => { __bathys.pushTree("modal", "m:1", { type: "panel", title: "Sure?" }); return {}; };
        "#,
    );
    h.lenient = true;
    for (id, m) in [(501, "enoent"), (502, "ebusy"), (503, "modal")] {
        h.send(&HostToRuntime::Invoke { id, m: m.into(), p: json!({}) });
    }
    h.sync();
    let lines = h.raw_json();
    let find = |pred: &dyn Fn(&Value) -> bool| lines.iter().find(|l| pred(l)).cloned();
    assert_eq!(
        find(&|l| l["t"] == "reply" && l["id"] == 501),
        Some(json!({ "t": "reply", "id": 501, "ok": false, "e": { "code": "ENOENT", "message": "gone" } }))
    );
    assert_eq!(
        find(&|l| l["t"] == "reply" && l["id"] == 502),
        Some(json!({ "t": "reply", "id": 502, "ok": false, "e": { "code": "EBUSY", "message": "later" } }))
    );
    assert_eq!(
        find(&|l| l["t"] == "tree"),
        Some(json!({ "t": "tree", "surface": "modal", "id": "m:1", "tree": { "type": "panel", "title": "Sure?" } }))
    );
    assert_eq!(
        find(&|l| l["t"] == "reply" && l["id"] == 503),
        Some(json!({ "t": "reply", "id": 503, "ok": true, "v": {} }))
    );
    h.lenient = false;
    h.shutdown();
}

#[test]
fn invokes_without_handler_and_odd_invokes() {
    let mut h = Host::spawn(plugin("console.log('no handler');"));
    h.send(&init_msg(&default_manifest(), json!({})));
    h.wait_ready();
    h.sync();
    assert!(h.logs_at(LogLevel::Warn).iter().any(|m| m.contains("registered no invoke handler")), "{:?}", h.logs);
    let e = h.invoke_err("render", json!({}));
    assert_eq!(e.code, ErrorCode::Eplugin);
    // Ids beyond 2^53 - 1 cannot round-trip through JavaScript, and a reply carrying one would be
    // a protocol violation itself (§5.2): logged, never answered.
    h.send_json(&json!({ "t": "invoke", "id": 9007199254740993u64, "m": "x", "p": {} }));
    h.sync();
    assert!(h.logs_at(LogLevel::Error).iter().any(|m| m.contains("invoke with id 9007199254740993")), "{:?}", h.logs);
    assert!(!h.messages.iter().any(|m| matches!(m, RuntimeToHost::Reply { id: 9007199254740993, .. })));
    // No `m`.
    h.send_json(&json!({ "t": "invoke", "id": 5 }));
    let r = h.until("reply", |m| matches!(m, RuntimeToHost::Reply { .. }));
    assert!(matches!(r, RuntimeToHost::Reply { id: 5, outcome: Outcome::Err(ref e) } if e.code == ErrorCode::Einval));
    h.shutdown();
}

#[test]
fn invoke_params_default_to_empty_object() {
    let mut h = harness("t.p = (p) => ({ p, t: typeof p });");
    h.send_json(&json!({ "t": "invoke", "id": 70, "m": "p" }));
    let r = h.until("reply", |m| matches!(m, RuntimeToHost::Reply { id: 70, .. }));
    assert_eq!(r, RuntimeToHost::reply_ok(70, json!({ "p": {}, "t": "object" })));
    h.send_json(&json!({ "t": "invoke", "id": 71, "m": "p", "p": null }));
    let r = h.until("reply", |m| matches!(m, RuntimeToHost::Reply { id: 71, .. }));
    assert_eq!(r, RuntimeToHost::reply_ok(71, json!({ "p": {}, "t": "object" })));
    h.shutdown();
}

#[test]
fn concurrent_invokes_reply_when_settled() {
    let mut h = harness(
        r#"
        t.slow = (p) => new Promise((res) => setTimeout(() => res("slow " + p.n), 50));
        t.fast = (p) => "fast " + p.n;
        "#,
    );
    h.send(&HostToRuntime::Invoke { id: 100, m: "slow".into(), p: json!({ "n": 1 }) });
    h.send(&HostToRuntime::Invoke { id: 101, m: "fast".into(), p: json!({ "n": 2 }) });
    let first = h.until("fast reply", |m| matches!(m, RuntimeToHost::Reply { .. }));
    assert_eq!(first, RuntimeToHost::reply_ok(101, json!("fast 2")));
    h.sync();
    assert_eq!(h.armed().len(), 1);
    h.fire_next();
    let second = h.until("slow reply", |m| matches!(m, RuntimeToHost::Reply { .. }));
    assert_eq!(second, RuntimeToHost::reply_ok(100, json!("slow 1")));
    h.shutdown();
}

#[test]
fn early_invokes_wait_for_ready_and_tla_works() {
    // Top-level await on a broker call and on a timer: `ready` waits for both.
    let mut h = Host::spawn(plugin(
        r#"
        const v = await __bathys.call("storage.get", { key: "boot" });
        await new Promise((r) => setTimeout(r, 10));
        __bathys.onInvoke((m) => ({ m, v }));
        "#,
    ));
    h.send(&init_msg(&default_manifest(), json!({})));
    let call = h.until("call", |m| matches!(m, RuntimeToHost::Call { .. }));
    let RuntimeToHost::Call { id, .. } = call else { unreachable!() };
    // An invoke sent before ready is answered after ready, by the handler main.js registers.
    h.send(&HostToRuntime::Invoke { id: 1, m: "early".into(), p: json!({}) });
    h.send(&HostToRuntime::result_ok(id, json!("booted")));
    h.until("timer.set", |m| matches!(m, RuntimeToHost::TimerSet { .. }));
    h.fire_next();
    h.wait_ready();
    let r = h.until("reply", |m| matches!(m, RuntimeToHost::Reply { .. }));
    assert_eq!(r, RuntimeToHost::reply_ok(1, json!({ "m": "early", "v": "booted" })));
    let pos = |pred: &dyn Fn(&RuntimeToHost) -> bool| h.messages.iter().position(pred).unwrap();
    assert!(pos(&|m| matches!(m, RuntimeToHost::Ready)) < pos(&|m| matches!(m, RuntimeToHost::Reply { .. })));
    h.shutdown();
}

#[test]
fn push_tree_validation_and_surfaces() {
    let mut h = harness(
        r#"
        t.push = () => {
          __bathys.pushTree("panel", "main", { type: "panel", children: [{ type: "text", text: "hi" }] }, 1);
          __bathys.pushTree("gamePageSection", "notes", { type: "panel" }, 2);
          __bathys.pushTree("quickAccessTab", "qam", { type: "panel", title: "Q" }, 3);
          const errors = [];
          for (const args of [["overlay", "x", {}, 1], ["panel", 7, {}, 1], ["panel", "main", "tree", 1], ["panel", "main", [1], 1], ["panel", "main", undefined, 1],
                              // v1.1: a surface instance needs its inst; a modal has none.
                              ["panel", "main", {}], ["panel", "main", {}, -1], ["panel", "main", {}, 1.5], ["panel", "main", {}, 2 ** 53], ["panel", "main", {}, "1"],
                              ["modal", "m:1", {}, 1]]) {
            try { __bathys.pushTree(...args); errors.push("no error"); } catch (e) { errors.push(e.name); }
          }
          const cyc = { type: "panel" }; cyc.self = cyc;
          try { __bathys.pushTree("panel", "main", cyc, 1); } catch (e) { errors.push(e.name); }
          return errors;
        };
        "#,
    );
    let errors = h.invoke_ok("push", json!({}));
    assert_eq!(errors, json!(vec!["TypeError"; 12]));
    let got: Vec<(Surface, &str, Option<u64>)> = h.pushes.iter().map(|p| (p.surface, p.id.as_str(), p.inst)).collect();
    assert_eq!(
        got,
        vec![
            (Surface::Panel, "main", Some(1)),
            (Surface::GamePageSection, "notes", Some(2)),
            (Surface::QuickAccessTab, "qam", Some(3))
        ]
    );
    assert_eq!(h.pushes[0].tree, json!({ "type": "panel", "children": [{ "type": "text", "text": "hi" }] }));
    // Trees are pushed in the same turn, before the reply.
    let tree_pos = h.messages.iter().position(|m| matches!(m, RuntimeToHost::Tree { .. })).unwrap();
    let reply_pos = h.messages.iter().position(|m| matches!(m, RuntimeToHost::Reply { .. })).unwrap();
    assert!(tree_pos < reply_pos);
    h.shutdown();
}

#[test]
fn timers_fire_in_host_order_with_args_and_clear() {
    let mut h = harness(
        r#"
        globalThis.order = [];
        t.setup = () => {
          const ids = {};
          ids.a = setTimeout((x, y) => order.push("a" + x + y), 30, 1, 2);
          ids.b = setTimeout(() => order.push("b"), 10);
          ids.c = setTimeout(() => order.push("c"), 10);
          ids.d = setTimeout(() => order.push("d"), 20);
          ids.cleared = setTimeout(() => order.push("never"), 5);
          clearTimeout(ids.cleared);
          ids.zero = setTimeout(() => {
            order.push("zero");
            setTimeout(() => order.push("nested"), 0);
          });
          ids.neg = setTimeout(() => order.push("neg"), -5);
          ids.nan = setTimeout(() => order.push("nan"), "soon");
          ids.big = setTimeout(() => order.push("big"), 1e12);
          let n = 0;
          ids.iv = setInterval(() => { order.push("iv" + (++n)); if (n === 3) clearInterval(ids.iv); }, 15);
          ids.throws = setTimeout(() => { order.push("throws"); throw new Error("timer boom"); }, 25);
          return ids;
        };
        t.order = () => order;
        t.badCallback = () => { try { setTimeout("order.push(1)", 1); } catch (e) { return e.name; } };
        t.clearUnknown = () => { clearTimeout(12345); clearInterval(undefined); clearTimeout("x"); return "ok"; };
        "#,
    );
    let ids = h.invoke_ok("setup", json!({}));
    h.sync();
    let id = |k: &str| ids[k].as_u64().unwrap();
    // timer.set for every timer in call order with normalized delays, then the clear.
    let sets: Vec<(u64, Option<u64>)> = h.timer_log.clone();
    assert_eq!(
        sets,
        vec![
            (id("a"), Some(30)),
            (id("b"), Some(10)),
            (id("c"), Some(10)),
            (id("d"), Some(20)),
            (id("cleared"), Some(5)),
            (id("cleared"), None),
            (id("zero"), Some(0)),
            (id("neg"), Some(0)),
            (id("nan"), Some(0)),
            (id("big"), Some(2147483647)),
            (id("iv"), Some(15)),
            (id("throws"), Some(25)),
        ]
    );
    let all: Vec<u64> =
        ["a", "b", "c", "d", "cleared", "zero", "neg", "nan", "big", "iv", "throws"].iter().map(|k| id(k)).collect();
    let mut uniq = all.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), all.len(), "timer ids are unique");

    // Fire everything except the 2^31 ms one.
    while h.armed().first() != Some(&id("big")) {
        h.fire_next();
        h.sync();
    }
    assert_eq!(
        h.invoke_ok("order", json!({})),
        json!(["zero", "neg", "nan", "nested", "b", "c", "iv1", "d", "throws", "a12", "iv2", "iv3"])
    );
    // The interval re-armed twice after firing and was not re-armed after clearInterval.
    let iv_sets = h.timer_log.iter().filter(|(t, ms)| *t == id("iv") && ms.is_some()).count();
    assert_eq!(iv_sets, 3);
    assert!(!h.timer_log.contains(&(id("iv"), None)), "a fired interval is not armed at the host, so no timer.clear");
    // The exception in a timer callback was logged, and later timers still ran.
    assert!(h
        .logs_at(LogLevel::Error)
        .iter()
        .any(|m| m.contains("Uncaught exception in a timer callback") && m.contains("timer boom")));
    // A stale timer message (already fired or cleared) is ignored.
    h.send(&HostToRuntime::Timer { id: id("cleared") });
    h.send(&HostToRuntime::Timer { id: id("b") });
    h.sync();
    assert_eq!(h.invoke_ok("order", json!({})).as_array().unwrap().len(), 12);
    assert_eq!(h.invoke_ok("badCallback", json!({})), json!("TypeError"));
    assert_eq!(h.invoke_ok("clearUnknown", json!({})), json!("ok"));
    h.shutdown();
}

#[test]
fn log_levels_and_console_mapping() {
    let mut h = harness(
        r#"
        t.log = () => {
          __bathys.log("debug", "d", 1);
          __bathys.log("info", "i", { a: [1, 2] });
          __bathys.log("warn", "w");
          __bathys.log("error", "e", new Error("boom"));
          console.debug("c-debug");
          console.log("c-log %s=%d %o", "x", 42, { k: "v" });
          console.info("c-info");
          console.warn("c-warn");
          console.error("c-error");
          console.assert(1 === 2, "math");
          console.count(); console.count();
          console.group("g"); console.log("inside"); console.groupEnd(); console.log("outside");
          let bad;
          try { __bathys.log("fatal", "x"); } catch (e) { bad = e.name; }
          return bad;
        };
        "#,
    );
    assert_eq!(h.invoke_ok("log", json!({})), json!("TypeError"));
    let logs: Vec<(LogLevel, String)> = h.logs.iter().filter(|(_, m)| !m.starts_with("runtime:")).cloned().collect();
    let expect: Vec<(LogLevel, &str)> = vec![
        (LogLevel::Debug, "d 1"),
        (LogLevel::Info, "i { a: [ 1, 2 ] }"),
        (LogLevel::Warn, "w"),
        (LogLevel::Debug, "c-debug"),
        (LogLevel::Info, "c-log x=42 { k: \"v\" }"),
        (LogLevel::Info, "c-info"),
        (LogLevel::Warn, "c-warn"),
        (LogLevel::Error, "c-error"),
        (LogLevel::Error, "Assertion failed: math"),
        (LogLevel::Info, "default: 1"),
        (LogLevel::Info, "default: 2"),
        (LogLevel::Info, "g"),
        (LogLevel::Info, "  inside"),
        (LogLevel::Info, "outside"),
    ];
    let mut got = logs.clone();
    // The error line carries a stack; check it separately.
    let err_pos = got.iter().position(|(_, m)| m.starts_with("e Error: boom")).expect("error log");
    let (lvl, err) = got.remove(err_pos);
    assert_eq!(lvl, LogLevel::Error);
    assert!(err.contains("\n    at "), "{err}");
    let got: Vec<(LogLevel, &str)> = got.iter().map(|(l, m)| (*l, m.as_str())).collect();
    assert_eq!(got, expect);
    h.shutdown();
}

#[test]
fn unhandled_rejections_and_microtask_errors_are_logged() {
    let mut h = harness(
        r#"
        t.go = () => {
          Promise.reject(new Error("nobody listens"));
          const handledLater = Promise.reject(new Error("handled later"));
          queueMicrotask(() => { handledLater.catch(() => {}); });
          queueMicrotask(() => { throw new Error("microtask boom"); });
          __bathys.call("storage.get", { key: "x" });
          return 1;
        };
        "#,
    );
    assert_eq!(h.invoke_ok("go", json!({})), json!(1));
    h.sync();
    let errors = h.logs_at(LogLevel::Error);
    assert!(errors.iter().any(|m| m.starts_with("Unhandled promise rejection: Error: nobody listens")), "{errors:?}");
    assert!(
        errors.iter().any(|m| m.starts_with("Uncaught exception in a microtask: Error: microtask boom")),
        "{errors:?}"
    );
    // The un-awaited call was rejected by the host (no responder): reported too.
    assert!(
        errors.iter().any(|m| m.contains("Unhandled promise rejection") && m.contains("no responder for storage.get")),
        "{errors:?}"
    );
    assert!(!errors.iter().any(|m| m.contains("handled later")), "{errors:?}");
    h.shutdown();
}

#[test]
fn shutdown_and_eof_exit_cleanly() {
    let h = Host::ready("__bathys.onInvoke(() => 1);");
    h.shutdown();
    // EOF instead of shutdown.
    let mut h = Host::ready("__bathys.onInvoke(() => 1); setInterval(() => {}, 1000);");
    h.close_stdin();
    assert_eq!(h.wait_exit().code(), Some(0));
    // Shutdown while a call and a timer are pending.
    let mut h =
        Host::ready("__bathys.onInvoke(() => 1); __bathys.call('storage.get', {key: 'k'}); setTimeout(() => {}, 5);");
    h.hold_unanswered = true;
    h.sync();
    h.shutdown();
}

#[test]
fn malformed_and_unknown_host_lines_are_survived() {
    let mut h = harness("t.ping = () => 'pong';");
    h.send_raw(b"this is not json");
    h.send_raw(b"[1,2,3]");
    h.send_raw(b"{\"t\":\"result\"}");
    h.send_raw(b"{\"t\":\"timer\"}");
    h.send_raw(b"\xff\xfe");
    h.send_raw(b"   ");
    h.send(&init_msg(&default_manifest(), json!({})));
    h.send_raw(b"{\"t\":\"invoke\",\"id\":1,\"m\":\"ping\",\"p\":{\"x\":[1,2}}");
    h.sync();
    let errors = h.logs_at(LogLevel::Error);
    assert_eq!(errors.iter().filter(|m| m.contains("malformed host line")).count(), 4, "{errors:?}");
    assert!(errors.iter().any(|m| m.contains("result without id")), "{errors:?}");
    assert!(errors.iter().any(|m| m.contains("timer message without a valid id")), "{errors:?}");
    assert!(h.logs_at(LogLevel::Warn).iter().any(|m| m.contains("second init")));
    assert_eq!(h.invoke_ok("ping", json!({})), json!("pong"));
    h.shutdown();
}

#[test]
fn over_long_host_line_is_skipped() {
    let mut h = harness("t.ping = () => 'pong';");
    let big =
        format!("{{\"t\":\"invoke\",\"id\":9,\"m\":\"ping\",\"p\":{{\"x\":\"{}\"}}}}", "a".repeat(MAX_LINE_BYTES));
    h.send_raw(big.as_bytes());
    h.sync();
    assert!(
        h.logs_at(LogLevel::Error).iter().any(|m| m.contains("unreadable host line") && m.contains("exceeds")),
        "{:?}",
        h.logs
    );
    assert!(!h.messages.iter().any(|m| matches!(m, RuntimeToHost::Reply { id: 9, .. })));
    assert_eq!(h.invoke_ok("ping", json!({})), json!("pong"));
    h.shutdown();
}

#[test]
fn line_cap_is_never_exceeded() {
    let mut h = harness(
        r#"
        const big = (n) => "x".repeat(n);
        t.bigLog = () => { console.log(big(3 * 1024 * 1024)); console.log("\u0001".repeat(400000)); return 1; };
        t.bigTree = () => { try { __bathys.pushTree("panel", "main", { type: "panel", title: big(1100000) }, 1); return "pushed"; } catch (e) { return [e.name, e.code, e.message]; } };
        t.bigCall = async () => { try { await __bathys.call("storage.set", { key: "k", value: big(1100000) }); return "sent"; } catch (e) { return [e.code, e.message]; } };
        t.bigReply = () => ({ v: big(1100000) });
        t.justFits = (p) => ({ v: big(p.n) });
        t.multiByteReply = () => "é".repeat(600000);
        "#,
    );
    assert_eq!(h.invoke_ok("bigLog", json!({})), json!(1));
    let long: Vec<&Vec<u8>> = h.raw.iter().filter(|l| l.len() > 512 * 1024).collect();
    assert_eq!(long.len(), 2);
    for l in &long {
        assert!(l.len() <= MAX_LINE_BYTES && l.len() > MAX_LINE_BYTES - 200, "{}", l.len());
    }
    let truncated = h.logs.iter().filter(|(_, m)| m.contains("[truncated: ")).count();
    assert_eq!(truncated, 2);
    assert!(h.logs.iter().any(|(_, m)| m.ends_with("[truncated: 3145728 UTF-16 units]")));

    let v = h.invoke_ok("bigTree", json!({}));
    assert_eq!(v[0], json!("RangeError"));
    assert_eq!(v[1], json!("EINVAL"));
    assert!(h.pushes.is_empty());

    let v = h.invoke_ok("bigCall", json!({}));
    assert_eq!(v[0], json!("EINVAL"));
    assert!(v[1].as_str().unwrap().contains("over the 1048576-byte limit"), "{v}");
    assert!(h.calls.is_empty());

    let e = h.invoke_err("bigReply", json!({}));
    assert_eq!(e.code, ErrorCode::Eplugin);
    assert!(e.message.contains("over the 1048576-byte limit"), "{}", e.message);
    // 2-byte characters: 1.2 MB of UTF-8 although only 600k UTF-16 units.
    let e = h.invoke_err("multiByteReply", json!({}));
    assert_eq!(e.code, ErrorCode::Eplugin);

    // A reply of exactly 1 MiB passes; one byte more does not.
    let frame = r#"{"t":"reply","id":0000,"ok":true,"v":{"v":""}}"#.len();
    let id_digits = 1; // ids stay below 10 in this test
    let fits = MAX_LINE_BYTES - (frame - 4 + id_digits);
    let next_id = h.messages.iter().filter(|m| matches!(m, RuntimeToHost::Reply { .. })).count() + 1;
    assert!(next_id < 10);
    let v = h.invoke_ok("justFits", json!({ "n": fits }));
    assert_eq!(v["v"].as_str().unwrap().len(), fits);
    assert_eq!(h.raw.iter().map(Vec::len).max(), Some(MAX_LINE_BYTES));
    let e = h.invoke_err("justFits", json!({ "n": fits + 1 }));
    assert_eq!(e.code, ErrorCode::Eplugin);
    assert!(h.raw.iter().all(|l| l.len() <= MAX_LINE_BYTES));
    h.shutdown();
}

#[test]
fn lone_surrogates_become_replacement_characters() {
    let mut h = harness(
        r#"
        const hi = String.fromCharCode(0xd800), lo = String.fromCharCode(0xdc00);
        t.go = () => {
          console.log("log" + hi + "end");
          __bathys.log("warn", lo);
          __bathys.pushTree("panel", "main", { type: "panel", title: "t" + hi, children: [{ type: "text", text: lo + lo }] }, 1);
          __bathys.call("storage.set", { key: "k" + hi, value: { [lo]: "pair 😀 kept" } });
          return { v: "r" + hi + lo.repeat(2) + hi, key: { [hi]: 1 }, ok: "😀" };
        };
        "#,
    );
    h.respond_value("storage.set", json!({}));
    let v = h.invoke_ok("go", json!({}));
    let r = '\u{FFFD}';
    // A high followed by a low surrogate is a pair (U+10000), not two lone ones.
    assert_eq!(v, json!({ "v": format!("r\u{10000}{r}{r}"), "key": { r.to_string(): 1 }, "ok": "\u{1F600}" }));
    assert!(h.logs.iter().any(|(l, m)| *l == LogLevel::Info && m == &format!("log{r}end")));
    assert!(h.logs.iter().any(|(l, m)| *l == LogLevel::Warn && m == &r.to_string()));
    assert_eq!(
        h.pushes[0].tree,
        json!({ "type": "panel", "title": format!("t{r}"), "children": [{ "type": "text", "text": format!("{r}{r}") }] })
    );
    let call = h.calls.iter().find(|c| c.m == "storage.set").unwrap();
    assert_eq!(call.p, json!({ "key": format!("k{r}"), "value": { r.to_string(): "pair \u{1F600} kept" } }));
    // Every raw line is valid UTF-8 without surrogate escapes.
    for l in &h.raw {
        let s = std::str::from_utf8(l).unwrap();
        assert!(!s.to_ascii_lowercase().contains(&["\\", "ud8"].concat()), "{s}");
        assert!(!s.to_ascii_lowercase().contains(&["\\", "udc"].concat()), "{s}");
    }
    h.shutdown();
}
