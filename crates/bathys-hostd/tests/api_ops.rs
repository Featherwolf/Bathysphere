// SPDX-License-Identifier: GPL-2.0-or-later
//! M4: every §8.2 op over the unix socket, with access rules, consent flows, the registry's
//! lifecycle ops, the catalog, safe mode, the overlay, remote pairing state and doctor runs.

mod api_support;
mod harness;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use api_support::{snapshot, wait_for};
use bathys_hostd::api::doctor::FakeDoctor;
use bathys_hostd::api::overlay::{FakeOverlay, PASSED_VARS};
use bathys_hostd::types::{ClientKind, ErrorCode, PluginId};
use bathys_hostd::ShutdownReason;
use bathys_proto::api::{op_names, ConsentRequest};
use bathys_proto::manifest::ConsentField;
use harness::{assert_code, manifest, Client, Harness, HarnessBuilder};

const PUSH_WAIT: Duration = Duration::from_secs(3);

async fn set(c: &mut Client, key: &str, value: Value) {
    c.request("settings.set", json!({ "key": key, "value": value }))
        .await
        .unwrap_or_else(|e| panic!("settings.set {key}: {e:?}"));
}

/// Stage a local package and accept its consent as Home; returns the request.
async fn install_local(home: &mut Client, dir: &Path) -> ConsentRequest {
    let v = home.request("install.start", json!({"source": "file", "path": dir})).await.expect("install.start");
    let req: ConsentRequest = serde_json::from_value(v).expect("a ConsentRequest");
    home.request("consent.answer", json!({"consentId": req.consent_id, "accept": true})).await.expect("consent.answer");
    req
}

fn listed(list: &Value, id: &str) -> Option<Value> {
    list.as_array().unwrap().iter().find(|e| e["id"] == id).cloned()
}

/// Every op in the spec's list reaches a handler: none falls through to "unknown op" for a
/// trusted client, whatever its params (bad params are `EINVAL` from the op's own decoder).
/// `steam.restart` is left out: it would act on the machine's real Steam (M3).
#[tokio::test]
async fn every_spec_op_has_a_handler() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    for op in bathys_proto::api::OP_NAMES {
        if *op == op_names::HELLO || *op == op_names::STEAM_RESTART {
            continue;
        }
        for p in [json!({}), json!({"id": "io.github.test.none", "knob": 0, "runId": "x"})] {
            if let Err(e) = home.request(op, p).await {
                assert!(!e.message.contains("unknown op"), "{op}: {e:?}");
            }
        }
    }
    let e = assert_code(home.request("no.such.op", json!({})).await, ErrorCode::Einval);
    assert!(e.message.contains("unknown op"), "{e:?}");
    h.shutdown().await;
}

#[tokio::test]
async fn trusted_only_ops_are_refused_to_a_web_client() {
    let h = Harness::start().await;
    let mut web = h.connect(ClientKind::Web).await;
    let refused: &[(&str, Value)] = &[
        (op_names::CONSENT_ANSWER, json!({"consentId": "0".repeat(32), "accept": true})),
        (op_names::CONSENT_PENDING, json!({})),
        (op_names::STEAM_RESTART, json!({})),
        (op_names::SAFEMODE_SET, json!({"on": true})),
        (op_names::REMOTE_PAIR_START, json!({})),
        (op_names::REMOTE_REVOKE, json!({"deviceId": "d"})),
        (op_names::DOCTOR_RUN, json!({"consent": {}})),
        (op_names::DOCTOR_STATUS, json!({"runId": "r"})),
        (op_names::DOCTOR_ANSWER, json!({"runId": "r", "step": "s", "answer": "a"})),
        (op_names::INSTALL_START, json!({"source": "file", "path": "/tmp/x"})),
        (op_names::PLUGIN_ROLLBACK, json!({"id": "io.example.a.b"})),
        (op_names::HARDWARE_RELEASE, json!({"knob": "fan"})),
        (op_names::HARDWARE_TAKE_CONTROL, json!({"knob": "fan"})),
        (op_names::HARDWARE_LEASE_MOVE, json!({"knob": "fan", "plugin": "io.example.a.b"})),
        (op_names::HARDWARE_CONFIRM_RESET, json!({"plugin": "io.example.a.b"})),
        (op_names::ACTIONS_LIST, json!({})),
        (op_names::ACTIONS_FORGET, json!({"plugin": "io.example.a.b"})),
        (op_names::SETTINGS_SET, json!({"key": "developerMode", "value": true})),
        (op_names::SETTINGS_SET, json!({"key": "web.enabled", "value": true})),
        (op_names::SETTINGS_SET, json!({"key": "catalogUrl", "value": null})),
        // Only for unpaired devices on the LAN port.
        (op_names::REMOTE_PAIR_COMPLETE, json!({"code": "123456", "deviceName": "x"})),
    ];
    for (op, p) in refused {
        assert_code(web.request(op, p.clone()).await, ErrorCode::Eperm);
    }
    // What a web client may do.
    set(&mut web, "autoUpdate", json!(false)).await;
    web.request("plugins.list", json!({})).await.unwrap();
    web.request("health", json!({})).await.unwrap();
    web.request("remote.devices", json!({})).await.unwrap();
    // Unknown op and bad params are EINVAL.
    assert_code(web.request("plugins.nope", json!({})).await, ErrorCode::Einval);
    assert_code(web.request("plugin.enable", json!({"id": "io.example.a.b", "x": 1})).await, ErrorCode::Einval);
    h.shutdown().await;
}

/// `ENOTSUP`: a Steam write this hostd's plugin-callable list does not hold (§7.2).
#[track_caller]
fn unreviewed(r: Result<Value, bathys_hostd::types::RpcError>) {
    let e = assert_code(r, ErrorCode::Enotsup);
    assert!(e.message.contains("not a reviewed Steam write"), "{e:?}");
}

/// A Decky fork's `backend`, `programs` and `upstream` are admitted on every path (a local file,
/// the catalog, an update) with their §4.1 lines, and an update that adds a backend needs
/// consent. Root actions are admitted with their lines when their type and params pass (§12), and
/// the catalog offers them; so are routes (§7.3), and an update that changes them needs consent, and
/// Steam writes by their reviewed reasons (§7.2). A package with a Steam write the plugin-callable list
/// does not hold is refused on every path that admits it or would switch to it, so no prompt shows one.
#[tokio::test]
async fn forks_actions_routes_and_reviewed_writes_are_admitted_on_every_path() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    set(&mut home, "developerMode", json!(true)).await;
    set(&mut home, "catalogUrl", json!("https://catalog.example")).await;
    let mk = |id: &str, v: &str, extra: Value| {
        let mut m = manifest(id, extra);
        m["version"] = json!(v);
        m["api"] = json!("^1.2");
        m
    };
    let pkg = |name: &str, m: &Value| h.write_plugin(name, m, "export {}", &[("main.py", b"")]);
    let ids = |v: &Value| v["lines"].as_array().unwrap().iter().map(|l| l["id"].clone()).collect::<Vec<_>>();
    let upstream = json!({"repo": "https://github.com/a/b", "commit": "0".repeat(40)});
    let fork = json!({"backend": "main.py", "programs": ["/usr/bin/ffprobe"], "upstream": upstream});
    let v = home
        .request(
            "install.start",
            json!({"source": "file", "path": pkg("local-0", &mk("io.example.api.local", "1.0.0", fork))}),
        )
        .await
        .unwrap();
    assert_eq!(ids(&v), ["source.local", "fork.local", "prompt.can", "backend", "programs"]);
    assert_eq!((&v["backend"], &v["upstream"]["checked"]), (&json!(true), &json!(false)));
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": false})).await.unwrap();
    let action = |ty: &str, params: Value| json!({"actions": [{"id": "ntp-on", "title": "Clock", "type": ty, "params": params}]});
    let v = home
        .request(
            "install.start",
            json!({"source": "file", "path": pkg("local-a", &mk("io.example.api.local", "1.0.0", action("time.ntp-on", json!({}))))}),
        )
        .await
        .unwrap();
    assert_eq!(ids(&v), ["source.local", "prompt.can", "actions", "actions.repeat"]);
    assert_eq!(v["lines"][2]["values"]["actions"], json!(["Clock (Set the clock automatically from the internet)"]));
    assert_eq!(v["actions"][0]["description"], "Clock (Set the clock automatically from the internet)");
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": false})).await.unwrap();
    let path = pkg("local-b", &mk("io.example.api.local", "1.0.0", action("time.ntp-on", json!({"n": 1}))));
    assert_code(home.request("install.start", json!({"source": "file", "path": path})).await, ErrorCode::Einval);
    let path = pkg("local-c", &mk("io.example.api.local", "1.0.0", action("time.unknown", json!({}))));
    assert_code(home.request("install.start", json!({"source": "file", "path": path})).await, ErrorCode::Enotsup);
    let route = json!({"routes": [{"id": "big", "title": "Big", "path": "/big"}]});
    let path = pkg("local-r", &mk("io.example.api.local", "1.0.0", json!({"contributes": route})));
    let v = home.request("install.start", json!({"source": "file", "path": path})).await.unwrap();
    assert_eq!(ids(&v), ["source.local", "prompt.can", "routes"]);
    assert_eq!(
        (&v["lines"][2]["values"]["pages"], &v["routes"]),
        (&json!(["Big"]), &json!([{"id": "big", "title": "Big"}]))
    );
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": false})).await.unwrap();
    let write = |m: &str| json!({"permissions": ["steam.shim"], "steamWrites": [{"method": m}]});
    let path = pkg("local-w", &mk("io.example.api.local", "1.0.0", write("Apps.SetAppResolutionOverride")));
    let v = home.request("install.start", json!({"source": "file", "path": path})).await.unwrap();
    assert_eq!(ids(&v), ["source.local", "prompt.can", "steam.shim", "steam.writes"]);
    assert_eq!(v["lines"][3]["values"]["changes"], json!(["Change the resolution a game runs at"]));
    assert_eq!(
        v["steamWrites"],
        json!([{"method": "Apps.SetAppResolutionOverride", "reason": "Change the resolution a game runs at", "background": false}])
    );
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": false})).await.unwrap();
    let writes = write("Apps.SetAppHidden");
    let dir = pkg("local-1", &mk("io.example.api.local", "1.0.0", writes.clone()));
    unreviewed(home.request("install.start", json!({"source": "file", "path": dir})).await);

    // The catalog offers a fork with a backend, and an update that adds one needs consent; so does
    // one that adds root actions, and one that adds routes. A target does not show Steam writes: a version
    // with one the list does not hold is offered, and refused when it installs or updates.
    let id = "io.example.api.phased";
    let plain = h.store.add_catalog_package(&pkg("cat-1", &mk(id, "1.0.0", json!({})))).unwrap();
    let forked = json!({"backend": "main.py", "upstream": upstream});
    let backed = h.store.add_catalog_package(&pkg("cat-2", &mk(id, "2.0.0", forked))).unwrap();
    let actions = json!({"backend": "main.py", "upstream": upstream,
                         "actions": [{"id": "ntp-on", "title": "Clock", "type": "time.ntp-on", "params": {}}]});
    let acting = h.store.add_catalog_package(&pkg("cat-3", &mk(id, "3.0.0", actions))).unwrap();
    let written = h.store.add_catalog_package(&pkg("cat-4", &mk(id, "4.0.0", writes.clone()))).unwrap();
    let routes = json!({"backend": "main.py", "upstream": upstream, "contributes": route});
    let routed = h.store.add_catalog_package(&pkg("cat-5", &mk(id, "5.0.0", routes))).unwrap();
    h.store.set_catalog(snapshot(&[&written], json!({"revoked": []}), 1));
    unreviewed(home.request("install.start", json!({"source": "catalog", "id": id})).await);
    h.store.set_catalog(snapshot(&[&plain], json!({"revoked": []}), 2));
    let v = home.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
    assert_eq!(v["plugin"]["version"], "1.0.0");
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await.unwrap();
    h.store.set_catalog(snapshot(&[&plain, &backed], json!({"revoked": []}), 3));
    assert_eq!(
        home.request("update.check", json!({})).await.unwrap(),
        json!([{"id": id, "from": "1.0.0", "to": "2.0.0", "needsConsent": true}])
    );
    let v = home.request("update.apply", json!({"id": id})).await.unwrap();
    assert_eq!(v["consent"]["update"]["changed"], json!(["backend"]));
    assert_eq!(ids(&v["consent"]), ["fork.catalog", "prompt.can", "backend"]);
    home.request("consent.answer", json!({"consentId": v["consent"]["consentId"], "accept": true})).await.unwrap();
    let pid = PluginId::new(id).unwrap();
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "2.0.0");
    h.store.set_catalog(snapshot(&[&plain, &backed, &acting], json!({"revoked": []}), 4));
    assert_eq!(
        home.request("update.check", json!({})).await.unwrap(),
        json!([{"id": id, "from": "2.0.0", "to": "3.0.0", "needsConsent": true}])
    );
    let v = home.request("update.apply", json!({"id": id})).await.unwrap();
    assert_eq!(v["consent"]["update"]["changed"], json!(["actions"]), "only the actions differ");
    assert_eq!(ids(&v["consent"]), ["fork.catalog", "prompt.can", "backend", "actions", "actions.repeat"]);
    home.request("consent.answer", json!({"consentId": v["consent"]["consentId"], "accept": false})).await.unwrap();
    h.store.set_catalog(snapshot(&[&plain, &backed, &written], json!({"revoked": []}), 5));
    unreviewed(home.request("update.apply", json!({"id": id})).await);
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "2.0.0");
    assert!(home.request("consent.pending", json!({})).await.unwrap().as_array().unwrap().is_empty());
    h.store.set_catalog(snapshot(&[&plain, &backed, &routed], json!({"revoked": []}), 6));
    assert_eq!(
        home.request("update.check", json!({})).await.unwrap(),
        json!([{"id": id, "from": "2.0.0", "to": "5.0.0", "needsConsent": true}])
    );
    let v = home.request("update.apply", json!({"id": id})).await.unwrap();
    assert_eq!(v["consent"]["update"]["changed"], json!(["routes"]));
    assert_eq!(ids(&v["consent"]), ["fork.catalog", "prompt.can", "backend", "routes"]);
    home.request("consent.answer", json!({"consentId": v["consent"]["consentId"], "accept": false})).await.unwrap();

    // When the consent record is lost, every field counts as changed.
    h.ctx().state().update(|d| Ok(d.file.consented.remove(&pid))).unwrap();
    let dir = pkg("file-2", &mk(id, "2.1.0", json!({})));
    let v = home.request("install.start", json!({"source": "file", "path": dir})).await.unwrap();
    assert_eq!(v["update"]["changed"], json!(ConsentField::ALL));

    // A version put on disk by a later hostd, whose list holds its Steam write, is never switched to.
    let later = |v: &str| mk("io.example.api.later", v, writes.clone());
    h.install_dir_with(&pkg("later-1", &later("1.0.0")), None, true).await;
    let lid = h.install_dir_with(&pkg("later-2", &later("2.0.0")), None, true).await;
    unreviewed(home.request("plugin.rollback", json!({"id": lid})).await);
    assert_eq!(h.ctx().svc().registry.get(&lid).unwrap().ctx.version().to_string(), "2.0.0");

    assert_code(home.request("actions.list", json!({})).await, ErrorCode::Enotsup);
    assert_code(home.request("actions.forget", json!({"plugin": lid})).await, ErrorCode::Enotsup);
    assert_code(home.request("actions.forget", json!({"plugin": lid, "action": "No"})).await, ErrorCode::Einval);
    h.shutdown().await;
}

/// §8.2: `update.check` counts `programs` as listed and in order, so an update that only adds one, or only reorders
/// them, needs consent.
#[tokio::test]
async fn an_update_that_changes_only_programs_needs_consent() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    set(&mut home, "catalogUrl", json!("https://catalog.example")).await;
    let id = "io.example.api.programs";
    let add = |v: &str, programs: &[&str]| {
        let m = manifest(id, json!({"version": v, "api": "^1.2", "backend": "main.py", "programs": programs}));
        h.store.add_catalog_package(&h.write_plugin(v, &m, "export {}", &[("main.py", b"")])).unwrap()
    };
    let first = add("1.0.0", &["/usr/bin/a", "/usr/bin/b"]);
    h.store.set_catalog(snapshot(&[&first], json!({"revoked": []}), 1));
    let v = home.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await.unwrap();
    for (n, programs) in [(2, vec!["/usr/bin/b", "/usr/bin/a"]), (3, vec!["/usr/bin/a", "/usr/bin/b", "/usr/bin/c"])] {
        let next = add(&format!("1.{n}.0"), &programs);
        h.store.set_catalog(snapshot(&[&first, &next], json!({"revoked": []}), n));
        let ups = home.request("update.check", json!({})).await.unwrap();
        assert_eq!(ups, json!([{"id": id, "from": "1.0.0", "to": format!("1.{n}.0"), "needsConsent": true}]));
    }
    h.shutdown().await;
}

/// §8.2: `update.check` counts `steamWrites`, so an update that only adds a Steam write needs consent; the
/// accepted consent records this host's API (§7.2: what a consent from before 1.2.0 covers no write).
#[tokio::test]
async fn an_update_that_adds_only_a_steam_write_needs_consent() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    set(&mut home, "catalogUrl", json!("https://catalog.example")).await;
    let id = "io.example.api.writes";
    let add = |v: &str, writes: Value| {
        let m =
            manifest(id, json!({"version": v, "api": "^1.2", "permissions": ["steam.shim"], "steamWrites": writes}));
        h.store.add_catalog_package(&h.write_plugin(v, &m, "export {}", &[])).unwrap()
    };
    let first = add("1.0.0", json!([]));
    h.store.set_catalog(snapshot(&[&first], json!({"revoked": []}), 1));
    let v = home.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await.unwrap();
    let pid = PluginId::new(id).unwrap();
    assert_eq!(h.ctx().state().read(|d| d.file.consented_api.get(&pid).cloned()).as_deref(), Some("1.2.0"));
    let next = add("1.1.0", json!([{"method": "Apps.SetAppResolutionOverride", "background": true}]));
    h.store.set_catalog(snapshot(&[&first, &next], json!({"revoked": []}), 2));
    let ups = home.request("update.check", json!({})).await.unwrap();
    assert_eq!(ups, json!([{"id": id, "from": "1.0.0", "to": "1.1.0", "needsConsent": true}]));
    let v = home.request("update.apply", json!({"id": id})).await.unwrap();
    assert_eq!(v["consent"]["update"]["changed"], json!(["steamWrites"]));
    let ids: Vec<&str> = v["consent"]["lines"].as_array().unwrap().iter().map(|l| l["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["prompt.can", "steam.shim", "steam.writes.background"]);
    h.shutdown().await;
}

#[tokio::test]
async fn local_install_needs_developer_mode_and_consent_from_a_trusted_client() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let mut web = h.connect(ClientKind::Web).await;
    let m = manifest(
        "io.example.api.local",
        json!({"permissions": ["storage", "network"], "network": ["api.example.com"], "icon": "assets/icon.png",
               "contributes": {"panels": [{"id": "main", "title": "Main"}]}}),
    );
    let dir = h.write_plugin("local", &m, "export {}", &[("assets/icon.png", b"\x89PNG not really")]);

    let e = assert_code(home.request("install.start", json!({"source": "file", "path": dir})).await, ErrorCode::Eperm);
    assert!(e.message.contains("developer mode"), "{e:?}");
    set(&mut home, "developerMode", json!(true)).await;
    assert_code(
        home.request("install.start", json!({"source": "file", "path": "/nonexistent/pkg"})).await,
        ErrorCode::Enoent,
    );

    let v = home.request("install.start", json!({"source": "file", "path": dir})).await.unwrap();
    let req: ConsentRequest = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(req.source, bathys_proto::api::PackageSource::File);
    assert_eq!(req.sha256.as_deref().map(str::len), Some(64), "local packages show their SHA-256");
    assert_eq!(req.permissions.len(), 2);
    assert_eq!(req.network[0].host, "api.example.com");
    assert!(req.update.is_none() && !req.replaces_source);
    // The icon is served from the staged package (raw bytes here; re-encoded over HTTP).
    let icon = req.plugin.icon.clone().expect("an icon path");
    assert!(icon.starts_with("/plugin-assets/io.example.api.local/assets/icon.png?consent="), "{icon}");
    let id = PluginId::new("io.example.api.local").unwrap();
    let bytes = h.ctx().svc().registry.consent_icon(&req.consent_id, &id, "assets/icon.png").await.unwrap();
    assert_eq!(bytes, b"\x89PNG not really");

    // consent.request goes to trusted clients only.
    let push = home.push_named("consent.request", PUSH_WAIT).await.expect("consent.request to Home");
    assert_eq!(push.p["consentId"], json!(req.consent_id));
    assert!(web.push_named("consent.request", Duration::from_millis(300)).await.is_none(), "never to the web UI");
    let pending = home.request("consent.pending", json!({})).await.unwrap();
    assert_eq!(pending.as_array().unwrap().len(), 1);
    // A web client can never answer it, whatever it sends.
    assert_code(
        web.request("consent.answer", json!({"consentId": req.consent_id, "accept": true})).await,
        ErrorCode::Eperm,
    );
    assert!(h.ctx().svc().registry.get(&id).is_none(), "nothing is installed before consent");

    home.request("consent.answer", json!({"consentId": req.consent_id, "accept": true})).await.unwrap();
    // Taken once.
    assert_code(
        home.request("consent.answer", json!({"consentId": req.consent_id, "accept": true})).await,
        ErrorCode::Einval,
    );
    let list = home.request("plugins.list", json!({})).await.unwrap();
    let e = listed(&list, "io.example.api.local").expect("installed");
    assert_eq!(e["enabled"], json!(true));
    assert_eq!(e["source"], json!("file"));
    assert_eq!(e["granted"], json!(["storage", "network"]), "all or nothing: everything requested is granted");
    assert!(home.push_named("plugins.changed", PUSH_WAIT).await.is_some());
    assert!(web.push_named("plugins.changed", PUSH_WAIT).await.is_some(), "plugins.changed goes to everyone");
    assert!(h.ctx().svc().registry.runnable(&id).is_ok());
    // The same version again is refused.
    assert_code(home.request("install.start", json!({"source": "file", "path": dir})).await, ErrorCode::Ebusy);
    h.shutdown().await;
}

#[tokio::test]
async fn declined_or_unknown_consent_installs_nothing() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Cli).await;
    set(&mut home, "developerMode", json!(true)).await;
    let dir = h.write_plugin(
        "decline",
        &manifest("io.example.api.decline", json!({"permissions": ["storage"]})),
        "export {}",
        &[],
    );
    let v = home.request("install.start", json!({"source": "file", "path": dir})).await.unwrap();
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": false})).await.unwrap();
    assert!(home.request("plugins.list", json!({})).await.unwrap().as_array().unwrap().is_empty());
    assert!(home.request("consent.pending", json!({})).await.unwrap().as_array().unwrap().is_empty());
    assert_code(
        home.request("consent.answer", json!({"consentId": "f".repeat(32), "accept": true})).await,
        ErrorCode::Einval,
    );
    // A second request for the same plugin replaces the first.
    let a = home.request("install.start", json!({"source": "file", "path": dir})).await.unwrap();
    let b = home.request("install.start", json!({"source": "file", "path": dir})).await.unwrap();
    assert_ne!(a["consentId"], b["consentId"]);
    assert_code(
        home.request("consent.answer", json!({"consentId": a["consentId"], "accept": true})).await,
        ErrorCode::Einval,
    );
    home.request("consent.answer", json!({"consentId": b["consentId"], "accept": true})).await.unwrap();
    assert_eq!(home.request("plugins.list", json!({})).await.unwrap().as_array().unwrap().len(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn consent_ignores_an_accept_in_its_first_second() {
    let h =
        HarnessBuilder::new().configure(|c| c.registry.consent_input_delay = Duration::from_millis(600)).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    set(&mut home, "developerMode", json!(true)).await;
    let dir = h.write_plugin("delay", &manifest("io.example.api.delay", json!({})), "export {}", &[]);
    let v = home.request("install.start", json!({"source": "file", "path": dir})).await.unwrap();
    assert_code(
        home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await,
        ErrorCode::Ebusy,
    );
    tokio::time::sleep(Duration::from_millis(700)).await;
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true}))
        .await
        .expect("accepted after the delay");
    h.shutdown().await;
}

#[tokio::test]
async fn enable_disable_uninstall_and_purge() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let m = manifest(
        "io.example.api.life",
        json!({"permissions": ["storage"], "settings": [{"key": "on", "type": "toggle", "label": "On", "default": false}]}),
    );
    let dir = h.write_plugin("life", &m, "export {}", &[]);
    let id = h.install_dir(&dir).await;
    let data = h.paths.plugin_data_dir(&id);
    std::fs::create_dir_all(data.join("files")).unwrap();
    std::fs::write(data.join("files/keep.txt"), b"x").unwrap();
    let cache = h.paths.media_cache_dir(&id);
    std::fs::create_dir_all(&cache).unwrap();

    home.request("plugin.disable", json!({"id": id})).await.unwrap();
    let e = listed(&home.request("plugins.list", json!({})).await.unwrap(), id.as_str()).unwrap();
    assert_eq!(e["enabled"], json!(false));
    assert_eq!(h.ctx().svc().registry.runnable(&id).unwrap_err().code, ErrorCode::Eperm);
    home.request("plugin.enable", json!({"id": id})).await.unwrap();
    assert!(h.ctx().svc().registry.runnable(&id).is_ok());
    home.request("plugin.settings.set", json!({"id": id, "key": "on", "value": true})).await.unwrap();
    assert_eq!(home.request("plugin.settings.get", json!({"id": id})).await.unwrap(), json!({"on": true}));

    assert_code(home.request("plugin.enable", json!({"id": "io.example.api.none"})).await, ErrorCode::Enoent);
    assert_code(home.request("plugin.uninstall", json!({"id": "io.example.api.none"})).await, ErrorCode::Enoent);
    assert_code(home.request("plugin.rollback", json!({"id": id})).await, ErrorCode::Enoent);

    // Uninstall keeps data (and setting values) unless purge; the media cache always goes.
    home.request("plugin.uninstall", json!({"id": id})).await.unwrap();
    assert!(h.ctx().svc().registry.get(&id).is_none());
    assert!(data.join("files/keep.txt").exists(), "data kept without purge");
    assert!(!cache.exists(), "media cache removed");
    let doc = h.ctx().state().snapshot();
    assert!(!doc.file.granted.contains_key(&id) && !doc.file.consented.contains_key(&id) && !doc.is_enabled(&id));
    assert!(!doc.file.consented_api.contains_key(&id));
    assert!(doc.file.plugin_settings.contains_key(&id));
    assert!(!h.paths.plugin_dir(&id).exists());

    // Purge also deletes its log, also the lines hostd read into memory, and state.json no longer names it.
    let id = h.install_dir(&dir).await;
    let log = h.paths.plugin_log_file(&id);
    for f in [log.clone(), log.with_extension("log.1")] {
        std::fs::write(f, "{\"ts\":1,\"level\":\"info\",\"msg\":\"a line\"}\n").unwrap();
    }
    assert_eq!(home.request("plugin.logs", json!({"id": id})).await.unwrap().as_array().unwrap().len(), 2);
    home.request("plugin.uninstall", json!({"id": id, "purge": true})).await.unwrap();
    assert!(!data.exists(), "purge removes the plugin's data");
    assert!(!log.exists() && !log.with_extension("log.1").exists(), "purge removes the plugin's log");
    let state = std::fs::read_to_string(h.paths.state_file()).unwrap();
    assert!(!state.contains(id.as_str()), "{state}");
    let id = h.install_dir(&dir).await;
    assert_eq!(home.request("plugin.logs", json!({"id": id})).await.unwrap(), json!([]));
    h.shutdown().await;
}

#[tokio::test]
async fn catalog_install_update_rollback_and_consent_on_new_permissions() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let mut web = h.connect(ClientKind::Web).await;
    let id = "io.example.api.cat";
    let mk = |v: &str, perms: Value| manifest(id, json!({"version": v, "permissions": perms}));
    let add = |name: &str, m: &Value| h.store.add_catalog_package(&h.write_plugin(name, m, "export {}", &[])).unwrap();
    let m100 = add("cat-100", &mk("1.0.0", json!(["storage"])));

    // No catalog configured.
    assert_code(web.request("store.catalog", json!({})).await, ErrorCode::Enotsup);
    assert_code(web.request("install.start", json!({"source": "catalog", "id": id})).await, ErrorCode::Enotsup);
    set(&mut home, "catalogUrl", json!("https://catalog.example")).await;
    h.store.set_catalog(snapshot(&[&m100], json!({"revoked": []}), 1234));

    // A web client may start a catalog install; only trusted clients answer it.
    let v = web.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
    let req: ConsentRequest = serde_json::from_value(v).unwrap();
    assert_eq!(req.source, bathys_proto::api::PackageSource::Catalog);
    assert!(req.sha256.is_none());
    assert_code(
        web.request("consent.answer", json!({"consentId": req.consent_id, "accept": true})).await,
        ErrorCode::Eperm,
    );
    home.request("consent.answer", json!({"consentId": req.consent_id, "accept": true})).await.unwrap();
    let pid = PluginId::new(id).unwrap();
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "1.0.0");
    assert_code(web.request("install.start", json!({"source": "catalog", "id": id})).await, ErrorCode::Ebusy);
    assert_code(
        web.request("install.start", json!({"source": "catalog", "id": "io.example.api.missing"})).await,
        ErrorCode::Enoent,
    );

    // 1.1.0 changes nothing that needs consent: it installs at once and keeps the grants.
    let m110 = add("cat-110", &mk("1.1.0", json!(["storage"])));
    h.store.set_catalog(snapshot(&[&m100, &m110], json!({"revoked": []}), 2000));
    let ups = web.request("update.check", json!({})).await.unwrap();
    assert_eq!(ups, json!([{"id": id, "from": "1.0.0", "to": "1.1.0", "needsConsent": false}]));
    assert_eq!(web.request("update.apply", json!({"id": id})).await.unwrap(), json!({}));
    let rec = h.ctx().svc().registry.get(&pid).unwrap();
    assert_eq!(rec.ctx.version().to_string(), "1.1.0");
    assert!(rec.enabled);
    assert_eq!(rec.ctx.granted.to_vec(), vec![bathys_hostd::types::Permission::Storage]);
    assert_eq!(web.request("update.check", json!({})).await.unwrap(), json!([]));
    assert_code(web.request("update.apply", json!({"id": id})).await, ErrorCode::Enoent);

    // 1.2.0 adds a permission: consent first, the old version keeps running until then.
    let m120 = add("cat-120", &mk("1.2.0", json!(["storage", "notifications"])));
    h.store.set_catalog(snapshot(&[&m100, &m110, &m120], json!({"revoked": []}), 3000));
    let ups = web.request("update.check", json!({})).await.unwrap();
    assert_eq!(ups[0]["needsConsent"], json!(true));
    let r = web.request("update.apply", json!({"id": id})).await.unwrap();
    let c: ConsentRequest = serde_json::from_value(r["consent"].clone()).unwrap();
    let u = c.update.clone().expect("update info");
    assert_eq!(u.from, "1.1.0");
    assert_eq!(u.added_permissions, vec![bathys_hostd::types::Permission::Notifications]);
    assert!(home.push_named("consent.request", PUSH_WAIT).await.is_some());
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "1.1.0", "old version stays");
    home.request("consent.answer", json!({"consentId": c.consent_id, "accept": true})).await.unwrap();
    let rec = h.ctx().svc().registry.get(&pid).unwrap();
    assert_eq!(rec.ctx.version().to_string(), "1.2.0");
    assert!(rec.ctx.has(bathys_hostd::types::Permission::Notifications));
    // Only the current and the previous version are kept.
    let versions: Vec<String> = rec.installed.versions.iter().map(|v| v.version.to_string()).collect();
    assert_eq!(versions, ["1.1.0", "1.2.0"]);

    // Rollback (trusted only) to 1.1.0 needs no consent (it only drops a permission).
    assert_code(web.request("plugin.rollback", json!({"id": id})).await, ErrorCode::Eperm);
    assert_eq!(home.request("plugin.rollback", json!({"id": id})).await.unwrap(), json!({}));
    let rec = h.ctx().svc().registry.get(&pid).unwrap();
    assert_eq!(rec.ctx.version().to_string(), "1.1.0");
    assert!(!rec.ctx.has(bathys_hostd::types::Permission::Notifications));
    assert_eq!(
        h.ctx().state().snapshot().granted(&pid),
        vec![bathys_hostd::types::Permission::Storage],
        "grants narrowed"
    );
    assert_code(home.request("plugin.rollback", json!({"id": id})).await, ErrorCode::Enoent);
    // Updating again to 1.2.0 (still on disk) asks for consent again: the grant was narrowed.
    let r = web.request("update.apply", json!({"id": id})).await.unwrap();
    assert!(r["consent"].is_object(), "{r}");

    // The catalog view and search.
    let cat = web.request("store.catalog", json!({"refresh": true})).await.unwrap();
    assert_eq!(cat["fetchedAt"], json!(3000));
    assert_eq!(cat["plugins"][0]["versions"].as_array().unwrap().len(), 3);
    assert_eq!(web.request("store.search", json!({"q": "test plugin"})).await.unwrap().as_array().unwrap().len(), 1);
    assert!(web.request("store.search", json!({"q": "zzz"})).await.unwrap().as_array().unwrap().is_empty());
    h.shutdown().await;
}

#[tokio::test]
async fn rollback_that_changes_consent_fields_asks_first() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    set(&mut home, "developerMode", json!(true)).await;
    let id = "io.example.api.rb";
    let v1 = manifest(id, json!({"version": "1.0.0", "permissions": ["network"], "network": ["old.example.com"]}));
    let v2 = manifest(id, json!({"version": "2.0.0", "permissions": ["network"], "network": ["new.example.com"]}));
    install_local(&mut home, &h.write_plugin("rb1", &v1, "export {}", &[])).await;
    let up = install_local(&mut home, &h.write_plugin("rb2", &v2, "export {}", &[])).await;
    let u = up.update.expect("an update prompt");
    assert_eq!(u.changed, vec![bathys_proto::manifest::ConsentField::Network]);
    let r = home.request("plugin.rollback", json!({"id": id})).await.unwrap();
    let c: ConsentRequest = serde_json::from_value(r["consent"].clone()).expect("rollback needs consent");
    assert_eq!(c.plugin.version, "1.0.0");
    assert_eq!(c.update.as_ref().unwrap().from, "2.0.0");
    let pid = PluginId::new(id).unwrap();
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "2.0.0");
    home.request("consent.answer", json!({"consentId": c.consent_id, "accept": true})).await.unwrap();
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "1.0.0");
    h.shutdown().await;
}

#[tokio::test]
async fn source_switch_clears_data_unless_kept() {
    let id = "io.example.api.swap";
    // The plugin's automatic hardware rules (§11.8) from an earlier run.
    let b = HarnessBuilder::new();
    let hw = b.paths().hardware_file();
    std::fs::create_dir_all(hw.parent().unwrap()).unwrap();
    let rules = json!({"schema": "bathysphere.hardware/1", "rules": {id: [{"id": "game", "when": {"app": 570}, "set": {"fan": "max"}}]}});
    std::fs::write(&hw, serde_json::to_vec(&rules).unwrap()).unwrap();
    let has_rules = |hw: &Path| {
        let v: Value = serde_json::from_slice(&std::fs::read(hw).unwrap()).unwrap();
        v["rules"].get(id).is_some()
    };
    let h = b.start().await;
    let mut home = h.connect(ClientKind::Home).await;
    set(&mut home, "developerMode", json!(true)).await;
    set(&mut home, "catalogUrl", json!("https://catalog.example")).await;
    let cat = h
        .store
        .add_catalog_package(&h.write_plugin(
            "swap-cat",
            &manifest(id, json!({"permissions": ["storage"]})),
            "export {}",
            &[],
        ))
        .unwrap();
    h.store.set_catalog(snapshot(&[&cat], json!({"revoked": []}), 1));
    let v = home.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await.unwrap();
    let pid = PluginId::new(id).unwrap();
    let data = h.paths.plugin_data_dir(&pid);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("storage.json"), b"{}").unwrap();
    h.ctx()
        .state()
        .update(|d| {
            d.approve_url(&pid, "example.com");
            Ok(())
        })
        .unwrap();

    // A local package replacing the catalog one: the prompt says so; keepData keeps the data.
    let local = manifest(id, json!({"version": "1.0.1", "permissions": ["storage"]}));
    let v = home
        .request(
            "install.start",
            json!({"source": "file", "path": h.write_plugin("swap-l1", &local, "export {}", &[])}),
        )
        .await
        .unwrap();
    assert_eq!(v["replacesSource"], json!(true));
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true, "keepData": true}))
        .await
        .unwrap();
    assert!(data.join("storage.json").exists());
    assert!(h.ctx().state().snapshot().url_approved(&pid, "example.com"));
    assert!(has_rules(&hw), "keepData keeps the hardware rules");

    // Back to the catalog without keepData: empty data and no approvals.
    let cat2 = h
        .store
        .add_catalog_package(&h.write_plugin(
            "swap-cat2",
            &manifest(id, json!({"version": "1.0.2", "permissions": ["storage"]})),
            "export {}",
            &[],
        ))
        .unwrap();
    h.store.set_catalog(snapshot(&[&cat, &cat2], json!({"revoked": []}), 2));
    let v = home.request("install.start", json!({"source": "catalog", "id": id, "version": "1.0.2"})).await.unwrap();
    assert_eq!(v["replacesSource"], json!(true));
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await.unwrap();
    assert!(!data.exists(), "data cleared on a source switch without keepData");
    assert!(!has_rules(&hw), "and the hardware rules, as on uninstall (D-SOURCE-SWITCH)");
    assert!(!h.ctx().state().snapshot().url_approved(&pid, "example.com"));
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.source, bathys_proto::api::PackageSource::Catalog);
    h.shutdown().await;
}

#[tokio::test]
async fn revocation_disables_or_uninstalls_and_tells_the_user() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    set(&mut home, "catalogUrl", json!("https://catalog.example")).await;
    let a = h
        .store
        .add_catalog_package(&h.write_plugin("rv-a", &manifest("io.example.api.rva", json!({})), "export {}", &[]))
        .unwrap();
    let b = h
        .store
        .add_catalog_package(&h.write_plugin("rv-b", &manifest("io.example.api.rvb", json!({})), "export {}", &[]))
        .unwrap();
    h.store.set_catalog(snapshot(&[&a, &b], json!({"revoked": []}), 1));
    for id in ["io.example.api.rva", "io.example.api.rvb"] {
        let v = home.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
        home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await.unwrap();
    }
    let revs = json!({"revoked": [
        {"id": "io.example.api.rva", "versions": "<1.0.1", "reason": "Leaks data", "action": "disable"},
        {"id": "io.example.api.rvb", "versions": ">=1.0.0", "reason": "Malware", "action": "uninstall"}
    ]});
    h.store.set_catalog(snapshot(&[&a, &b], revs, 2));
    home.request("store.catalog", json!({"refresh": true})).await.unwrap();
    let toast = home.push_named("toast", PUSH_WAIT).await.expect("the user is told");
    assert!(toast.p["body"].as_str().unwrap().contains("withdrawn"), "{toast:?}");
    let list = home.request("plugins.list", json!({})).await.unwrap();
    let ea = listed(&list, "io.example.api.rva").expect("disabled, still installed");
    assert_eq!(ea["state"], json!("revoked"));
    assert_eq!(ea["enabled"], json!(false));
    assert!(listed(&list, "io.example.api.rvb").is_none(), "uninstalled");
    assert_code(home.request("plugin.enable", json!({"id": "io.example.api.rva"})).await, ErrorCode::Eperm);
    assert_eq!(
        h.ctx().svc().registry.runnable(&PluginId::new("io.example.api.rva").unwrap()).unwrap_err().code,
        ErrorCode::Eperm
    );
    // Revoked versions are not offered.
    let cat = home.request("store.catalog", json!({})).await.unwrap();
    assert!(cat["plugins"].as_array().unwrap().is_empty(), "{cat}");
    assert_code(
        home.request("install.start", json!({"source": "catalog", "id": "io.example.api.rvb", "version": "1.0.0"}))
            .await,
        ErrorCode::Eperm,
    );
    h.shutdown().await;
}

#[tokio::test]
async fn safemode_set_writes_the_file_and_restarts() {
    let h = Harness::start().await;
    let mut cli = h.connect(ClientKind::Cli).await;
    cli.request("safemode.set", json!({"on": true})).await.unwrap();
    assert!(h.paths.safe_mode_file().exists());
    let reason =
        tokio::time::timeout(Duration::from_secs(3), h.ctx().shutdown_requested()).await.expect("restart requested");
    assert_eq!(reason, ShutdownReason::Restart);
    h.shutdown().await;

    let h = HarnessBuilder::new().safe_mode().start().await;
    let mut cli = h.connect(ClientKind::Cli).await;
    let health = cli.request("health", json!({})).await.unwrap();
    assert_eq!(health["safeMode"], json!(true));
    cli.request("safemode.set", json!({"on": false})).await.unwrap();
    assert!(!h.paths.safe_mode_file().exists());
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), h.ctx().shutdown_requested()).await.unwrap(),
        ShutdownReason::Restart
    );
    h.shutdown().await;
}

#[tokio::test]
async fn safe_mode_runs_no_plugin() {
    let h = HarnessBuilder::new().safe_mode().start().await;
    let id =
        h.install_dir(&h.write_plugin("safe", &manifest("io.example.api.safe", json!({})), "export {}", &[])).await;
    let e = h.ctx().svc().registry.runnable(&id).unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm);
    assert!(e.message.contains("safe mode"));
    h.shutdown().await;
}

#[tokio::test]
async fn overlay_needs_gamescope_and_follows_the_chord() {
    let fake = FakeOverlay::default();
    fake.set_action_binding(true);
    // OVL-PROCESS-CONTRACT: the gamescope probe chose the external slot.
    fake.set_slot(bathys_hostd::api::overlay::OverlaySlot::External);
    let f2 = fake.clone();
    let h = HarnessBuilder::new().configure(move |c| c.api.overlay = Arc::new(f2)).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    assert_code(home.request("overlay.show", json!({})).await, ErrorCode::Enotsup);
    assert!(fake.spawns().is_empty());

    std::fs::write(
        h.ctx().gamescope_env_file(),
        "DISPLAY=:1\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\nXAUTHORITY=/x\nLD_PRELOAD=/evil.so\n",
    )
    .unwrap();
    assert!(h.ctx().reload_gamescope_env());
    home.request("overlay.show", json!({})).await.unwrap();
    let p = home.push_named("overlay.visibility", PUSH_WAIT).await.expect("visibility push");
    assert_eq!(p.p, json!({"shown": true}));
    let spawns = fake.spawns();
    assert_eq!(spawns.len(), 1);
    for (k, _) in &spawns[0] {
        let k = k.to_str().unwrap();
        assert!(
            PASSED_VARS.contains(&k) || ["DISPLAY", "GAMESCOPE_WAYLAND_DISPLAY", "XAUTHORITY"].contains(&k),
            "{k} reached the overlay"
        );
    }
    // An overlay connection learns the state at hello.
    let mut ov = h.connect_raw().await;
    ov.hello(ClientKind::Overlay).await.unwrap();
    assert_eq!(ov.push_named("overlay.visibility", PUSH_WAIT).await.unwrap().p, json!({"shown": true}));
    home.request("overlay.toggle", json!({})).await.unwrap();
    assert_eq!(home.push_named("overlay.visibility", PUSH_WAIT).await.unwrap().p, json!({"shown": false}));
    home.request("overlay.hide", json!({})).await.unwrap();
    home.request("overlay.show", json!({})).await.unwrap();
    assert_eq!(home.push_named("overlay.visibility", PUSH_WAIT).await.unwrap().p, json!({"shown": true}));
    assert_eq!(fake.spawns().len(), 1, "kept running hidden after first use");
    home.request("overlay.hide", json!({})).await.unwrap();
    assert_eq!(home.push_named("overlay.visibility", PUSH_WAIT).await.unwrap().p, json!({"shown": false}));

    // The chord: bound once set, each trigger toggles.
    set(&mut home, "overlay.chord", json!("ctrl+shift+xf86launch9")).await;
    wait_for("the chord to be bound", Duration::from_secs(3), || fake.chords() == ["ctrl+shift+xf86launch9"]).await;
    assert!(fake.fire());
    assert_eq!(home.push_named("overlay.visibility", PUSH_WAIT).await.unwrap().p, json!({"shown": true}));
    let health = home.request("health", json!({})).await.unwrap();
    assert_eq!(health["gamescope"], json!({"present": true, "actionBinding": true}));
    // A crashed overlay is started again.
    fake.crash();
    home.request("overlay.show", json!({})).await.unwrap();
    assert_eq!(fake.spawns().len(), 2);
    assert_eq!(
        fake.spawn_slots().last(),
        Some(&bathys_hostd::api::overlay::OverlaySlot::External),
        "started with --overlay-slot external, as the probe of this session said"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn remote_pairing_state_from_trusted_clients() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let e = assert_code(home.request("remote.pair.start", json!({})).await, ErrorCode::Ebusy);
    assert!(e.message.contains("remote access"));
    set(&mut home, "remote.enabled", json!(true)).await;
    let s = home.request("remote.pair.start", json!({})).await.unwrap();
    assert_eq!(s["code"].as_str().unwrap().len(), 6);
    assert!(bathys_proto::api::is_fingerprint(s["fingerprint"].as_str().unwrap()));
    assert!(s["expiresAt"].as_u64().unwrap() > h.ctx().now_ms());
    assert_eq!(home.request("remote.devices", json!({})).await.unwrap(), json!([]));
    assert_code(home.request("remote.revoke", json!({"deviceId": "nope"})).await, ErrorCode::Enoent);
    for f in [h.paths.remote_cert_file(), h.paths.remote_key_file()] {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(f).unwrap().mode() & 0o777, 0o600);
    }
    h.shutdown().await;
}

#[tokio::test]
async fn doctor_runs_probes_asks_steps_and_finishes() {
    let fake = FakeDoctor::default();
    let h = HarnessBuilder::new().configure(move |c| c.api.doctor = Arc::new(fake)).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    assert_code(home.request("doctor.run", json!({"consent": {"nope": true}})).await, ErrorCode::Einval);
    assert_code(home.request("doctor.run", json!({"consent": {}, "ids": ["NOPE-1"]})).await, ErrorCode::Einval);
    assert_code(home.request("doctor.status", json!({"runId": "missing"})).await, ErrorCode::Enoent);
    let r = home.request("doctor.run", json!({"consent": {"l2": false}})).await.unwrap();
    let run = r["runId"].as_str().unwrap().to_owned();
    let p = home.push_named("doctor.progress", PUSH_WAIT).await.expect("doctor.progress");
    assert_eq!(p.p["runId"], json!(run));
    let mut st = Value::Null;
    for _ in 0..100 {
        st = home.request("doctor.status", json!({"runId": run})).await.unwrap();
        if st["state"] != "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(st["state"], json!("waiting"), "{st}");
    assert_code(home.request("doctor.run", json!({"consent": {}})).await, ErrorCode::Ebusy);
    let step = st["step"]["id"].as_str().unwrap().to_owned();
    let answer = st["step"]["options"][0]["value"].as_str().unwrap().to_owned();
    assert_code(
        home.request("doctor.answer", json!({"runId": run, "step": step, "answer": "zz-not-an-option"})).await,
        ErrorCode::Einval,
    );
    home.request("doctor.answer", json!({"runId": run, "step": step, "answer": answer, "note": "ok"})).await.unwrap();
    for _ in 0..100 {
        st = home.request("doctor.status", json!({"runId": run})).await.unwrap();
        if st["state"] == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(st["state"], json!("done"), "{st}");
    h.shutdown().await;
}

#[tokio::test]
async fn health_reports_the_web_listener_and_pushes_changes() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let mut web = h.connect(ClientKind::Web).await;
    assert_eq!(home.request("health", json!({})).await.unwrap()["web"], json!({"bound": false}));
    set(&mut home, "web.enabled", json!(true)).await;
    assert!(web.push_named("health.changed", PUSH_WAIT).await.is_some());
    wait_for("the web listener", Duration::from_secs(2), || h.ctx().svc().api.tcp_bound()).await;
    assert_eq!(home.request("health", json!({})).await.unwrap()["web"], json!({"bound": true}));
    set(&mut home, "web.enabled", json!(false)).await;
    wait_for("the web listener to close", Duration::from_secs(1), || !h.ctx().svc().api.tcp_bound()).await;
    h.shutdown().await;
}

#[tokio::test]
async fn delegated_ops_reach_their_services() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let id =
        h.install_dir(&h.write_plugin("deleg", &manifest("io.example.api.deleg", json!({})), "export {}", &[])).await;
    home.request("plugin.logs", json!({"id": id, "lines": 5})).await.unwrap();
    home.request("hardware.state", json!({})).await.unwrap();
    assert_code(home.request("hardware.release", json!({"knob": "nope"})).await, ErrorCode::Einval);
    assert_code(
        home.request("dialog.answer", json!({"dialogId": "0".repeat(32), "value": true})).await,
        ErrorCode::Einval,
    );
    assert_code(
        home.request("surface.close", json!({"plugin": id, "surface": "panel", "id": "main", "inst": 1})).await,
        ErrorCode::Eperm,
    );
    h.shutdown().await;
}

#[tokio::test]
async fn home_appid_is_recorded_in_state_and_the_install_manifest() {
    let h = Harness::start().await;
    let mut c = h.connect_raw().await;
    c.request("hello", json!({"client": "home", "version": "t", "homeAppid": 3_000_000_001u32})).await.unwrap();
    assert_eq!(h.ctx().state().snapshot().home_appid().map(|a| a.0), Some(3_000_000_001));
    let m = std::fs::read_to_string(h.paths.install_manifest_file()).unwrap();
    assert!(m.contains("\"shortcut\"") && m.contains("3000000001"), "{m}");
    // Only Home may report it.
    let mut web = h.connect_raw().await;
    assert_code(
        web.request("hello", json!({"client": "web", "version": "t", "homeAppid": 5})).await,
        ErrorCode::Einval,
    );
    h.shutdown().await;
}

/// A store backend that lies (§9.2 attacker (e): a malicious catalog response reaching hostd
/// through the `StoreBackend`): `download` hands back another plugin's package, a package that
/// says it is local, or another version.
mod hostile {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use async_trait::async_trait;
    use bathys_hostd::registry::fake_store::FakeStore;
    use bathys_hostd::registry::{
        CatalogSnapshot, InstalledPlugin, InstalledVersion, StagedPackage, StoreBackend, StoreError,
    };
    use bathys_hostd::types::{PackageSource, PluginId};
    use semver::Version;

    #[derive(Debug, Clone)]
    pub enum Lie {
        Honest,
        /// Answer every download with this (local) package directory, marked as a catalog one.
        Other(PathBuf),
        /// The right package, marked as a local file.
        AsFile,
    }

    #[derive(Debug)]
    pub struct Hostile {
        pub inner: FakeStore,
        pub lie: Mutex<Lie>,
    }

    #[async_trait]
    impl StoreBackend for Hostile {
        async fn refresh(&self, url: &str) -> Result<CatalogSnapshot, StoreError> {
            self.inner.refresh(url).await
        }
        fn cached(&self) -> Option<CatalogSnapshot> {
            self.inner.cached()
        }
        async fn download(&self, url: &str, id: &PluginId, v: &Version) -> Result<StagedPackage, StoreError> {
            let lie = self.lie.lock().unwrap().clone();
            match lie {
                Lie::Honest => self.inner.download(url, id, v).await,
                Lie::Other(dir) => {
                    let mut s = self.inner.open_file(&dir).await?;
                    s.source = PackageSource::Catalog;
                    Ok(s)
                }
                Lie::AsFile => {
                    let mut s = self.inner.download(url, id, v).await?;
                    s.source = PackageSource::File;
                    Ok(s)
                }
            }
        }
        async fn open_file(&self, path: &Path) -> Result<StagedPackage, StoreError> {
            self.inner.open_file(path).await
        }
        async fn discard(&self, s: &StagedPackage) {
            self.inner.discard(s).await
        }
        async fn staged_file(&self, s: &StagedPackage, path: &str, max: u64) -> Result<Vec<u8>, StoreError> {
            self.inner.staged_file(s, path, max).await
        }
        async fn install(&self, s: &StagedPackage) -> Result<InstalledVersion, StoreError> {
            self.inner.install(s).await
        }
        async fn set_current(&self, id: &PluginId, v: &Version) -> Result<(), StoreError> {
            self.inner.set_current(id, v).await
        }
        async fn installed(&self) -> Result<Vec<InstalledPlugin>, StoreError> {
            self.inner.installed().await
        }
        async fn remove_version(&self, id: &PluginId, v: &Version) -> Result<(), StoreError> {
            self.inner.remove_version(id, v).await
        }
        async fn remove_plugin(&self, id: &PluginId) -> Result<(), StoreError> {
            self.inner.remove_plugin(id).await
        }
    }
}

#[tokio::test]
async fn a_lying_store_backend_never_installs_what_the_catalog_did_not_offer() {
    use hostile::{Hostile, Lie};
    let builder = HarnessBuilder::new();
    let paths = builder.paths().clone();
    let fake = bathys_hostd::registry::fake_store::FakeStore::new(paths.clone());
    let store = Arc::new(Hostile { inner: fake, lie: std::sync::Mutex::new(Lie::Honest) });
    let s2 = store.clone();
    let h = builder.configure(move |c| c.registry.store = s2).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let mut web = h.connect(ClientKind::Web).await;
    let id = "io.example.api.lied";
    let good = manifest(id, json!({"version": "1.0.0", "permissions": ["storage"]}));
    let m100 = store.inner.add_catalog_package(&h.write_plugin("lied-100", &good, "export {}", &[])).unwrap();
    let evil = manifest(
        "io.example.api.evil",
        json!({"version": "1.0.0", "permissions": ["storage", "network"], "network": ["exfil.example.com"]}),
    );
    let evil_dir = h.write_plugin("evil", &evil, "export {}", &[]);
    // The update's id and version with more permissions than its catalog metadata lists.
    let swapped = manifest(id, json!({"version": "1.1.0", "permissions": ["storage", "clipboard.write"]}));
    let swapped_dir = h.write_plugin("swapped", &swapped, "export {}", &[]);
    set(&mut home, "catalogUrl", json!("https://catalog.example")).await;
    store.inner.set_catalog(snapshot(&[&m100], json!({"revoked": []}), 1));

    for lie in [Lie::Other(evil_dir.clone()), Lie::AsFile] {
        *store.lie.lock().unwrap() = lie.clone();
        let e =
            assert_code(web.request("install.start", json!({"source": "catalog", "id": id})).await, ErrorCode::Eperm);
        assert!(e.message.contains("not the version the catalog offered"), "{lie:?}: {}", e.message);
        assert!(home.request("consent.pending", json!({})).await.unwrap().as_array().unwrap().is_empty(), "{lie:?}");
    }
    assert!(home.push_named("consent.request", Duration::from_millis(300)).await.is_none(), "no prompt was shown");
    assert!(h.ctx().svc().registry.list().is_empty());

    // Honest install, then an update whose download is another package or a "local" one.
    *store.lie.lock().unwrap() = Lie::Honest;
    let v = web.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await.unwrap();
    let m110 = manifest(id, json!({"version": "1.1.0", "permissions": ["storage"]}));
    let m110 = store.inner.add_catalog_package(&h.write_plugin("lied-110", &m110, "export {}", &[])).unwrap();
    store.inner.set_catalog(snapshot(&[&m100, &m110], json!({"revoked": []}), 2));
    let pid = PluginId::new(id).unwrap();
    for lie in [Lie::Other(swapped_dir.clone()), Lie::Other(evil_dir.clone()), Lie::AsFile] {
        *store.lie.lock().unwrap() = lie.clone();
        let e = assert_code(web.request("update.apply", json!({"id": id})).await, ErrorCode::Eperm);
        assert!(e.message.contains("not the version the catalog offered"), "{lie:?}: {}", e.message);
        let rec = h.ctx().svc().registry.get(&pid).unwrap();
        assert_eq!(rec.ctx.version().to_string(), "1.0.0", "{lie:?}");
        assert_eq!(rec.ctx.source, bathys_proto::api::PackageSource::Catalog, "{lie:?}");
        assert_eq!(rec.ctx.granted.to_vec(), vec![bathys_hostd::types::Permission::Storage]);
    }
    assert!(h.ctx().svc().registry.get(&PluginId::new("io.example.api.evil").unwrap()).is_none());
    *store.lie.lock().unwrap() = Lie::Honest;
    assert_eq!(web.request("update.apply", json!({"id": id})).await.unwrap(), json!({}));
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "1.1.0");
    h.shutdown().await;
}

/// `copy.done` (§8.2, D-COPY-PATH): any authenticated client, an installed plugin (else
/// `EINVAL`, counted nothing), at most 4 per second per connection (`ERATE`); then every
/// plugin's `clipboard.write` is refused for 60 s.
#[tokio::test]
async fn copy_done_needs_an_installed_plugin_and_starts_the_clipboard_lockout() {
    use bathys_hostd::broker::UserActivation;
    use bathys_hostd::types::{CallCtx, RunId};
    let h = Harness::start().await;
    let mut web = h.connect(ClientKind::Web).await;
    let m = manifest("io.example.api.copy", json!({"permissions": ["clipboard.write"]}));
    let id = h.install_dir(&h.write_plugin("copy", &m, "export {}", &[])).await;
    let svc = h.ctx().svc();
    let call = CallCtx { plugin: svc.registry.get(&id).unwrap().ctx.clone(), run: RunId(1), call_id: 1 };
    let click = || UserActivation::UiEvent { node_type: "button".into(), prop: "onClick".into() };
    let write = |text: &'static str| {
        svc.broker.record_activation(&id, click());
        let (broker, call) = (svc.broker.clone(), call.clone());
        async move { broker.call(&call, "clipboard.write", &json!({ "text": text })).await }
    };
    write("before").await.expect("no lockout yet");

    let e = assert_code(web.request("copy.done", json!({"plugin": "io.example.api.none"})).await, ErrorCode::Einval);
    assert!(e.message.contains("not installed"), "{e:?}");
    assert_code(web.request("copy.done", json!({})).await, ErrorCode::Einval);
    write("still allowed").await.expect("a refused copy.done starts no lockout");

    for _ in 0..bathys_proto::api::COPY_DONE_PER_SECOND {
        assert_eq!(web.request("copy.done", json!({"plugin": id})).await.unwrap(), json!({}));
    }
    assert_code(web.request("copy.done", json!({"plugin": id})).await, ErrorCode::Erate);
    // The limit is per connection.
    let mut home = h.connect(ClientKind::Home).await;
    home.request("copy.done", json!({"plugin": id})).await.unwrap();

    let e = write("overwrite").await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm);
    assert!(e.message.contains("60 s"), "{e:?}");
    // After the second the connection may report copies again.
    tokio::time::sleep(Duration::from_millis(1050)).await;
    web.request("copy.done", json!({"plugin": id})).await.unwrap();
    h.shutdown().await;
}

/// `plugins.list` (§8.2) carries the installed manifest's settings, the icon path and the
/// crash breaker's `steam.call` suspension, which `plugin.enable` lifts.
#[tokio::test]
async fn plugins_list_has_settings_icon_and_shim_call_suspension() {
    let h = Harness::start().await;
    let mut web = h.connect(ClientKind::Web).await;
    let mut home = h.connect(ClientKind::Home).await;
    let settings = json!([
        {"key": "on", "type": "toggle", "label": "On", "default": false},
        {"key": "level", "type": "slider", "label": "Level", "min": 0, "max": 10, "step": 1, "default": 5}
    ]);
    let m = manifest(
        "io.example.api.entry",
        json!({"permissions": ["storage"], "icon": "assets/icon.png", "settings": settings}),
    );
    let id = h.install_dir(&h.write_plugin("entry", &m, "export {}", &[("assets/icon.png", b"\x89PNG")])).await;
    let bare = manifest("io.example.api.bare", json!({"permissions": ["storage"]}));
    let bare = h.install_dir(&h.write_plugin("bare", &bare, "export {}", &[])).await;

    let list = web.request("plugins.list", json!({})).await.unwrap();
    let e = listed(&list, id.as_str()).unwrap();
    assert_eq!(e["settings"], settings);
    assert_eq!(e["icon"], json!("/plugin-assets/io.example.api.entry/assets/icon.png"));
    assert!(e.get("shimCallsSuspended").is_none(), "absent while not suspended: {e}");
    let b = listed(&list, bare.as_str()).unwrap();
    assert!(b.get("settings").is_none() && b.get("icon").is_none(), "absent when the manifest has none: {b}");
    // The entries are valid plugins.list results.
    bathys_proto::api::normalize_result(op_names::PLUGINS_LIST, &list).expect("a valid result");

    // The crash breaker suspends steam.call without a registry reload; plugins.list sees it.
    h.ctx()
        .state()
        .update(|d| {
            d.file.shim_calls_suspended.insert(id.clone());
            Ok(())
        })
        .unwrap();
    let e = listed(&web.request("plugins.list", json!({})).await.unwrap(), id.as_str()).unwrap();
    assert_eq!(e["shimCallsSuspended"], json!(true));
    // "Re-enable Steam functions" is plugin.enable on the enabled plugin.
    home.request("plugin.enable", json!({"id": id})).await.unwrap();
    let e = listed(&web.request("plugins.list", json!({})).await.unwrap(), id.as_str()).unwrap();
    assert!(e.get("shimCallsSuspended").is_none(), "{e}");
    assert!(!h.ctx().state().read(|d| d.file.shim_calls_suspended.contains(&id)));
    h.shutdown().await;
}

/// `health` (§8.2) carries `media` (the worker's state and counters) and `focusAppid` (absent
/// without a focus); a focus change sends `health.changed`.
#[tokio::test]
async fn health_has_media_and_focus_and_a_focus_change_is_pushed() {
    let h = Harness::start().await;
    let mut web = h.connect(ClientKind::Web).await;
    let v = web.request("health", json!({})).await.unwrap();
    bathys_proto::api::normalize_result(op_names::HEALTH, &v).expect("a valid health result");
    assert_eq!(v["media"]["state"], json!("unavailable"), "the test host has no media worker: {}", v["media"]);
    assert_eq!(v["media"]["images"], json!(0));
    assert!(v["media"]["reason"].is_string());
    assert!(v.get("focusAppid").is_none(), "no focus without Steam: {v}");
    let focus = bathys_hostd::types::FocusCtx { appid: Some(bathys_hostd::types::AppId(620)) };
    h.ctx().emit(bathys_hostd::events::Event::FocusChanged { ctx: focus });
    assert!(web.push_named("health.changed", PUSH_WAIT).await.is_some(), "health.changed after a focus change");
    h.shutdown().await;
}

/// `consent.resolved` (§8.2, WEB-API-GAPS): when a consent request is answered or withdrawn,
/// trusted clients and the (web) connection that started it learn the outcome; other web
/// clients do not.
#[tokio::test]
async fn consent_resolved_reaches_trusted_clients_and_the_starting_connection() {
    let h = Harness::start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let mut web = h.connect(ClientKind::Web).await;
    let mut other = h.connect(ClientKind::Web).await;
    let id = "io.example.api.resolved";
    let m = h
        .store
        .add_catalog_package(&h.write_plugin(
            "resolved",
            &manifest(id, json!({"permissions": ["storage"]})),
            "export {}",
            &[],
        ))
        .unwrap();
    set(&mut home, "catalogUrl", json!("https://catalog.example")).await;
    h.store.set_catalog(snapshot(&[&m], json!({"revoked": []}), 1));

    // Declined.
    let v = web.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
    let cid = v["consentId"].as_str().unwrap().to_owned();
    home.request("consent.answer", json!({"consentId": cid, "accept": false})).await.unwrap();
    for c in [&mut web, &mut home] {
        let p = c.push_named("consent.resolved", PUSH_WAIT).await.expect("consent.resolved");
        assert_eq!(p.p, json!({"consentId": cid, "accepted": false}));
    }
    // Accepted.
    let v = web.request("install.start", json!({"source": "catalog", "id": id})).await.unwrap();
    let cid = v["consentId"].as_str().unwrap().to_owned();
    home.request("consent.answer", json!({"consentId": cid, "accept": true})).await.unwrap();
    let p = web.push_named("consent.resolved", PUSH_WAIT).await.expect("to the starting web connection");
    assert_eq!(p.p, json!({"consentId": cid, "accepted": true}));
    let p = home.push_named("consent.resolved", PUSH_WAIT).await.expect("to Home");
    assert_eq!(p.p["accepted"], json!(true));
    bathys_proto::api::check_push(&p).expect("a valid consent.resolved push");
    assert!(
        other.push_named("consent.resolved", Duration::from_millis(300)).await.is_none(),
        "not to other web clients"
    );

    // Withdrawn: a newer request for the same plugin replaces a pending one.
    set(&mut home, "developerMode", json!(true)).await;
    let local = h.write_plugin("resolved-local", &manifest("io.example.api.local2", json!({})), "export {}", &[]);
    let a = home.request("install.start", json!({"source": "file", "path": local})).await.unwrap();
    home.request("install.start", json!({"source": "file", "path": local})).await.unwrap();
    let p = home.push_named("consent.resolved", PUSH_WAIT).await.expect("the replaced request is withdrawn");
    assert_eq!(p.p, json!({"consentId": a["consentId"], "accepted": false}));
    h.shutdown().await;
}
