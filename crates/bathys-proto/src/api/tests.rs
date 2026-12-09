// SPDX-License-Identifier: MIT
use super::ops::*;
use super::*;
use serde_json::json;

const NOTES: &str = "io.github.alice.notes";

fn spec_section_8_2() -> &'static str {
    let spec = include_str!("../../../../docs/spec/SPEC.md");
    let start = spec.find("### 8.2 WebSocket messages").unwrap();
    let end = spec.find("### 8.3").unwrap();
    &spec[start..end]
}

fn code(r: Result<Value, RpcError>) -> ErrorCode {
    r.unwrap_err().code
}

#[test]
fn op_names_match_spec() {
    let block = spec_section_8_2().split("```").nth(1).unwrap();
    let mut names = Vec::new();
    for line in block.lines().filter(|l| !l.trim().is_empty()) {
        for entry in line.split(" ; ") {
            names.push(entry.split_whitespace().next().unwrap().to_owned());
        }
    }
    assert_eq!(names, op_names::SPEC_OPS);
    assert_eq!(OP_NAMES, op_names::SPEC_OPS, "every op has a typed marker, in spec order");
    for op in OP_NAMES {
        assert!(op_access(op).is_some(), "{op}");
    }
    assert_eq!(op_access("nope"), None);
    assert_eq!(op_access("shim.hello"), None, "the shim client kind is gone in v1.1");
}

#[test]
fn push_names_match_spec() {
    let s = spec_section_8_2();
    let start = s.find("Pushes:").unwrap();
    let names: Vec<&str> =
        s[start..].split('`').skip(1).step_by(2).filter(|c| c.contains('{')).map(|c| c.split_whitespace().next().unwrap()).collect();
    assert_eq!(names, push_names::ALL);
}

#[test]
fn access_lists_match_spec() {
    let s = spec_section_8_2();
    let access = &s[s.find("Access: trusted clients only:").unwrap()..s.find("Result shapes:").unwrap()];
    let trusted = &access[..access.find("Not for remote devices").unwrap()];
    let not_remote = &access[access.find("Not for remote devices").unwrap()..access.find("Unauthenticated").unwrap()];
    for op in OP_NAMES {
        let listed_trusted = trusted.contains(&format!("`{op}`")) || (op.starts_with("doctor.") && trusted.contains("`doctor.*`"));
        let listed_not_remote = not_remote.contains(&format!("`{op}`"));
        let a = op_access(op).unwrap();
        match a {
            Access::Trusted => assert!(listed_trusted && !listed_not_remote, "{op}"),
            Access::TrustedNotRemote => assert!(listed_trusted && listed_not_remote, "{op}"),
            Access::NotRemote => assert!((!listed_trusted || *op == op_names::SETTINGS_SET) && listed_not_remote, "{op}"),
            Access::Pairing => assert_eq!(*op, op_names::REMOTE_PAIR_COMPLETE),
            Access::Any => {
                let partly = *op == op_names::INSTALL_START || *op == op_names::SETTINGS_SET;
                assert!(!listed_trusted || partly, "{op} listed as trusted");
                assert!(!listed_not_remote || partly, "{op} listed as not-remote");
            }
        }
    }
    for op in CONNECTION_BOUND_OPS {
        assert!(access.contains(&format!("`{op}`")), "{op}");
    }
}

#[test]
fn envelopes_are_strict() {
    let req: Request = serde_json::from_value(json!({"id": 1, "op": "plugins.list", "p": {}})).unwrap();
    assert_eq!(req.op, "plugins.list");
    let req: Request = serde_json::from_value(json!({"id": 2, "op": "health"})).unwrap();
    assert_eq!(req.p, json!({}));
    for bad in [
        json!({"id": "1", "op": "health"}),
        json!({"id": -1, "op": "health"}),
        json!({"id": 9007199254740992u64, "op": "health"}),
        json!({"id": 1.5, "op": "health"}),
        json!({"id": 1, "op": "health", "p": {}, "x": 1}),
        json!({"op": "health"}),
        json!([1, "health"]),
    ] {
        assert!(serde_json::from_value::<Request>(bad.clone()).is_err(), "{bad}");
    }
    assert!(serde_json::from_value::<Request>(json!({"id": 9007199254740991u64, "op": "health"})).is_ok());
    // A `p` that is not an object is the op's EINVAL, answered like any invalid params.
    for p in [json!([]), json!(null), json!(1)] {
        let req: Request = serde_json::from_value(json!({"id": 1, "op": "health", "p": p})).unwrap();
        assert_eq!(normalize_params(&req.op, &req.p).unwrap_err().code, ErrorCode::Einval);
    }

    let ok = Response::ok(1, json!([1]));
    assert_eq!(serde_json::to_value(&ok).unwrap(), json!({"id": 1, "ok": true, "v": [1]}));
    let err = Response::err(1, ErrorCode::Eperm, "nope");
    assert_eq!(serde_json::to_value(&err).unwrap(), json!({"id": 1, "ok": false, "e": {"code": "EPERM", "message": "nope"}}));
    let push = Push::new(push_names::OVERLAY_VISIBILITY, &OverlayVisibility { shown: true });
    assert_eq!(serde_json::to_value(&push).unwrap(), json!({"ev": "overlay.visibility", "p": {"shown": true}}));

    let m: ServerMessage = serde_json::from_value(json!({"id": 3, "ok": true, "v": null})).unwrap();
    assert_eq!(m, ServerMessage::Response(Response::ok(3, Value::Null)));
    let m: ServerMessage = serde_json::from_value(json!({"ev": "plugins.changed", "p": {}})).unwrap();
    assert!(matches!(m, ServerMessage::Push(p) if p.ev == "plugins.changed"));
    for bad in [
        json!({"x": 1}),
        json!({"id": 3, "ok": true}),
        json!({"id": 3, "ok": false, "v": 1}),
        json!({"id": 3, "ok": true, "v": 1, "e": {"code": "EPERM", "message": ""}}),
        json!({"id": 3, "ok": false, "e": {"code": "EWHAT", "message": ""}}),
        json!({"ev": "plugins.changed", "p": {}, "id": 1}),
    ] {
        assert!(serde_json::from_value::<ServerMessage>(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn typed_requests() {
    let p = SurfaceOpenParams {
        plugin: PluginId::new(NOTES).unwrap(),
        surface: SurfaceKind::GamePageSection,
        id: "notes".into(),
        ctx: FocusCtx { appid: Some(crate::rpc::AppId(570)) },
    };
    let typed = Request::new::<SurfaceOpen>(9, &p).unwrap();
    assert_eq!(
        serde_json::to_value(&typed).unwrap(),
        json!({"id": 9, "op": "surface.open", "p": {"plugin": NOTES, "surface": "gamePageSection", "id": "notes", "ctx": {"appid": 570}}})
    );
    assert_eq!(typed.params::<SurfaceOpen>().unwrap(), p);
    let bad = SurfaceOpenParams { ctx: FocusCtx { appid: None }, ..p };
    let req = Request::new::<SurfaceOpen>(9, &bad).unwrap();
    assert_eq!(req.params::<SurfaceOpen>().unwrap_err().code, ErrorCode::Einval, "decoding runs the checks");
}

#[test]
fn access_matrix() {
    use ClientClass::*;
    let empty = json!({});
    let ok = |op: &str, c: ClientClass, p: &Value| check_access(op, c, p).is_ok();
    for c in [Trusted, Local, Remote] {
        assert!(ok("plugins.list", c, &empty), "{c:?}");
        assert!(ok("surface.open", c, &empty), "{c:?}");
    }
    assert!(!ok("plugins.list", Unpaired, &empty));
    assert!(ok("remote.pair.complete", Unpaired, &empty));
    assert!(!ok("remote.pair.complete", Local, &empty));
    for op in [
        "consent.answer",
        "consent.pending",
        "steam.restart",
        "safemode.set",
        "remote.pair.start",
        "remote.revoke",
        "doctor.run",
        "doctor.status",
        "doctor.answer",
        "plugin.rollback",
    ] {
        assert!(ok(op, Trusted, &empty), "{op}");
        assert!(!ok(op, Local, &empty) && !ok(op, Remote, &empty), "{op}");
    }
    for op in ["remote.devices", "plugin.uninstall", "plugin.enable", "update.apply"] {
        assert!(ok(op, Local, &empty) && !ok(op, Remote, &empty), "{op}");
    }
    let catalog = json!({"source": "catalog", "id": NOTES});
    let file = json!({"source": "file", "path": "/tmp/x.bpk"});
    assert!(ok("install.start", Local, &catalog) && !ok("install.start", Local, &file) && ok("install.start", Trusted, &file));
    assert!(!ok("install.start", Remote, &catalog));
    assert_eq!(check_access("install.start", Local, &json!({})).unwrap_err().code, ErrorCode::Einval);
    assert!(ok("settings.set", Local, &json!({"key": "autoUpdate", "value": true})));
    assert!(!ok("settings.set", Local, &json!({"key": "layers.l2", "value": true})));
    assert!(!ok("settings.set", Local, &json!({"key": "web.enabled", "value": true})));
    assert!(ok("settings.set", Trusted, &json!({"key": "layers.l2", "value": true})));
    assert!(!ok("settings.set", Remote, &json!({"key": "autoUpdate", "value": true})));
    assert!(ok("hello", Trusted, &json!({"client": "home", "version": "1", "homeAppid": 3000000000u64})));
    assert!(!ok("hello", Trusted, &json!({"client": "cli", "version": "1", "homeAppid": 1})));
    assert!(!ok("hello", Local, &json!({"client": "home", "version": "1", "homeAppid": 1})));
    assert_eq!(check_access("nope", Trusted, &empty).unwrap_err().code, ErrorCode::Einval);
    assert!(push_names::receivable("consent.request", Trusted) && !push_names::receivable("consent.request", Local));
    assert!(push_names::receivable("doctor.progress", Trusted) && !push_names::receivable("doctor.progress", Remote));
    assert!(push_names::receivable("toast", Remote) && !push_names::receivable("toast", Unpaired));
}

#[test]
fn op_params() {
    let n = normalize_params;
    assert!(n("hello", &json!({"client": "web", "version": "1.1.0"})).is_ok());
    assert_eq!(code(n("hello", &json!({"client": "shim", "version": "1"}))), ErrorCode::Einval);
    assert_eq!(code(n("health", &json!({"x": 1}))), ErrorCode::Einval);
    assert_eq!(code(n("health", &json!([]))), ErrorCode::Einval);
    assert_eq!(code(n("health", &Value::Null)), ErrorCode::Einval);
    let open = |surface: &str, ctx: Value| n("surface.open", &json!({"plugin": NOTES, "surface": surface, "id": "x", "ctx": ctx}));
    assert!(open("panel", json!({})).is_ok());
    assert!(open("gamePageSection", json!({"appid": 570})).is_ok());
    assert!(open("gamePageSection", json!({})).is_err());
    assert!(open("panel", json!({"appid": 570})).is_err());
    assert!(open("modal", json!({})).is_err(), "modals are opened by the plugin");
    assert!(open("gamePageSection", json!({"appid": 0})).is_err());
    let close = |p: Value| n("surface.close", &p);
    assert!(close(json!({"plugin": NOTES, "surface": "panel", "id": "x", "inst": 3})).is_ok());
    assert!(close(json!({"plugin": NOTES, "surface": "panel", "id": "x"})).is_err(), "inst required");
    assert!(close(json!({"plugin": NOTES, "surface": "modal", "id": "m:1"})).is_ok());
    assert!(close(json!({"plugin": NOTES, "surface": "modal", "id": "m:1", "inst": 1})).is_err(), "modals take no inst");
    let ev =
        |value: Value| n("ui.event", &json!({"plugin": NOTES, "surface": "panel", "id": "x", "inst": 1, "handler": "h:1", "value": value}));
    assert!(ev(json!(true)).is_ok() && ev(json!(2)).is_ok() && ev(json!("s")).is_ok());
    // An element tree's event (§6.8 rule 6) is an object or array of at most 1 KiB.
    assert!(ev(json!({"type": "click"})).is_ok() && ev(json!([1])).is_ok());
    assert!(ev(json!({"s": "x".repeat(1024)})).is_err() && ev(Value::Null).is_err() && ev(json!({"a": null})).is_err());
    let dialog = "0123456789abcdef0123456789abcdef";
    assert!(n("dialog.answer", &json!({"dialogId": dialog, "value": null})).is_ok());
    assert!(n("dialog.answer", &json!({"dialogId": dialog, "value": true})).is_ok());
    assert!(n("dialog.answer", &json!({"dialogId": dialog.to_uppercase(), "value": true})).is_err());
    assert!(n("dialog.answer", &json!({"dialogId": dialog})).is_err(), "value is required");
    assert!(n("settings.set", &json!({"key": "catalogUrl", "value": null})).is_ok());
    assert!(n("settings.set", &json!({"key": "web.enabled", "value": null})).is_err(), "null only for catalogUrl and overlay.chord");
    assert!(n("doctor.run", &json!({"consent": {"l2": true}})).is_ok());
    assert!(n("doctor.run", &json!({"ids": [], "consent": {}})).is_err());
    assert!(n("doctor.answer", &json!({"runId": "r1", "step": "HS1.a", "answer": "yes", "note": "ok"})).is_ok());
    assert!(n("install.start", &json!({"source": "catalog", "id": NOTES, "version": "1.2.0"})).is_ok());
    assert!(n("install.start", &json!({"source": "web", "url": "https://x"})).is_err());
    assert!(n("remote.pair.complete", &json!({"code": "123456", "deviceName": "Phone"})).is_ok());
    assert!(n("remote.pair.complete", &json!({"code": "12345", "deviceName": "Phone"})).is_err());
}

fn sample_health() -> Value {
    let layer = json!({"state": "ok"});
    json!({
        "layers": {"l0": layer, "l1": layer, "l2": {"state": "off", "reason": "layers.l2 is off"},
                   "l3": {"state": "unavailable", "reason": "no data pack for Steam build 11272995"}},
        "isolation": {"bwrap": true, "landlock_abi": 6, "seccomp": true, "cgroup": true},
        "kernel": {"landlockAbi": 6, "lsm": ["landlock", "lockdown"], "userns": true},
        "steam": {"running": true, "build": "11272995", "uptimeS": 120},
        "gamescope": {"present": true, "actionBinding": false},
        "hardware": {"steamosManager": "present", "interfaces": [{"name": "TdpLimit1", "backend": "remote", "owner": "com.example.tdp"}],
                     "ppd": "absent", "provider": null, "daemons": [{"name": "hhd", "present": false, "authenticated": false}],
                     "knobs": [{"knob": "tdp", "backend": "steamos-manager-remote:com.example.tdp", "owner": "steam", "coWriters": [], "overridden": false},
                               {"knob": "fan", "backend": "none", "owner": "none", "coWriters": [], "overridden": false}]},
        "debugFlag": {"present": false, "owner": "none"},
        "cdp": {"bind": "closed", "originCheck": null, "otherClients": [], "dropped": 0},
        "restartTracker": {"lines": 0},
        "web": {"bound": false},
        "l3": {"dataPack": null, "points": []},
        "safeMode": false
    })
}

#[test]
fn results_are_strict() {
    let h = sample_health();
    assert_eq!(normalize_result("health", &h).unwrap(), h);
    let mut bad = h.clone();
    bad["extra"] = json!(1);
    assert_eq!(code(normalize_result("health", &bad)), ErrorCode::Einternal);
    let mut bad = h.clone();
    bad["steam"]["build"] = Value::Null;
    assert_eq!(code(normalize_result("health", &bad)), ErrorCode::Einternal, "null never stands in for absent");
    let mut ok = h.clone();
    ok["isolation"] = Value::Null;
    assert!(normalize_result("health", &ok).is_ok(), "isolation is `…|null`");
    assert!(normalize_result("hello", &json!({"hostVersion": "0.1.0", "api": "1.1.0", "trusted": true})).is_ok());
    assert!(normalize_result("plugin.enable", &json!({})).is_ok());
    assert!(normalize_result("plugin.enable", &json!({"x": 1})).is_err());
    assert!(normalize_result("doctor.status", &json!({"state": "waiting", "results": []})).is_err());
    assert!(normalize_result("store.catalog", &json!({"plugins": [], "fetchedAt": null})).is_ok());
    assert!(normalize_result("link.open", &json!({"opened": false})).is_ok());
    let fp = format_fingerprint(&[0xab; 32]);
    assert!(normalize_result("remote.pair.start", &json!({"code": "012345", "expiresAt": 1, "fingerprint": fp})).is_ok());
    assert!(normalize_result("remote.pair.start", &json!({"code": "012345", "expiresAt": 1, "fingerprint": "AB"})).is_err());
}

#[test]
fn pushes() {
    let p = |ev: &str, payload: Value| check_push(&Push { ev: ev.into(), p: payload });
    let id = "0123456789abcdef0123456789abcdef";
    let dialog = json!({"dialogId": id, "plugin": NOTES, "pluginName": "Notes", "kind": "confirm",
                        "title": "Delete?", "body": "This cannot be undone.", "ok": "Delete", "destructive": true});
    assert!(p("dialog.open", dialog.clone()).is_ok());
    let mut over = dialog.clone();
    over["over"] = json!("m:1");
    assert!(p("dialog.open", over).is_ok());
    let url = json!({"dialogId": id, "plugin": NOTES, "pluginName": "Notes", "kind": "openUrl",
                     "title": "Open link", "url": "https://example.com/a", "domain": "example.com", "confirm": true});
    assert!(p("dialog.open", url).is_ok());
    let mut bad = dialog.clone();
    bad["kind"] = json!("prompt");
    assert!(p("dialog.open", bad).is_err());
    assert!(p("dialog.closed", json!({"dialogId": id})).is_ok());
    assert!(p("modal.closed", json!({"plugin": NOTES, "modalId": "m:3"})).is_ok());
    assert!(p("modal.closed", json!({"plugin": NOTES, "modalId": "3"})).is_err());
    assert!(p("doctor.progress", json!({"runId": "r1", "id": "K1", "status": "pass"})).is_ok());
    assert!(p("doctor.progress", json!({"runId": "r1", "id": "K1", "status": "ok"})).is_err());
    assert!(p("hardware.changed", json!({"knob": "fan"})).is_ok() && p("hardware.changed", json!({"knob": "rgb"})).is_err());
    let hw =
        json!({"dialogId": id, "plugin": NOTES, "pluginName": "Notes", "kind": "hardware", "title": "Fan", "body": "x", "knob": "fan"});
    assert!(p("dialog.open", hw.clone()).is_ok());
    let mut no_knob = hw.clone();
    no_knob.as_object_mut().unwrap().remove("knob");
    assert!(p("dialog.open", no_knob).is_err());
    let mut knob_on_confirm = dialog.clone();
    knob_on_confirm["knob"] = json!("fan");
    assert!(p("dialog.open", knob_on_confirm).is_err());
    assert!(p("toast", json!({"plugin": NOTES, "pluginName": "Notes", "title": "Saved"})).is_ok());
    assert!(p("plugins.changed", json!({})).is_ok() && p("plugins.changed", json!({"x": 1})).is_err());
    assert!(p("nope", json!({})).is_err());
    // Delivered trees are the UI validator's: an indeterminate progress bar (`value: null`)
    // passes; a null outside the tree does not.
    let busy = json!({"type": "panel", "children": [{"type": "progress", "value": null}]});
    let tree = json!({"plugin": NOTES, "surface": "panel", "id": "main", "inst": 2, "tree": busy});
    assert!(p("surface.tree", tree.clone()).is_ok());
    let modal =
        json!({"plugin": NOTES, "pluginName": "Notes", "modalId": "m:1", "surface": "panel", "id": "main", "inst": 2, "tree": busy});
    assert!(p("modal.open", modal.clone()).is_ok());
    let mut bad_tree = tree.clone();
    bad_tree["id"] = Value::Null;
    assert!(p("surface.tree", bad_tree).is_err());
    let mut bad_modal = modal;
    bad_modal["pluginName"] = Value::Null;
    assert!(p("modal.open", bad_modal).is_err());
    assert!(normalize_result("surface.open", &json!({"inst": 2, "tree": busy})).is_ok());
    assert!(normalize_result("surface.open", &json!({"inst": null, "tree": busy})).is_err());
}

#[test]
fn settings_rules() {
    let mut s = HostSettings::default();
    assert_eq!(s.get("overlay.chord"), Some(Value::Null), "no default chord");
    assert_eq!(s.get("web.enabled"), Some(json!(false)));
    assert!(!s.tcp_bound());
    s.set("web.enabled", &json!(true)).unwrap();
    assert!(s.tcp_bound());
    assert!(s.set("layers.l3", &json!(true)).is_err(), "l3 needs l2");
    s.set("layers.l2", &json!(true)).unwrap();
    s.set("layers.l3", &json!(true)).unwrap();
    s.set("layers.l2", &json!(false)).unwrap();
    assert_eq!(s.get("layers.l3"), Some(json!(false)), "turning l2 off turns l3 off");
    s.set("overlay.chord", &json!("ctrl+shift+xf86launch9")).unwrap();
    s.set("overlay.chord", &Value::Null).unwrap();
    let long = format!("ctrl+{}", "a".repeat(64));
    for bad in ["ctrl+Return", "shift+space", "a", "ctrl+", "hyper+a", "ctrl+tab", long.as_str()] {
        assert!(check_chord(bad).is_err(), "{bad}");
    }
    assert!(check_chord("xf86launch9").is_ok() && check_chord("ctrl+alt+super+shift+f5").is_ok());
    assert!(s.set("rollout.installSeed", &json!("00")).is_err());
    assert!(s.set("nope", &json!(1)).is_err());
    assert!(!s.public_view().contains_key("rollout.installSeed"));
    for k in HostSettings::KEYS {
        if k != "rollout.installSeed" {
            assert!(s.public_view().contains_key(k), "{k}");
        }
    }
    assert!(HostSettings::key_requires_trusted("layers.l2") && HostSettings::key_requires_trusted("developerMode"));
    assert!(HostSettings::key_requires_trusted("web.enabled") && HostSettings::key_requires_trusted("overlay.chord"));
    assert!(!HostSettings::key_requires_trusted("autoUpdate"));
    assert!(is_catalog_url("https://catalog.example.org/") && !is_catalog_url("http://catalog.example.org/"));
}

#[test]
fn tcp_requests() {
    use TcpPort::*;
    assert!(check_tcp_request(Loopback, 33771, Some("127.0.0.1:33771"), None, &[]).is_ok());
    assert!(check_tcp_request(Loopback, 33771, Some("127.0.0.1:33771"), Some("http://127.0.0.1:33771"), &[]).is_ok());
    assert!(check_tcp_request(Loopback, 33771, Some("localhost:33771"), None, &[]).is_err());
    assert!(check_tcp_request(Loopback, 33771, Some("127.0.0.1:33771"), Some(STEAM_PAGE_ORIGIN), &[]).is_err());
    assert!(check_tcp_request(Loopback, 33771, Some("127.0.0.1:33771"), Some("http://evil.example"), &[]).is_err());
    assert!(check_tcp_request(Loopback, 33771, None, None, &[]).is_err());
    let lan = ["192.168.1.20"];
    assert!(check_tcp_request(Lan, 33772, Some("192.168.1.20:33772"), Some("https://192.168.1.20:33772"), &lan).is_ok());
    assert!(check_tcp_request(Lan, 33772, Some("192.168.1.21:33772"), None, &lan).is_err());
    assert!(check_tcp_request(Lan, 33772, Some("192.168.1.20:33772"), Some("http://192.168.1.20:33772"), &lan).is_err());
    // The port is the listener's bound port (tests bind ephemeral ones).
    assert_eq!((Loopback.default_port(), Lan.default_port()), (33771, 33772));
    assert!(check_tcp_request(Loopback, 41000, Some("127.0.0.1:41000"), Some("http://127.0.0.1:41000"), &[]).is_ok());
    assert!(check_tcp_request(Loopback, 41000, Some("127.0.0.1:33771"), None, &[]).is_err());
    assert!(check_tcp_request(Loopback, 41000, Some("127.0.0.1:410001"), None, &[]).is_err());
    assert!(check_tcp_request(Lan, 41001, Some("192.168.1.20:41001"), None, &lan).is_ok());
    assert!(check_tcp_request(Lan, 41001, Some("192.168.1.20:33772"), None, &lan).is_err());
    for p in ["/", "/app/x.js", "/plugin-assets/a/b.png", "/media/a", "/api/ws"] {
        assert!(lan_path_allowed(p), "{p}");
    }
    assert!(!lan_path_allowed("/token") && !lan_path_allowed("/apps"));
    let csp = web_ui_csp(&crate::manifest::MediaGroups::builtin());
    let spec = include_str!("../../../../docs/spec/SPEC.md");
    let s81 = &spec[spec.find("### 8.1").unwrap()..spec.find("### 8.2").unwrap()];
    let flat = s81.split_whitespace().collect::<Vec<_>>().join(" ");
    for d in csp.split("; ") {
        let name = d.split_whitespace().next().unwrap();
        assert!(flat.contains(name), "{d}");
        if name != "media-src" && name != "connect-src" {
            assert!(flat.contains(d), "{d}");
        }
    }
    // DASH in the web UI: segments are fetched from the @steam-media origins and played from
    // `blob:` (Media Source Extensions).
    let origins: Vec<String> = crate::manifest::MediaGroups::builtin()
        .members(crate::manifest::STEAM_MEDIA)
        .unwrap()
        .iter()
        .map(|h| format!("https://{h}"))
        .collect();
    let directive = |n: &str| csp.split("; ").find(|d| d.starts_with(&format!("{n} "))).unwrap().to_owned();
    assert_eq!(directive("media-src"), format!("media-src blob: {}", origins.join(" ")));
    assert_eq!(directive("connect-src"), format!("connect-src 'self' {}", origins.join(" ")));
    assert!(origins.len() == 27 && !csp.contains("http://"), "{csp}");
}

#[test]
fn pairing_and_fingerprints() {
    assert!(PairingCode::new("012345").is_ok() && PairingCode::new("01234a").is_err() && PairingCode::new("1234567").is_err());
    assert_eq!(PairingCode::from_number(42).unwrap().as_str(), "000042");
    assert!(PairingCode::from_number(1_000_000).is_err());
    let f = format_fingerprint(&[0x0f; 32]);
    assert_eq!(f.len(), 32 * 3 - 1);
    assert!(is_fingerprint(&f) && !is_fingerprint(&f.replace(':', "")));
}

#[test]
fn consent_request_from_manifest() {
    let m = crate::manifest::Manifest::parse(
        &json!({
            "manifestVersion": 1, "id": NOTES, "name": "Notes", "version": "1.0.0", "description": "Keep notes.",
            "api": "^1.1", "main": "main.js",
            "permissions": ["network", "steam.apps.launchOptions", "system.fan", "fs.system.read"],
            "systemRead": ["/proc/cmdline"],
            "network": ["api.example.com", {"host": "cdn.example.com", "reason": "Pictures", "when": "pics"}],
            "launchOptions": {"vars": [{"name": "XESS", "values": "^(0|1)$"}], "args": [{"value": "-novid"}]},
            "settings": [{"key": "pics", "type": "toggle", "label": "Pictures", "default": false}]
        })
        .to_string(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let c = ConsentRequest::new(
        &m,
        ConsentContext { consent_id: "c1".into(), ..ConsentContext::default() },
        &crate::manifest::MediaGroups::builtin(),
    )
    .unwrap();
    let v = serde_json::to_value(&c).unwrap();
    assert_eq!(v["network"][1], json!({"host": "cdn.example.com", "reason": "Pictures", "when": "pics"}));
    assert_eq!(v["network"][0], json!({"host": "api.example.com"}));
    assert_eq!(v["launchOptions"]["args"], json!(["-novid"]));
    assert_eq!(v["launchOptions"]["vars"][0], json!({"name": "XESS", "values": "^(0|1)$"}));
    assert_eq!(v["replacesSource"], json!(false));
    assert_eq!(v["source"], json!("catalog"));
    assert_eq!(v["systemRead"], json!(["/proc/cmdline"]));
    assert_eq!(v["hardware"], json!([{"permission": "system.fan", "lines": [HARDWARE_NOT_AVAILABLE]}]));
    assert!(check_push(&Push { ev: "consent.request".into(), p: v.clone() }).is_ok(), "{v}");
    let mut no_lo = v.clone();
    no_lo["launchOptions"] = Value::Null;
    assert!(check_push(&Push { ev: "consent.request".into(), p: no_lo }).is_ok(), "launchOptions may be null");
}

#[test]
fn consent_request_phase_d_fields() {
    let m = crate::manifest::Manifest::parse(
        &json!({
            "manifestVersion": 1, "id": NOTES, "name": "Notes", "version": "1.0.0", "description": "Keep notes.", "api": "^1.2",
            "backend": "main.py", "programs": ["/usr/bin/ffprobe"], "permissions": ["steam.shim"],
            "actions": [{"id": "ntp-on", "title": "Set the clock", "type": "time.ntp-on", "params": {}}],
            "steamWrites": [{"method": "Apps.SetAppHidden"}],
            "upstream": {"repo": "https://github.com/alice/notes-decky", "commit": "0123456789abcdef0123456789abcdef01234567"},
            "contributes": {"routes": [{"id": "big", "title": "Big view", "path": "/notes"}]}
        })
        .to_string(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mut ctx = ConsentContext { consent_id: "c1".into(), local: true, ..ConsentContext::default() };
    ctx.action_descriptions.insert("ntp-on".into(), "Set the clock automatically from the internet".into());
    ctx.steam_write_reasons.insert("Apps.SetAppHidden".into(), "Hide a game from the library".into());
    ctx.lines = vec![ConsentLine { id: "backend".into(), values: BTreeMap::new() }];
    let groups = crate::manifest::MediaGroups::builtin();
    // A write the plugin-callable list does not hold, or an action hostd cannot describe, never
    // reaches the prompt with an empty line: the package is refused.
    for (field, key) in [("steam_write_reasons", "Apps.SetAppHidden"), ("action_descriptions", "ntp-on")] {
        for empty in [None, Some(" ")] {
            let mut c = ctx.clone();
            let map = if field == "steam_write_reasons" { &mut c.steam_write_reasons } else { &mut c.action_descriptions };
            match empty {
                None => map.remove(key),
                Some(t) => map.insert(key.into(), t.into()),
            };
            let e = ConsentRequest::new(&m, c, &groups).unwrap_err();
            assert!(e.contains(key), "{field} {empty:?}: {e}");
        }
    }
    let v = serde_json::to_value(ConsentRequest::new(&m, ctx, &groups).unwrap()).unwrap();
    assert_eq!((&v["backend"], &v["programs"]), (&json!(true), &json!(["/usr/bin/ffprobe"])));
    assert_eq!(
        v["actions"],
        json!([{"id": "ntp-on", "title": "Set the clock", "type": "time.ntp-on", "description": "Set the clock automatically from the internet"}])
    );
    assert_eq!(v["steamWrites"], json!([{"method": "Apps.SetAppHidden", "reason": "Hide a game from the library", "background": false}]));
    assert_eq!(v["routes"], json!([{"id": "big", "title": "Big view"}]));
    assert_eq!(v["upstream"]["checked"], json!(false), "a local package's fork claim is not checked");
    assert_eq!(v["lines"], json!([{"id": "backend", "values": {}}]));
    assert!(check_push(&Push { ev: "consent.request".into(), p: v.clone() }).is_ok(), "{v}");
    for field in ["lines", "backend", "programs", "actions", "steamWrites", "routes"] {
        let mut without = v.clone();
        without.as_object_mut().unwrap().remove(field);
        assert!(check_push(&Push { ev: "consent.request".into(), p: without }).is_err(), "{field} is required");
    }
    let mut bad_line = v;
    bad_line["lines"] = json!([{"id": "backend", "values": {"x": "y"}}]);
    assert!(check_push(&Push { ev: "consent.request".into(), p: bad_line }).is_err());
}

#[test]
fn root_action_ops_and_dialog() {
    assert_eq!(op_access("actions.list"), Some(Access::Trusted));
    assert_eq!(op_access("actions.forget"), Some(Access::Trusted));
    for ok in [json!({}), json!({"plugin": NOTES})] {
        assert!(normalize_params("actions.list", &ok).is_ok(), "{ok}");
    }
    assert!(normalize_params("actions.forget", &json!({"plugin": NOTES, "action": "ntp-on"})).is_ok());
    assert!(normalize_params("actions.forget", &json!({"plugin": NOTES})).is_ok());
    for bad in [json!({}), json!({"plugin": NOTES, "action": "Ntp"}), json!({"plugin": NOTES, "action": null})] {
        assert!(normalize_params("actions.forget", &bad).is_err(), "{bad}");
    }
    let list = |runs: Value| {
        json!([{"plugin": NOTES, "action": "ntp-on", "title": "Set the clock", "type": "time.ntp-on",
                "description": "Set the clock automatically from the internet", "everyone": false, "approvedAt": 1_800_000_000_000u64, "runs": runs}])
    };
    assert!(
        normalize_result("actions.list", &list(json!([{"at": 1, "outcome": "approved"}, {"at": 2, "outcome": "ran", "code": 0}]))).is_ok()
    );
    assert!(normalize_result("actions.list", &list(json!(vec![json!({"at": 1, "outcome": "ran", "code": 0}); 20]))).is_ok());
    assert!(
        normalize_result("actions.list", &list(json!(vec![json!({"at": 1, "outcome": "ran", "code": 0}); 21]))).is_err(),
        "at most 20 runs"
    );
    assert!(normalize_result("actions.list", &list(json!([{"at": 1, "outcome": "skipped"}]))).is_err());
    // An action dialog is answered {password, everyone} to allow, or null to decline.
    let dialog = "0123456789abcdef0123456789abcdef";
    let answer = |v: Value| normalize_params("dialog.answer", &json!({"dialogId": dialog, "value": v}));
    assert!(answer(json!({"password": "hunter2", "everyone": true})).is_ok());
    for bad in [
        json!({"password": "x"}),
        json!({"password": "x", "everyone": true, "x": 1}),
        json!({"password": null, "everyone": false}),
        json!(["x", true]),
        json!(1),
    ] {
        assert!(answer(bad.clone()).is_err(), "{bad}");
    }
    let a: DialogAnswerParams =
        serde_json::from_value(json!({"dialogId": dialog, "value": {"password": "hunter2", "everyone": false}})).unwrap();
    assert!(!format!("{a:?}").contains("hunter2"), "the password never reaches a log");
    // Its push carries the approval's catalogue lines as `prompt`, which no other kind has.
    let push = |p: Value| check_push(&Push { ev: "dialog.open".into(), p });
    let action = json!({"dialogId": dialog, "plugin": NOTES, "pluginName": "Notes", "kind": "action", "title": "Set the clock",
                        "prompt": [{"id": "approval.admin", "values": {"action": "Set the clock automatically"}}, {"id": "approval.password", "values": {}}]});
    assert!(push(action.clone()).is_ok());
    let mut no_prompt = action.clone();
    no_prompt.as_object_mut().unwrap().remove("prompt");
    assert!(push(no_prompt).is_err());
    let mut confirm = action.clone();
    confirm["kind"] = json!("confirm");
    assert!(push(confirm).is_err(), "`prompt` is for `action` only");
    let mut unknown = action;
    unknown["prompt"] = json!([{"id": "nope", "values": {}}]);
    assert!(push(unknown).is_err());
}

#[test]
fn copy_done() {
    assert!(normalize_params("copy.done", &json!({"plugin": NOTES})).is_ok());
    assert!(normalize_params("copy.done", &json!({})).is_err());
    assert!(normalize_params("copy.done", &json!({"plugin": "Not An Id"})).is_err());
    assert!(normalize_params("copy.done", &json!({"plugin": NOTES, "text": "x"})).is_err(), "the text never travels");
    assert_eq!(normalize_result("copy.done", &json!({})).unwrap(), json!({}));
    assert_eq!(op_access("copy.done"), Some(Access::Any), "any authenticated renderer");
    assert!(check_access("copy.done", ClientClass::Remote, &json!({"plugin": NOTES})).is_ok());
    assert!(check_access("copy.done", ClientClass::Unpaired, &json!({"plugin": NOTES})).is_err());
    assert!(!CONNECTION_BOUND_OPS.contains(&"copy.done"));
    assert_eq!(COPY_DONE_PER_SECOND, 4);
}

#[test]
fn plugins_list_entries() {
    let entry = json!({"id": NOTES, "name": "Notes", "version": "1.0.0", "enabled": true, "state": "stopped",
                       "robustness": "outsideSteam", "source": "file", "contributes": {}, "permissions": ["storage"],
                       "granted": ["storage"], "surfaces": [], "lateReplies": 0});
    // An entry without the v1.1 additions (an older hostd) still decodes; they are left out
    // when empty.
    assert_eq!(normalize_result("plugins.list", &json!([entry.clone()])).unwrap(), json!([entry.clone()]));
    let mut full = entry.clone();
    full["settings"] = json!([
        {"type": "toggle", "key": "sync", "label": "Sync", "default": true},
        {"type": "slider", "key": "size", "label": "Size", "min": 0, "max": 10, "step": 1, "default": 5}
    ]);
    full["icon"] = json!("/plugin-assets/io.github.alice.notes/assets/icon.png");
    full["shimCallsSuspended"] = json!(true);
    assert_eq!(normalize_result("plugins.list", &json!([full.clone()])).unwrap(), json!([full.clone()]));
    let typed: PluginEntry = serde_json::from_value(full.clone()).unwrap();
    assert_eq!(typed.settings.len(), 2);
    assert!(typed.shim_calls_suspended);
    // Settings are checked by the manifest rules: a bad definition, a repeated key, null icon.
    for (field, bad) in [
        ("settings", json!([{"type": "toggle", "key": "sync", "label": "Sync"}])),
        (
            "settings",
            json!([{"type": "toggle", "key": "a", "label": "A", "default": true},
                            {"type": "toggle", "key": "a", "label": "B", "default": false}]),
        ),
        ("settings", json!([{"type": "slider", "key": "s", "label": "S", "min": 5, "max": 1, "step": 1, "default": 3}])),
        ("settings", json!({})),
        ("icon", json!(null)),
        ("icon", json!(3)),
        ("shimCallsSuspended", json!("yes")),
    ] {
        let mut e = entry.clone();
        e[field] = bad.clone();
        assert!(normalize_result("plugins.list", &json!([e])).is_err(), "{field}: {bad}");
    }
}

#[test]
fn state_file_carries_hostd_keys() {
    // hostd's state.json (§2): the shared keys plus pluginSettings, hardwareConfirms, suspended
    // and shimCallsSuspended, each left out when empty.
    let empty = StateFile::default();
    let v = serde_json::to_value(&empty).unwrap();
    for k in ["pluginSettings", "hardwareConfirms", "suspended", "shimCallsSuspended"] {
        assert!(v.get(k).is_none(), "{k} is left out when empty");
    }
    let doc = json!({
        "enabled": [NOTES], "granted": {NOTES: ["storage"]}, "consented": {NOTES: "1.0.0"}, "openUrlApprovals": {},
        "settings": serde_json::to_value(HostSettings::default()).unwrap(),
        "pluginSettings": {NOTES: {"sync": true}},
        "hardwareConfirms": {NOTES: {"version": "1.0.0", "knobs": ["fan"]}},
        "suspended": [NOTES],
        "shimCallsSuspended": [NOTES],
    });
    let f: StateFile = serde_json::from_value(doc.clone()).unwrap();
    assert_eq!(f.plugin_settings[&PluginId::new(NOTES).unwrap()]["sync"], json!(true));
    assert!(f.hardware_confirms[&PluginId::new(NOTES).unwrap()].knobs.contains(&crate::hardware::Knob::Fan));
    assert_eq!(serde_json::to_value(&f).unwrap(), doc, "round trip");
    let mut bad = doc.clone();
    bad["hardwareConfirms"][NOTES]["knobs"] = json!(["tdp", "warp"]);
    assert!(serde_json::from_value::<StateFile>(bad).is_err());
    let mut unknown = doc;
    unknown["other"] = json!(1);
    assert!(serde_json::from_value::<StateFile>(unknown).is_err(), "still strict");
}

#[test]
fn health_media_and_hardware_warnings() {
    // Both are additions an older hostd leaves out.
    let h = sample_health();
    assert!(normalize_result("health", &h).is_ok());
    let mut with = h.clone();
    with["media"] = json!({"state": "running", "images": 12, "errors": 1, "timeouts": 0});
    with["hardware"]["warnings"] = json!(["fan curve not readable", "ppd unauthorized"]);
    assert_eq!(normalize_result("health", &with).unwrap(), with);
    let mut down = h.clone();
    down["media"] = json!({"state": "unavailable", "reason": "media.wasm is missing", "images": 0, "errors": 0, "timeouts": 0});
    assert!(normalize_result("health", &down).is_ok());
    for (ptr, bad) in [
        ("/media", json!(null)),
        ("/media", json!({"state": "busy", "images": 0, "errors": 0, "timeouts": 0})),
        ("/media", json!({"state": "idle", "images": 0, "errors": 0})),
        ("/hardware/warnings", json!(vec!["x"; 9])),
        ("/hardware/warnings", json!(["x".repeat(301)])),
        ("/hardware/warnings", json!([""])),
    ] {
        let mut b = h.clone();
        let (parent, key) = ptr.rsplit_once('/').unwrap();
        let target = if parent.is_empty() { &mut b } else { b.pointer_mut(parent).unwrap() };
        target[key] = bad.clone();
        assert!(normalize_result("health", &b).is_err(), "{ptr}: {bad}");
    }
    let many: Vec<String> = (0..12).map(|i| format!("w{i} {}", "x".repeat(400))).collect();
    let trimmed = hardware_warnings(&many);
    assert_eq!(trimmed.len(), MAX_HARDWARE_WARNINGS);
    assert!(trimmed.iter().all(|w| w.chars().count() == MAX_HARDWARE_WARNING_CHARS));
    assert!(hardware_warnings(&["", "  ", "real"]).len() == 1);
}

#[test]
fn toast_push_duration() {
    let p = |payload: Value| check_push(&Push { ev: "toast".into(), p: payload });
    let base = json!({"plugin": NOTES, "pluginName": "Notes", "title": "Saved"});
    // An older hostd's push without durationMs means the default.
    let t: ToastPush = serde_json::from_value(base.clone()).unwrap();
    assert_eq!(t.duration_ms, crate::rpc::broker::limits::TOAST_DEFAULT_MS);
    assert_eq!(serde_json::to_value(&t).unwrap()["durationMs"], json!(4000), "always sent");
    let mut d = base.clone();
    d["durationMs"] = json!(2000);
    assert!(p(d).is_ok());
    for bad in [json!(999), json!(10_001), json!(null), json!("2000")] {
        let mut d = base.clone();
        d["durationMs"] = bad.clone();
        assert!(p(d).is_err(), "{bad}");
    }
}

#[test]
fn consent_resolved_and_focus() {
    let p = |payload: Value| check_push(&Push { ev: "consent.resolved".into(), p: payload });
    let id = "0123456789abcdef0123456789abcdef";
    assert!(p(json!({"consentId": id, "accepted": true})).is_ok());
    assert!(p(json!({"consentId": id, "accepted": false})).is_ok());
    assert!(p(json!({"consentId": "XYZ", "accepted": true})).is_err());
    assert!(p(json!({"consentId": id})).is_err());
    assert!(p(json!({"consentId": id, "accepted": true, "x": 1})).is_err());
    let mut h = sample_health();
    h["focusAppid"] = json!(570);
    assert_eq!(normalize_result("health", &h).unwrap(), h);
    h["focusAppid"] = json!(0);
    assert!(normalize_result("health", &h).is_err());
    h["focusAppid"] = Value::Null;
    assert!(normalize_result("health", &h).is_err());
}
