// SPDX-License-Identifier: MIT
use super::*;
use crate::layers::LayerFlags;
use serde_json::json;

fn spec_5_2() -> &'static str {
    let spec = include_str!("../../../../docs/spec/SPEC.md");
    &spec[spec.find("### 5.2 Runtime protocol").unwrap()..spec.find("### 5.3").unwrap()]
}

fn minimal_manifest() -> Value {
    json!({"manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.0.0", "description": "Notes.", "api": "^1.1", "main": "main.js"})
}

fn host(v: Value) -> Result<HostToRuntime, serde_json::Error> {
    serde_json::from_value(v)
}

fn runtime(v: Value) -> Result<RuntimeToHost, serde_json::Error> {
    serde_json::from_value(v)
}

fn round_trip_host(v: Value) -> HostToRuntime {
    let m = host(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"));
    assert_eq!(serde_json::to_value(&m).unwrap(), v, "canonical form");
    m
}

fn round_trip_runtime(v: Value) -> RuntimeToHost {
    let m = runtime(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"));
    assert_eq!(serde_json::to_value(&m).unwrap(), v, "canonical form");
    m
}

/// The example lines of a §5.2 code block, with placeholders made concrete.
fn spec_examples(header: &str) -> Vec<Value> {
    let s = spec_5_2();
    let block = s[s.find(header).unwrap()..].split("```").nth(1).unwrap();
    let mut out = Vec::new();
    for line in block.lines() {
        let mut rest = line.trim();
        while let Some(start) = rest.find('{') {
            // Take one balanced object.
            let mut depth = 0;
            let mut end = start;
            for (i, c) in rest[start..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = start + i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let text = rest[start..end]
                .replace("\"manifest\":{...}", &format!("\"manifest\":{}", minimal_manifest()))
                .replace("\"settings\":{...}", "\"settings\":{}")
                .replace("\"p\":{...}", "\"p\":{}")
                .replace("<any>", "null")
                .replace("<UI tree>", "{\"type\":\"panel\",\"children\":[]}")
                .replace("<method>", "render")
                .replace("debug|info|warn|error", "info")
                .replace("\"...\"", "\"x\"");
            out.push(serde_json::from_str(&text).unwrap_or_else(|e| panic!("{text}: {e}")));
            rest = &rest[end..];
        }
    }
    out
}

#[test]
fn host_to_runtime_spec_examples() {
    let ex = spec_examples("Host → runtime:");
    assert_eq!(ex.len(), 8);
    for v in &ex {
        let m = host(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"));
        if let HostToRuntime::Init(init) = &m {
            assert_eq!(init.api, crate::HOST_API_VERSION_STR);
            assert_eq!(init.locale, "pt-BR");
            assert_eq!(init.steam_language.as_deref(), Some("brazilian"));
            assert_eq!(init.layers, LayerFlags { l0: true, l1: true, l2: false, l3: false });
            assert_eq!(init.utc_offset_min, Some(-180));
        }
    }
    let init = HostToRuntime::init(
        crate::Manifest::parse(&minimal_manifest().to_string()).unwrap(),
        "en",
        LayerFlags { l0: true, l1: true, l2: false, l3: false },
        Map::new(),
    );
    let v = serde_json::to_value(&init).unwrap();
    assert!(v.get("steamLanguage").is_none(), "left out when unknown");
    assert!(v.get("memoryLimitMb").is_none() && v.get("utcOffsetMin").is_none(), "left out when unset");
    assert_eq!(v["api"], json!(crate::HOST_API_VERSION_STR));
    // memoryLimitMb: the sandbox's memory cap (16..=4096, absent means 64), last in the line.
    let mut with_mb = init.clone();
    if let HostToRuntime::Init(m) = &mut with_mb {
        assert_eq!(m.memory_limit_mb(), DEFAULT_MEMORY_LIMIT_MB);
        m.memory_limit_mb = Some(96);
    }
    let line = String::from_utf8(encode_line(&with_mb).unwrap()).unwrap();
    assert!(line.ends_with(",\"memoryLimitMb\":96}\n"), "{line}");
    let back: HostToRuntime = codec::decode_line(line.as_bytes()).unwrap();
    assert_eq!(back, with_mb);
    let base = serde_json::to_value(&init).unwrap();
    for (mb, ok) in [
        (json!(16), true),
        (json!(4096), true),
        (json!(15), false),
        (json!(4097), false),
        (json!(64.5), false),
        (json!("64"), false),
        (json!(null), false),
        (json!(-1), false),
    ] {
        let mut v = base.clone();
        v["memoryLimitMb"] = mb.clone();
        assert_eq!(host(v).is_ok(), ok, "memoryLimitMb {mb}");
    }
    for (min, ok) in
        [(json!(-720), true), (json!(840), true), (json!(0), true), (json!(-721), false), (json!(841), false), (json!(60.5), false)]
    {
        let mut v = base.clone();
        v["utcOffsetMin"] = min.clone();
        assert_eq!(host(v).is_ok(), ok, "utcOffsetMin {min}");
    }
    // utcOffsets: the offset from each `from` on, rising, within the range (Phase D).
    let many = json!((0..33).map(|i| [i, 60]).collect::<Vec<_>>());
    for (offsets, ok) in [
        (json!([[1_700_000_000_000i64, 60], [1_711_846_800_000i64, 120]]), true),
        (json!([[-5, -570]]), true),
        (json!([]), false),
        (json!([[2, 60], [1, 120]]), false),
        (json!([[1, 60], [1, 120]]), false),
        (json!([[1, 841]]), false),
        (json!([[1.5, 60]]), false),
        (json!([[1, 60, 2]]), false),
        (json!([{"from": 1, "min": 60}]), false),
        (many, false),
    ] {
        let mut v = base.clone();
        v["utcOffsets"] = offsets.clone();
        assert_eq!(host(v.clone()).is_ok(), ok, "utcOffsets {offsets}");
        if ok {
            round_trip_host(v);
        }
    }
    round_trip_host(json!({"t": "timer", "id": 12}));
    round_trip_host(json!({"t": "shutdown"}));
    // Phase D: a large backend.call result arrives in parts of at most 768 KiB.
    round_trip_host(json!({"t": "part", "id": 7, "data": "{\"a\":"}));
    round_trip_host(json!({"t": "part", "id": 7, "data": "a".repeat(MAX_INLINE_PAYLOAD_BYTES)}));
    for bad in [
        json!({"t": "part", "id": 7, "data": "a".repeat(MAX_INLINE_PAYLOAD_BYTES + 1)}),
        json!({"t": "part", "id": 7}),
        json!({"t": "part", "id": 7, "data": 1}),
        json!({"t": "part", "data": "a"}),
    ] {
        assert!(host(bad.clone()).is_err(), "{bad}");
    }
    // Phase D: the device's time zone changed while the run goes on; init's two fields, by the same rules.
    round_trip_host(json!({"t": "zone", "utcOffsetMin": -300}));
    round_trip_host(json!({"t": "zone", "utcOffsetMin": 60, "utcOffsets": [[0, 60], [1_806_195_600_000i64, 120]]}));
    for bad in [
        json!({"t": "zone"}),
        json!({"t": "zone", "utcOffsets": [[0, 60]]}),
        json!({"t": "zone", "utcOffsetMin": 841}),
        json!({"t": "zone", "utcOffsetMin": 60, "utcOffsets": [[2, 60], [1, 120]]}),
        json!({"t": "zone", "utcOffsetMin": 60, "id": 1}),
    ] {
        assert!(host(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn runtime_to_host_spec_examples() {
    let ex = spec_examples("Runtime → host:");
    assert_eq!(ex.len(), 8);
    for v in ex {
        runtime(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"));
    }
    let t = round_trip_runtime(json!({"t": "tree", "surface": "modal", "id": "m:1", "tree": {"type": "panel", "children": []}}));
    assert!(matches!(t, RuntimeToHost::Tree { surface: Surface::Modal, inst: None, .. }));
}

#[test]
fn envelope_violations() {
    for bad in [
        json!({"t": "ready", "x": 1}),
        json!({"t": "nope"}),
        json!({"id": 1}),
        json!({"t": "call", "id": 1, "m": "storage.get", "p": {}, "extra": true}),
        json!({"t": "call", "id": -1, "m": "storage.get"}),
        json!({"t": "call", "id": 9007199254740992u64, "m": "storage.get"}),
        json!({"t": "call", "id": "1", "m": "storage.get"}),
        json!({"t": "reply", "id": 1, "ok": true}),
        json!({"t": "reply", "id": 1, "ok": true, "v": 1, "e": {"code": "EPLUGIN", "message": "x"}}),
        json!({"t": "reply", "id": 1, "ok": false, "e": {"code": "EPLUGIN"}}),
        json!({"t": "reply", "id": 1, "ok": false, "e": {"code": "EOTHER", "message": "x"}}),
        json!({"t": "tree", "surface": "panel", "id": "main", "tree": {}}),
        json!({"t": "tree", "surface": "modal", "id": "m:1", "inst": 1, "tree": {}}),
        json!({"t": "tree", "surface": "theme", "id": "main", "inst": 1, "tree": {}}),
        json!({"t": "timer.set", "id": 1, "ms": 2147483648u64}),
        json!({"t": "log", "level": "trace", "msg": "x"}),
        json!({"t": "log", "level": "info"}),
    ] {
        assert!(runtime(bad.clone()).is_err(), "{bad}");
        assert!(decode_runtime_line(bad.to_string().as_bytes()).is_err(), "{bad}");
    }
    for bad in [
        json!({"t": "result", "id": 1, "ok": true}),
        json!({"t": "invoke", "id": 1, "m": "render", "p": {}, "x": 1}),
        json!({"t": "shutdown", "id": 1}),
        json!({"t": "init", "manifest": minimal_manifest(), "api": "1.1.0", "locale": "pt-BR", "layers": {"l0": true, "l1": true, "l2": false, "l3": false}, "settings": {}, "x": 1}),
    ] {
        assert!(host(bad.clone()).is_err(), "{bad}");
    }
    // `p` that is not an object is the broker's EINVAL, not a protocol violation.
    let call = runtime(json!({"t": "call", "id": 1, "m": "storage.get", "p": [1]})).unwrap();
    assert!(matches!(call, RuntimeToHost::Call { p: Value::Array(_), .. }));
    let call = runtime(json!({"t": "call", "id": 1, "m": "storage.get"})).unwrap();
    assert!(matches!(call, RuntimeToHost::Call { p, .. } if p == json!({})));
    assert!(decode_runtime_line(b"[1]\n").is_err());
    assert!(decode_runtime_line(b"{\"t\":\"ready\"} {\"t\":\"ready\"}").is_err());
    assert!(decode_runtime_line(b"{\"t\":\"log\",\"level\":\"info\",\"msg\":\"\\ud800\"}").is_err(), "lone surrogate");
}

#[test]
fn error_codes_match_spec() {
    let s = spec_5_2();
    let para = &s[s.find("Error codes:").unwrap()..];
    let para = &para[..para.find("\n\n").unwrap()];
    let names: Vec<&str> = para.split('`').skip(1).step_by(2).collect();
    let ours: Vec<&str> = ErrorCode::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(names, ours);
    for c in ErrorCode::ALL {
        assert_eq!(serde_json::to_value(c).unwrap(), json!(c.as_str()));
        assert_eq!(ErrorCode::from_name(c.as_str()), Some(c));
    }
    assert_eq!(ErrorCode::for_plugin_error(Some("ENOENT")), ErrorCode::Enoent);
    assert_eq!(ErrorCode::for_plugin_error(Some("enoent")), ErrorCode::Eplugin);
    assert_eq!(ErrorCode::for_plugin_error(None), ErrorCode::Eplugin);
}

#[test]
fn invoke_methods_match_spec() {
    let s = spec_5_2();
    let para = &s[s.find("Invoke methods (host → plugin):").unwrap()..];
    let para = &para[..para.find("`surface` is one of").unwrap()];
    let names: Vec<&str> = para.split('`').skip(1).step_by(2).map(|c| c.split_whitespace().next().unwrap()).collect();
    assert_eq!(names, invoke_methods::ALL);
    assert!(s.contains("`panel | gamePageSection | storePageSection | quickAccessTab | route | modal`"));
    let ours: Vec<&str> = Surface::ALL.iter().map(|s| s.as_str()).collect();
    assert_eq!(ours, ["panel", "gamePageSection", "storePageSection", "quickAccessTab", "route", "modal"]);
}

#[test]
fn typed_invokes() {
    let app = json!({"appid": 570, "name": "Dota 2", "isShortcut": false, "installed": true});
    let ok = |m: &str, p: Value| Invoke::from_parts(m, p.clone()).unwrap_or_else(|e| panic!("{m} {p}: {e:?}"));
    let r = ok("render", json!({"surface": "gamePageSection", "id": "notes", "inst": 4, "ctx": app}));
    assert!(r.replies_with_tree());
    assert_eq!(r.params(), json!({"surface": "gamePageSection", "id": "notes", "inst": 4, "ctx": app}));
    ok("render", json!({"surface": "panel", "id": "main", "inst": 1, "ctx": {}}));
    ok("render", json!({"surface": "quickAccessTab", "id": "qam", "inst": 2, "ctx": {"appid": 570}}));
    // A route's ctx also carries the parameters of the path that opened it (Phase D), `{}` when there are none.
    let r = ok("render", json!({"surface": "route", "id": "big", "inst": 3, "ctx": {"appid": 570}}));
    assert_eq!(r.params()["ctx"], json!({"appid": 570, "params": {}}));
    let route = json!({"surface": "route", "id": "game", "inst": 5, "ctx": {"params": {"appid": "570"}}});
    assert_eq!(ok("render", route.clone()).params(), route);
    for bad in [
        json!({"surface": "route", "id": "big", "inst": 1, "ctx": {"params": {"appid": 570}}}),
        json!({"surface": "route", "id": "big", "inst": 1, "ctx": {"params": null}}),
        json!({"surface": "panel", "id": "main", "inst": 1, "ctx": {"params": {"appid": "570"}}}),
        json!({"surface": "modal", "id": "m:1", "ctx": {}}),
        json!({"surface": "panel", "id": "main", "ctx": {}}),
        json!({"surface": "panel", "id": "main", "inst": 1, "ctx": app}),
        json!({"surface": "gamePageSection", "id": "notes", "inst": 1, "ctx": {"appid": 570}}),
        json!({"surface": "panel", "id": "main", "inst": 1, "ctx": {"appid": null}}),
        json!({"surface": "route", "id": "big", "inst": 1, "ctx": app}),
    ] {
        assert!(Invoke::from_parts("render", bad.clone()).is_err(), "{bad}");
    }
    // Phase D: the backend's events and Steam's callbacks; only their `args` may hold null.
    ok("backend.event", json!({"event": "progress", "args": [50, null, {"x": null}]}));
    ok("steam.callback", json!({"method": "Apps.RegisterForAppDetails", "handle": 3, "args": [{"strName": null}]}));
    for (m, bad) in [
        ("backend.event", json!({"event": "progress"})),
        ("backend.event", json!({"event": null, "args": []})),
        ("steam.callback", json!({"method": "RegisterForAppDetails", "handle": 3, "args": []})),
        ("steam.callback", json!({"method": "Apps.RegisterForAppDetails", "handle": -1, "args": []})),
        ("steam.callback", json!({"method": "Apps.RegisterForAppDetails", "handle": 3, "args": [], "x": 1})),
    ] {
        assert!(Invoke::from_parts(m, bad.clone()).is_err(), "{m} {bad}");
    }
    // Phase D, §6.8: `render`'s `format`, element events and `layout` (whose `layer` alone may be null).
    let elements = json!({"surface": "quickAccessTab", "id": "qam", "inst": 2, "ctx": {}, "format": "elements"});
    assert_eq!(ok("render", elements.clone()).params(), elements);
    ok("ui.event", json!({"surface": "route", "id": "big", "inst": 3, "handler": "h:1", "value": {"type": "click", "button": 0}}));
    let layout = json!({"surface": "route", "id": "big", "inst": 3, "view": {"w": 1280.0, "h": 800.0},
                        "boxes": {"strip": [0.0, 10.0, 640.0, 120.0, 0.0, 0.0, 2400.0, 120.0]}, "layer": null});
    assert_eq!(ok("layout", layout.clone()).params(), layout);
    ok("layout", json!({"surface": "modal", "id": "m:1", "view": {"w": 1, "h": 1}, "boxes": {}, "layer": "gallery"}));
    let many: serde_json::Map<String, Value> = (0..=2000).map(|i| (format!("k{i}"), json!([0, 0, 0, 0, 0, 0, 0, 0]))).collect();
    for bad in [
        json!({"surface": "quickAccessTab", "id": "qam", "inst": 2, "ctx": {}, "format": "html"}),
        json!({"surface": "quickAccessTab", "id": "qam", "inst": 2, "ctx": {}, "format": null}),
    ] {
        assert!(Invoke::from_parts("render", bad.clone()).is_err(), "{bad}");
    }
    for bad in [
        json!({"surface": "route", "id": "big", "inst": 3, "view": {"w": 1, "h": 1}, "boxes": {}}),
        json!({"surface": "route", "id": "big", "view": {"w": 1, "h": 1}, "boxes": {}, "layer": null}),
        json!({"surface": "route", "id": "big", "inst": 3, "view": {"w": 1, "h": 1}, "boxes": {"k": [0, 0]}, "layer": null}),
        json!({"surface": "route", "id": "big", "inst": 3, "view": null, "boxes": {}, "layer": null}),
        json!({"surface": "route", "id": "big", "inst": 3, "view": {"w": 1, "h": 1}, "boxes": many, "layer": null}),
        json!({"surface": "route", "id": "big", "inst": 3, "view": {"w": 1, "h": 1}, "boxes": {"k".repeat(65): [0, 0, 0, 0, 0, 0, 0, 0]}, "layer": null}),
        json!({"surface": "route", "id": "big", "inst": 3, "view": {"w": 1, "h": 1}, "boxes": {"": [0, 0, 0, 0, 0, 0, 0, 0]}, "layer": null}),
    ] {
        assert!(Invoke::from_parts("layout", bad.clone()).is_err(), "{bad}");
    }
    // The largest report, 2,000 boxes of keys of 64 bytes at the longest numbers, fits one line.
    let key = |i: usize| format!("{i:0>64}");
    let worst: serde_json::Map<String, Value> = (0..2000).map(|i| (key(i), json!(vec![-1.234_567_890_123_456_7e-300_f64; 8]))).collect();
    let layout = json!({"surface": "modal", "id": "m:1", "view": {"w": 1, "h": 1}, "boxes": worst, "layer": key(0)});
    let line = encode_line(&HostToRuntime::invoke(u64::MAX, &ok("layout", layout))).unwrap();
    assert!(line.len() < MAX_LINE_BYTES, "{}", line.len());
    ok("ui.event", json!({"surface": "modal", "id": "m:2", "handler": "h:1", "value": true}));
    ok("ui.event", json!({"surface": "panel", "id": "main", "inst": 1, "handler": "h:1"}));
    assert!(Invoke::from_parts("ui.event", json!({"surface": "panel", "id": "main", "handler": "h:1"})).is_err());
    ok("surface.closed", json!({"surface": "modal", "id": "m:2"}));
    ok("surface.closed", json!({"surface": "panel", "id": "main", "inst": 1}));
    ok("command", json!({"id": "refresh", "ctx": {}}));
    ok("menu", json!({"id": "open", "ctx": app}));
    ok("settings.changed", json!({"key": "k", "value": 1, "settings": {"k": 1}}));
    ok("deactivate", json!({}));
    assert!(Invoke::from_parts("deactivate", json!({"x": 1})).is_err());
    assert!(matches!(Invoke::from_parts("nope", json!({})), Err(InvokeError::UnknownMethod(_))));
    let e = Invoke::from_parts("render", json!([])).unwrap_err();
    assert_eq!(e.to_rpc().code, ErrorCode::Einval);
    let inv = ok("command", json!({"id": "refresh", "ctx": {"appid": 10}}));
    let line = HostToRuntime::invoke(3, &inv);
    assert_eq!(
        serde_json::to_value(&line).unwrap(),
        json!({"t": "invoke", "id": 3, "m": "command", "p": {"id": "refresh", "ctx": {"appid": 10}}})
    );
}

#[test]
fn invoke_timeouts_match_spec() {
    assert_eq!(invoke_timeout("render"), Duration::from_secs(5));
    assert_eq!(invoke_timeout("activate"), Duration::from_secs(5));
    assert_eq!(invoke_timeout("deactivate"), Duration::from_secs(2));
    for m in ["ui.event", "surface.closed", "command", "menu", "event", "settings.changed"] {
        assert_eq!(invoke_timeout(m), Duration::from_secs(30), "{m}");
        assert!(invoke_timeout_pauses(m), "{m}");
    }
    assert!(!invoke_timeout_pauses("render"));
    let s = spec_5_2();
    assert!(s.contains("`render` and `activate` time out after 5 s and `deactivate` after 2 s"));
    assert!(s.contains("time out after 30 s, and their clock is paused while a host dialog or modal"));
}

#[test]
fn host_events_match_spec() {
    let s = spec_5_2();
    let table = &s[s.find("| Event | Payload | Permission | Source |").unwrap()..];
    let rows: Vec<Vec<String>> = table
        .lines()
        .skip(2)
        .take_while(|l| l.starts_with('|'))
        .map(|l| l.trim_matches('|').split(" | ").map(|c| c.trim().trim_matches('`').to_owned()).collect())
        .collect();
    let names: Vec<&str> = rows.iter().map(|r| r[0].as_str()).collect();
    assert_eq!(names, event_names::ALL);
    for r in &rows {
        let ev = crate::caps::EVENTS.iter().find(|e| e.name == r[0]).unwrap();
        let perm = ev.permission.map_or("none", |p| p.as_str());
        assert_eq!(perm, r[2], "{}", r[0]);
    }
    let ok = |name: &str, p: Value| HostEvent::from_parts(name, p.clone()).unwrap_or_else(|e| panic!("{name} {p}: {e:?}"));
    assert_eq!(ok("app.started", json!({"appid": 570})), HostEvent::AppStarted { appid: AppId(570) });
    assert_eq!(
        ok("battery.changed", json!({"percent": 80, "charging": true, "ac": true})).payload(),
        json!({"percent": 80, "charging": true, "ac": true})
    );
    ok("power.ac", json!({"online": false}));
    ok("steam.apps.running", json!({"appids": [570, 730]}));
    ok("session.resume", json!({}));
    for (name, bad) in [
        ("app.started", json!({})),
        ("app.started", json!({"appid": 0})),
        ("battery.changed", json!({"percent": 101, "charging": true, "ac": true})),
        ("battery.changed", json!({"percent": 80, "charging": true})),
        ("power.ac", json!({"online": 1})),
        ("session.resume", json!({"x": 1})),
        ("steam.suspend", json!({})),
        ("nope", json!({})),
    ] {
        assert!(HostEvent::from_parts(name, bad.clone()).is_err(), "{name} {bad}");
    }
    let inv = ok("gamePage.opened", json!({"appid": 10})).to_invoke();
    assert_eq!(inv.params(), json!({"name": "gamePage.opened", "payload": {"appid": 10}}));
    assert!(s.contains("Shim events `steam.suspend` and `steam.resume` (§7.1) are host-internal"));
}

#[test]
fn locales() {
    for ok in ["en", "pt-BR", "zh-Hans-CN", "sr-Latn"] {
        assert!(is_bcp47(ok), "{ok}");
    }
    for bad in ["", "e", "en_US", "toolongtag", "en--US", "-en"] {
        assert!(!is_bcp47(bad), "{bad}");
    }
    for ok in ["english", "brazilian", "schinese", "latam"] {
        assert!(is_steam_language(ok), "{ok}");
    }
    for bad in ["", "English", "pt-BR", "a b"] {
        assert!(!is_steam_language(bad), "{bad}");
    }
}

#[test]
fn outcome_helpers() {
    let ok = RuntimeToHost::reply_ok(1, json!({}));
    assert_eq!(serde_json::to_value(&ok).unwrap(), json!({"t": "reply", "id": 1, "ok": true, "v": {}}));
    let err = HostToRuntime::result_err(2, ErrorCode::Eperm, "no");
    assert_eq!(serde_json::to_value(&err).unwrap(), json!({"t": "result", "id": 2, "ok": false, "e": {"code": "EPERM", "message": "no"}}));
    assert_eq!(Outcome::from_serialize(&json!([1])).into_result().unwrap(), json!([1]));
    let o: Outcome = Outcome::Ok(json!({"inst": 3}));
    #[derive(Debug, serde::Deserialize)]
    struct T {
        inst: u64,
    }
    assert_eq!(o.decode::<T>().unwrap().inst, 3);
    assert_eq!(Outcome::Ok(json!(1)).decode::<T>().unwrap_err().code, ErrorCode::Einval);
    assert_eq!(MAX_INLINE_PAYLOAD_BYTES, 768 * 1024);
    assert!(spec_5_2().contains("at most 768 KiB in encoded form"));
    assert!(spec_5_2().contains("at most 1,000 active timers per plugin") && MAX_ACTIVE_TIMERS == 1000);
    assert!(spec_5_2().contains("at most 10\ntrees/s") || spec_5_2().contains("at most 10 trees/s"));
}

/// The object-only types (`RpcError`, `FocusCtx`, `AppCtx`, `LayerFlags`) refuse a member named
/// twice, as their derived decoders do; decoding through a `serde_json::Map` kept the last copy.
#[test]
fn object_only_types_refuse_repeated_members() {
    let e = serde_json::from_str::<RpcError>(r#"{"code": "EPERM", "message": "a", "message": "b"}"#).unwrap_err();
    assert!(e.to_string().contains("duplicate field `message`"), "{e}");
    assert!(serde_json::from_str::<RpcError>(r#"["EPERM", "a"]"#).is_err(), "an array is not an object");
    let ok: RpcError = serde_json::from_str(r#"{"code": "EPERM", "message": "a"}"#).unwrap();
    assert_eq!(ok.code, ErrorCode::Eperm);
    let flags = serde_json::to_string(&LayerFlags::default()).unwrap();
    let first = flags.trim_start_matches('{').split(',').next().unwrap().to_owned();
    let twice = flags.replacen('{', &format!("{{{first},"), 1);
    assert!(serde_json::from_str::<LayerFlags>(&twice).is_err(), "{twice}");
    assert!(serde_json::from_str::<LayerFlags>(&flags).is_ok());
    // From a `Value` (already one copy per member) they still decode.
    assert!(serde_json::from_value::<RpcError>(json!({"code": "EPERM", "message": "a"})).is_ok());
}
