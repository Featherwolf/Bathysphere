// SPDX-License-Identifier: MIT
use super::*;
use serde_json::json;

fn spec_5_3() -> &'static str {
    let spec = include_str!("../../../../../docs/spec/SPEC.md");
    &spec[spec.find("### 5.3 Broker methods").unwrap()..spec.find("### 5.4").unwrap()]
}

fn n(method: &str, p: Value) -> Result<Value, RpcError> {
    normalize_params(method, &p)
}

fn ok(method: &str, p: Value) {
    if let Err(e) = n(method, p.clone()) {
        panic!("{method} {p}: {e:?}");
    }
}

fn bad(method: &str, p: Value) {
    let r = n(method, p.clone());
    assert_eq!(r.map_err(|e| e.code), Err(ErrorCode::Einval), "{method} {p}");
}

fn res_ok(method: &str, v: Value) {
    if let Err(e) = normalize_result(method, &v) {
        panic!("{method} -> {v}: {e:?}");
    }
}

fn res_bad(method: &str, v: Value) {
    assert!(normalize_result(method, &v).is_err(), "{method} -> {v}");
}

#[test]
fn method_names_match_spec() {
    let block = spec_5_3().split("```").nth(1).unwrap();
    let mut names = Vec::new();
    for line in block.lines().filter(|l| !l.trim().is_empty()) {
        for entry in line.split(" ; ") {
            names.push(entry.split_whitespace().next().unwrap().to_owned());
        }
    }
    assert_eq!(METHOD_NAMES, names.as_slice());
    let caps: Vec<&str> = crate::caps::METHODS.iter().map(|m| m.name).collect();
    assert_eq!(METHOD_NAMES, caps.as_slice(), "caps table covers every method in the same order");
}

#[test]
fn params_are_objects_and_strict() {
    for m in METHOD_NAMES {
        for p in [json!([]), json!(null), json!(1), json!("x")] {
            assert!(n(m, p.clone()).is_err(), "{m} {p}");
        }
        assert!(n(m, json!({"__unknown": 1})).is_err(), "{m} unknown field");
    }
    bad("nope", json!({}));
    ok("plugin.info", json!({}));
}

#[test]
fn nulls_only_where_written() {
    ok("storage.set", json!({"key": "k", "value": null}));
    ok("storage.set", json!({"key": "k", "value": {"a": [null]}}));
    ok("steam.apps.launchOptions.set", json!({"appid": 570, "vars": {"XESS": null}}));
    bad("steam.apps.launchOptions.set", json!({"appid": 570, "vars": null}));
    bad("fs.read", json!({"path": "a.txt", "encoding": null}));
    bad("net.fetch", json!({"url": "https://api.example.com/", "headers": {"x-a": null}}));
    // A modal tree is the UI validator's: an indeterminate progress bar (`value: null`) passes
    // the envelope check; a null beside the tree does not.
    let busy = json!({"type": "panel", "children": [{"type": "progress", "value": null}]});
    ok("ui.modal.open", json!({"surface": "panel", "id": "main", "inst": 1, "tree": busy}));
    bad("ui.modal.open", json!({"surface": "panel", "id": null, "inst": 1, "tree": busy}));
    res_ok("steam.apps.current", json!(null));
    res_ok("steam.user.current", json!(null));
    res_ok("storage.get", json!(null));
    res_ok("secrets.get", json!(null));
    res_ok("steam.gamefiles.fileVersion", json!(null));
    res_bad("plugin.info", json!(null));
    res_ok(
        "system.info",
        json!({"vendor": "Valve", "product": "Jupiter", "board": "Jupiter", "os": {"id": "steamos", "name": "SteamOS", "version": "3.7"},
               "kernel": "6.11", "bootId": "0123456789abcdef0123456789abcdef", "battery": null, "steamos": true}),
    );
    res_bad(
        "system.info",
        json!({"vendor": null, "product": "Jupiter", "board": "Jupiter", "os": {"id": "steamos", "name": "SteamOS", "version": "3.7"},
               "kernel": "6.11", "bootId": "0123456789abcdef0123456789abcdef", "battery": null, "steamos": true}),
    );
}

#[test]
fn storage_and_files() {
    ok("storage.get", json!({"key": "a"}));
    bad("storage.get", json!({"key": ""}));
    bad("storage.get", json!({"key": "k".repeat(257)}));
    ok("secrets.set", json!({"key": "token", "value": "x"}));
    bad("secrets.set", json!({"key": "token", "value": 1}));
    ok("fs.read", json!({"path": "notes/a.txt", "encoding": "base64", "offset": 10, "length": 100}));
    bad("fs.read", json!({"path": "../a"}));
    bad("fs.read", json!({"path": "/etc/passwd"}));
    bad("fs.read", json!({"path": "a", "encoding": "latin1"}));
    bad("fs.read", json!({"path": "a", "offset": -1}));
    ok("fs.write", json!({"path": "a.txt", "data": "aGk=", "encoding": "base64", "append": true}));
    bad("fs.write", json!({"path": "a.txt", "data": "not base64!", "encoding": "base64"}));
    ok("fs.list", json!({}));
    ok("plugin.asset.read", json!({"path": "assets/strings.json"}));
    bad("plugin.asset.read", json!({"path": "../manifest.json"}));
    ok("fs.home.read", json!({"path": ".config/MangoHud/MangoHud.conf", "maxBytes": 1024}));
    // Whether `path` is a declared `homeRead` entry is hostd's check (`EPERM`).
    ok("fs.system.read", json!({"path": "/proc/cmdline", "maxBytes": 4096}));
    bad("fs.system.read", json!({"path": "proc/cmdline"}));
    bad("fs.system.read", json!({"path": "/proc/cmdline", "maxBytes": 512 * 1024 + 1}));
    ok("session.env.read", json!({"source": "session"}));
    ok("session.env.read", json!({"source": "steam"}));
    bad("session.env.read", json!({"source": "shell"}));
}

#[test]
fn network() {
    ok(
        "net.fetch",
        json!({"url": "https://api.example.com/x?y=1", "method": "POST", "headers": {"content-type": "application/json"}, "body": "{}"}),
    );
    ok("net.fetch", json!({"url": "https://api.example.com/f.zip", "saveTo": "downloads/f.zip"}));
    bad("net.fetch", json!({"url": "http://api.example.com/"}));
    bad("net.fetch", json!({"url": "https://127.0.0.1/"}));
    bad("net.fetch", json!({"url": "https://user@api.example.com/"}));
    bad("net.fetch", json!({"url": "https://api.example.com:8443/"}));
    bad("net.fetch", json!({"url": "https://api.example.com/", "method": "TRACE"}));
    bad("net.fetch", json!({"url": "https://api.example.com/", "timeoutMs": 30001}));
    bad("net.fetch", json!({"url": "https://api.example.com/", "saveTo": "../x"}));
    bad("net.fetch", json!({"url": "https://api.example.com/", "headers": {"bad header": "x"}}));
    assert!(header_dropped("Host") && header_dropped("proxy-authorization") && !header_dropped("accept"));
    let m = crate::Manifest::parse(
        &json!({"manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.0.0", "description": "Notes.",
                "api": "^1.1", "main": "main.js", "permissions": ["network"],
                "network": ["api.example.com", {"host": "pics.example.com", "reason": "Pictures", "when": "pics"}],
                "settings": [{"key": "pics", "type": "toggle", "label": "Pictures", "default": false}]})
        .to_string(),
    )
    .unwrap();
    let off = Map::new();
    let mut on = Map::new();
    on.insert("pics".into(), json!(true));
    assert_eq!(check_fetch_target(&m, &off, "https://API.example.com/x").unwrap(), "api.example.com");
    assert_eq!(check_fetch_target(&m, &off, "https://evil.example.com/").unwrap_err().code, ErrorCode::Eperm);
    assert_eq!(check_fetch_target(&m, &off, "https://sub.api.example.com/").unwrap_err().code, ErrorCode::Eperm);
    assert_eq!(check_fetch_target(&m, &off, "https://pics.example.com/a.png").unwrap_err().code, ErrorCode::Eperm);
    assert!(check_fetch_target(&m, &on, "https://pics.example.com/a.png").is_ok());
    assert_eq!(check_fetch_target(&m, &on, "ftp://pics.example.com/").unwrap_err().code, ErrorCode::Einval);
    // A toggle `settings` does not hold counts as its default: on when the default is true.
    let defaults_on = crate::Manifest::parse(&m_json_with_default(true)).unwrap();
    assert!(check_fetch_target(&defaults_on, &Map::new(), "https://pics.example.com/a.png").is_ok());
    let mut stored_off = Map::new();
    stored_off.insert("pics".into(), json!(false));
    assert_eq!(check_fetch_target(&defaults_on, &stored_off, "https://pics.example.com/a.png").unwrap_err().code, ErrorCode::Eperm);
}

fn m_json_with_default(default: bool) -> String {
    json!({"manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.0.0", "description": "Notes.",
           "api": "^1.1", "main": "main.js", "permissions": ["network"],
           "network": ["api.example.com", {"host": "pics.example.com", "reason": "Pictures", "when": "pics"}],
           "settings": [{"key": "pics", "type": "toggle", "label": "Pictures", "default": default}]})
    .to_string()
}

#[test]
fn steam_methods() {
    ok("steam.apps.details", json!({"appid": 570}));
    ok("steam.apps.details", json!({"appid": 4294967295u64}));
    bad("steam.apps.details", json!({"appid": 0}));
    bad("steam.apps.details", json!({"appid": 4294967296u64}));
    bad("steam.apps.details", json!({"appid": "570"}));
    ok("steam.apps.list", json!({"installedOnly": true}));
    ok("steam.apps.launchOptions.set", json!({"appid": 570, "vars": {"XESS": "1"}, "args": {"add": ["-novid"], "remove": ["-dx11"]}}));
    bad("steam.apps.launchOptions.set", json!({"appid": 570, "vars": {"BAD NAME": "1"}}));
    ok("steam.apps.launchOptions.set", json!({"appid": 570, "vars": {"force_vk_vendor": "-1"}}));
    bad("steam.apps.launchOptions.set", json!({"appid": 570, "vars": {"XESS": 1}}));
    ok("steam.gamefiles.find", json!({"appid": 570, "root": "install", "names": ["*.dll"], "depth": 3, "max": 100}));
    bad("steam.gamefiles.find", json!({"appid": 570, "root": "home", "names": ["*.dll"]}));
    bad("steam.gamefiles.find", json!({"appid": 570, "root": "install", "names": ["*.dll"], "depth": 11}));
    bad("steam.gamefiles.find", json!({"appid": 570, "root": "install", "names": ["*.dll"], "max": 20001}));
    bad("steam.gamefiles.find", json!({"appid": 570, "root": "install", "names": []}));
    ok(
        "steam.gamefiles.read",
        json!({"appid": 570, "root": "prefix", "path": "pfx/drive_c/windows/win.ini", "maxBytes": 4096, "fromEnd": true}),
    );
    bad("steam.gamefiles.read", json!({"appid": 570, "root": "install", "path": "../x"}));
    assert!(gamefiles_prefix_denied("drive_c/users/steamuser/x") && gamefiles_prefix_denied("System.reg"));
    assert!(gamefiles_prefix_denied("drive_c/Users") && !gamefiles_prefix_denied("drive_c/windows/win.ini"));
    assert!(glob_matches("*.dll", "d3d11.DLL") || glob_matches("*.dll", "d3d11.dll"));
    assert!(!glob_matches("*.dll", "d3d11.dll.bak"));
    ok("steam.artwork.set", json!({"appid": 570, "kind": "hero", "path": "assets/hero.png"}));
    bad("steam.artwork.set", json!({"appid": 570, "kind": "banner", "path": "assets/hero.png"}));
    ok("steam.call", json!({"method": "Apps.GetFriendAchievementsForApp", "args": ["570"]}));
    bad("steam.call", json!({"method": "Apps.Get.X"}));
    bad("steam.call", json!({"method": "Apps.GetX", "args": vec![json!(1); 17]}));
    ok("steam.store.get", json!({"store": "appStore", "path": "m_mapApps"}));
    bad("steam.store.get", json!({"store": "appStore", "path": "m_mapApps.__proto__"}));
    bad("steam.store.get", json!({"store": "app-store", "path": "x"}));
}

#[test]
fn system_methods() {
    ok("system.sensors.read", json!({"gpuClocks": true}));
    ok("system.tdp.set", json!({"watts": 15}));
    bad("system.tdp.set", json!({"watts": -1}));
    ok("system.cpuBoost.set", json!({"enabled": false}));
    bad("system.cpuBoost.set", json!({"enabled": "no"}));
    ok("system.chargeLimit.set", json!({"percent": 80}));
    bad("system.chargeLimit.set", json!({"percent": 101}));
    // Fan: `manual` is a read-back only (another writer's duty): reported, never offered or set.
    res_ok("system.fan.get", json!({"mode": "manual", "modes": ["auto", "quiet", "max"]}));
    res_ok("system.fan.get", json!({"mode": "max", "modes": ["auto", "quiet", "max"], "reverted": "sleep"}));
    // Found while verifying FAN-MANUAL-READ: the result type's own rules run on results too
    // (`manual` is only read, never offered; modes and reverts are from the lists).
    res_bad("system.fan.get", json!({"mode": "turbo", "modes": ["auto"]}));
    res_bad("system.fan.get", json!({"mode": "auto", "modes": ["auto", "manual"]}));
    res_bad("system.fan.get", json!({"mode": "auto", "modes": ["auto"], "reverted": "nope"}));
    assert_eq!(normalize_result("system.fan.get", &json!({"mode": "turbo", "modes": ["auto"]})).unwrap_err().code, ErrorCode::Einternal);
    res_bad("ui.modal.open", json!({"modalId": "x:3"}));
    let fan =
        |mode: &str, modes: &[&str]| Fan { mode: mode.into(), modes: modes.iter().map(|m| (*m).to_owned()).collect(), reverted: None };
    assert!(fan("manual", &["auto", "quiet", "max"]).validate().is_ok());
    assert!(fan("manual", &["auto", "manual"]).validate().is_err(), "never offered");
    assert!(fan("turbo", &["auto"]).validate().is_err());
    bad("system.fan.set", json!({"mode": "manual"}));
    ok("system.fan.set", json!({"mode": "quiet"}));
    assert!(FAN_READ_ONLY_MODES.iter().all(|m| !FAN_MODES.contains(m)));
    res_ok(
        "system.power.conflicts",
        json!([{"id": "power-profiles-daemon", "name": "power-profiles-daemon", "kind": "cpu", "unit": "power-profiles-daemon.service", "active": true, "how": "Stop it"}]),
    );
    res_bad("system.power.conflicts", json!([{"id": "x", "name": "x", "kind": "maybe", "active": true, "how": "x"}]));
    for id in POWER_CONFLICT_IDS {
        assert!(id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'), "{id}");
    }
    // The v1.1 ids are SPEC §5.3's list.
    let spec = include_str!("../../../../../docs/spec/SPEC.md").split_whitespace().collect::<Vec<_>>().join(" ");
    let start = spec.find("v1.1 ids:").unwrap();
    let text = &spec[start..start + spec[start..].find(", and `som-remote:").unwrap()];
    let ids: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
    assert_eq!(ids, POWER_CONFLICT_IDS);
    let id = crate::PluginId::new("io.github.alice.notes").unwrap();
    let a = boot_id_for("6a4f0ed2-28b9-4a3f-9dd4-1e0b3f1f9c11", &id);
    assert_eq!(a.len(), 32);
    assert!(crate::rules::is_lower_hex(&a, 32));
    assert_ne!(a, boot_id_for("6a4f0ed2-28b9-4a3f-9dd4-1e0b3f1f9c11", &crate::PluginId::new("io.github.bob.x").unwrap()));
    assert_eq!(a, boot_id_for("6a4f0ed2-28b9-4a3f-9dd4-1e0b3f1f9c11", &id), "stable per boot and plugin");
}

#[test]
fn ui_methods() {
    ok("ui.confirm", json!({"title": "Delete?", "body": "Gone for good.", "ok": "Delete", "destructive": true, "lines": ["a"]}));
    bad("ui.confirm", json!({"title": "", "body": "x", "ok": "OK"}));
    bad("ui.confirm", json!({"title": "t".repeat(81), "body": "x", "ok": "OK"}));
    bad("ui.confirm", json!({"title": "t", "body": "x".repeat(4097), "ok": "OK"}));
    bad("ui.confirm", json!({"title": "t", "body": "x", "ok": "OK", "lines": vec!["l"; 33]}));
    bad("ui.confirm", json!({"title": "t", "body": "x", "ok": "o".repeat(33)}));
    bad("ui.confirm", json!({"title": "t", "body": "x"}));
    ok("ui.details", json!({"title": "About", "body": "Text"}));
    let tree = json!({"type": "panel", "children": [{"type": "text", "text": "hi"}]});
    ok("ui.modal.open", json!({"surface": "panel", "id": "main", "inst": 1, "tree": tree}));
    bad("ui.modal.open", json!({"surface": "modal", "id": "m:1", "inst": 1, "tree": tree}));
    bad("ui.modal.open", json!({"surface": "panel", "id": "main", "tree": tree}));
    ok("ui.modal.close", json!({"modalId": "m:1"}));
    bad("ui.modal.close", json!({"modalId": "m:01"}));
    assert!(is_modal_id("m:0") && is_modal_id("m:42") && !is_modal_id("m:") && !is_modal_id("m:-1") && !is_modal_id("x:1"));
    ok("ui.openUrl", json!({"url": "https://example.com/a"}));
    for u in [
        "http://example.com/",
        "steam://openurl/https://x",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://u:p@example.com/",
        "https://example.com:444/",
        "https://192.168.0.1/",
    ] {
        bad("ui.openUrl", json!({"url": u}));
    }
    bad("ui.openUrl", json!({"url": format!("https://example.com/{}", "a".repeat(2048))}));
    assert!(!open_url_always_confirms("https://example.com/a"));
    assert!(open_url_always_confirms("https://example.com/a?q=1"));
    assert!(open_url_always_confirms("https://example.com/a#f"));
    assert!(open_url_always_confirms(&format!("https://example.com/{}", "a".repeat(200))));
    ok("ui.refresh", json!({"surface": "quickAccessTab", "id": "qam", "inst": 3}));
    bad("ui.refresh", json!({"surface": "modal", "id": "m:1", "inst": 3}));
    ok("events.subscribe", json!({"names": ["app.started", "battery.changed"]}));
    ok("events.subscribe", json!({"names": []}));
    bad("events.subscribe", json!({"names": ["steam.suspend"]}));
    ok("toasts.show", json!({"title": "Saved"}));
    bad("clipboard.write", json!({"text": "x".repeat(64 * 1024 + 1)}));
}

#[test]
fn phase_d_methods() {
    ok("ui.navigate", json!({"path": "/bathysphere/io.github.alice.notes/big"}));
    ok("ui.navigate", json!({"path": "anything"}));
    bad("ui.navigate", json!({}));
    ok("ui.navigate", json!({"back": true}));
    ok("ui.navigate", json!({"closeSideMenus": true}));
    for p in [
        json!({"back": false}),
        json!({"closeSideMenus": false}),
        json!({"path": "/x", "back": true}),
        json!({"back": true, "closeSideMenus": true}),
        json!({"back": null}),
    ] {
        bad("ui.navigate", p);
    }
    ok("backend.call", json!({"method": "get"}));
    ok("backend.call", json!({"method": "get", "args": [1, null, {"a": null}]}));
    ok("backend.call", json!({"method": "set", "kwargs": {"key": "x", "value": null}}));
    bad("backend.call", json!({"method": "set", "args": [], "kwargs": {}}));
    bad("backend.call", json!({"args": []}));
    bad("backend.call", json!({"method": "set", "kwargs": [1]}));
    bad("backend.call", json!({"method": null}));
    bad("backend.call", json!({"method": "get", "args": null}));
    bad("backend.call", json!({"method": "set", "kwargs": null}));
    let big = |n: usize| json!({"method": "save", "args": ["a".repeat(n)]});
    ok("backend.call", big(MAX_INLINE_PAYLOAD_BYTES - 64));
    assert_eq!(n("backend.call", big(MAX_INLINE_PAYLOAD_BYTES)).unwrap_err().code, ErrorCode::Equota);
    ok("actions.run", json!({"id": "ntp-on"}));
    bad("actions.run", json!({"id": "Ntp"}));
    bad("actions.run", json!({"id": "a".repeat(49)}));
    res_ok("backend.call", json!([1, null, {"a": null}]));
    res_ok("backend.call", json!(null));
    res_ok("actions.run", json!({"code": 0, "stdout": "x".repeat(64 * 1024), "stderr": "", "truncated": true}));
    res_bad("actions.run", json!({"code": 0, "stdout": "", "stderr": "x".repeat(64 * 1024 + 1), "truncated": true}));
    res_bad("actions.run", json!({"code": 0, "stdout": "", "stderr": ""}));
    res_ok("ui.navigate", json!({}));
}

#[test]
fn results() {
    res_ok(
        "plugin.info",
        json!({"id": "io.github.alice.notes", "version": "1.0.0", "dataDir": "(virtual)", "layers": {"l0": true, "l1": true, "l2": false, "l3": false}}),
    );
    res_bad(
        "plugin.info",
        json!({"id": "io.github.alice.notes", "version": "1.0.0", "dataDir": "/home/deck", "layers": {"l0": true, "l1": true, "l2": false, "l3": false}}),
    );
    res_ok("ui.confirm", json!(true));
    res_bad("ui.confirm", json!({}));
    res_ok("ui.modal.open", json!({"modalId": "m:3"}));
    res_ok("ui.openUrl", json!({"opened": false}));
    res_ok("storage.keys", json!(["a", "b"]));
    res_ok(
        "steam.apps.launchOptions.get",
        json!({"text": "PROTON_LOG=1 %command% -novid", "managed": {"vars": {"XESS": "1"}, "args": ["-novid"]}, "warnings": []}),
    );
    res_ok("fs.stat", json!({"dir": false, "size": 3, "modifiedMs": 1}));
    res_bad("fs.stat", json!({"dir": false, "size": -3, "modifiedMs": 1}));
    res_ok("systemd.user.units", json!([{"unit": "steam-launcher.service", "load": "loaded", "active": "active", "file": ""}]));
    res_ok("steam.call", json!({"anything": [1, null]}));
}

#[test]
fn library_covers_are_steams_image_server_only() {
    for ok in [
        "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1/library_600x900.jpg",
        "https://steamcdn-a.akamaihd.net/x.jpg",
    ] {
        assert!(is_steam_cover(ok), "{ok}");
    }
    for bad in [
        "http://shared.akamai.steamstatic.com/x.jpg",
        "https://evil.example/x.steamstatic.com/x.jpg",
        "https://x@evil.example/.steamstatic.com",
        "https://evil.example\\.steamstatic.com/x",
        "https://cdn.steamstatic.com:444/x",
        "https://steamstatic.com.evil.example/x",
        "https://cdn.steamstatic.com/a b",
        "https://cdn.steamstatic.com/\u{7}",
        "https://xn--stam-6qa.steamstatic.com.evil/x",
    ] {
        assert!(!is_steam_cover(bad), "{bad}");
    }
    assert!(!is_steam_cover(&format!("https://cdn.steamstatic.com/{}", "a".repeat(500))));
    let game = |name: &str| LibraryGame {
        appid: AppId(1),
        name: name.into(),
        installed: false,
        tags: vec![],
        review_pct: None,
        deck: 0,
        vr_only: false,
        shared: false,
        hidden: false,
        added: None,
        last_played: None,
        playtime_minutes: None,
        cover: None,
    };
    assert!(LibraryPage { games: vec![game("Portal 2")], ..Default::default() }.validate().is_ok());
    for name in ["a\u{202E}b", "a\u{200B}b", "a\u{2067}b"] {
        assert!(LibraryPage { games: vec![game(name)], ..Default::default() }.validate().is_err(), "{name:?}");
    }
}
