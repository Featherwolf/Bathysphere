// SPDX-License-Identifier: GPL-2.0-or-later
//! The real `bathys` binary against a fake hostd (§8.2 over a unix socket), a fake Steam root,
//! a pseudo-terminal for the interactive consent prompt, and the doctor on this machine.

mod support;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use bathys_steam::shortcuts::{ShortcutsFile, HOME_KEY};
use serde_json::{json, Value};
use support::fake_hostd::{FakeHostd, LOCAL, WEATHER};
use support::{fake_steam, fake_steam_at, Sandbox};

fn no_violations(h: &FakeHostd) {
    let v = h.st().violations.clone();
    assert!(v.is_empty(), "protocol violations: {v:#?}");
}

#[test]
fn usage_and_root() {
    let sb = Sandbox::new();
    let r = sb.run(&[]);
    assert_eq!(r.code, 2);
    assert!(r.out.contains("Usage: bathys"));
    assert_eq!(sb.run(&["--help"]).code, 0);
    for bad in [
        &["bogus"][..],
        &["plugins", "enable", "Not An Id"],
        &["status", "--purge"],
        &["--nope"],
        &["install"],
        &["settings", "set", "autoUpdate", "maybe"],
    ] {
        let r = sb.run(bad);
        assert_eq!(r.code, 2, "{bad:?}: {r:?}");
        assert!(r.err.starts_with("bathys: "), "{r:?}");
    }
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        let mut c = Command::new(env!("CARGO_BIN_EXE_bathys"));
        c.env_clear().env("HOME", sb.home()).env("BATHYS_HOME", sb.bh()).arg("status");
        let o = c.output().unwrap();
        assert_eq!(o.status.code(), Some(4), "root without --allow-root");
        assert!(String::from_utf8_lossy(&o.stderr).contains("never as root"));
    }
}

#[test]
fn hostd_not_running() {
    let sb = Sandbox::new();
    let r = sb.run(&["status"]);
    assert_eq!(r.code, 3, "{r:?}");
    assert!(r.err.contains("hostd is not running"), "{r:?}");
    // The unit is bathysphere-hostd.service (§2).
    assert!(r.err.contains("systemctl --user start bathysphere-hostd.service"), "{r:?}");
    assert!(sb.run(&["plugins"]).err.contains("start bathysphere-hostd.service"));
    let j = sb.run(&["--json", "status"]);
    assert_eq!(j.code, 3);
    let v = j.json();
    assert_eq!(v["error"]["exit"], 3);
    assert_eq!(v["error"]["running"], false);
    assert_eq!(sb.run(&["plugins"]).code, 3);
    assert_eq!(sb.run(&["install", WEATHER]).code, 3);
    let v = sb.run(&["version"]);
    assert_eq!(v.code, 0);
    assert!(v.out.contains("hostd not running"));
    // Safe mode still works: the marker file makes hostd's next start safe.
    let r = sb.run(&["safe-mode", "on"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(sb.bh().join("state/safe-mode").is_file());
    assert_eq!(sb.run(&["safe-mode", "off"]).code, 0);
    assert!(!sb.bh().join("state/safe-mode").exists());
}

#[test]
fn commands_against_fake_hostd() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());

    let r = sb.run(&["status"]);
    assert_eq!(r.code, 0, "{r:?}");
    for want in [
        "running (version 0.1.0-fake, API 1.1.0)",
        "trusted",
        "safe mode:   no",
        "L2 off (Turned off in Settings)",
        "1 installed, 1 enabled",
    ] {
        assert!(r.out.contains(want), "missing {want}: {}", r.out);
    }
    let v = sb.run(&["--json", "status"]).json();
    assert_eq!(v["running"], true);
    assert_eq!(v["plugins"], 1);

    let r = sb.run(&["health"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("layers:\n  l0:\n    state: ok") && r.out.contains("safeMode: no"), "{}", r.out);
    assert_eq!(sb.run(&["--json", "health"]).json()["kernel"]["landlockAbi"], 6);

    let r = sb.run(&["plugins"]);
    assert!(
        r.out.starts_with("ID ") && r.out.contains(LOCAL) && r.out.contains("Game Notes (Runs outside Steam)"),
        "{}",
        r.out
    );
    assert_eq!(sb.run(&["plugins", "disable", LOCAL]).code, 0);
    assert_eq!(h.st().plugins[0]["enabled"], false);
    assert_eq!(sb.run(&["plugin", "enable", LOCAL]).code, 0);
    assert_eq!(h.st().plugins[0]["enabled"], true);

    let r = sb.run(&["plugins", "logs", LOCAL, "--lines", "2"]);
    assert_eq!(r.code, 0);
    assert_eq!(h.st().last("plugin.logs").unwrap(), json!({"id": LOCAL, "lines": 2}));
    assert_eq!(r.out.lines().count(), 2, "{}", r.out);
    assert!(r.out.contains("warn  slow \\u{1b}[31mred") && !r.out.contains('\u{1b}'), "{}", r.out);
    assert!(r.out.contains("2026-11-28T10:00:01Z"), "{}", r.out);

    let r = sb.run(&["update", "check"]);
    assert!(r.out.contains(&format!("{LOCAL}  1.0.0 -> 1.2.0  (asks for new consent)")), "{}", r.out);

    let r = sb.run(&["store", "search", "weather"]);
    assert!(r.out.contains(WEATHER) && !r.out.contains("io.example.fps"), "{}", r.out);
    assert_eq!(h.st().last("store.search").unwrap(), json!({"q": "weather"}));
    let r = sb.run(&["store", "search", "per-game", "--category", "performance"]);
    assert!(r.out.contains("io.example.fps"), "{}", r.out);
    let r = sb.run(&["store", "list", "--refresh"]);
    assert!(
        r.out.contains(WEATHER)
            && r.out.contains("io.example.fps")
            && r.out.contains("Catalog fetched: 2026-11-28T10:00:00Z"),
        "{}",
        r.out
    );
    assert_eq!(h.st().last("store.catalog").unwrap(), json!({"refresh": true}));

    let r = sb.run(&["settings"]);
    assert!(
        r.out.contains("autoUpdate") && r.out.contains("developerMode    off") && !r.out.contains("installSeed"),
        "{}",
        r.out
    );
    assert_eq!(sb.run(&["settings", "set", "autoUpdate", "off"]).code, 0);
    assert_eq!(h.st().last("settings.set").unwrap(), json!({"key": "autoUpdate", "value": false}));
    assert_eq!(sb.run(&["settings", "get", "autoUpdate"]).out, "off\n");
    assert_eq!(sb.run(&["--json", "settings", "get", "autoUpdate"]).json(), json!({"autoUpdate": false}));
    assert_eq!(sb.run(&["settings", "set", "catalogUrl", "https://catalog.example.org/"]).code, 0);
    assert_eq!(sb.run(&["settings", "set", "catalogUrl", "none"]).code, 0);
    assert_eq!(h.st().last("settings.set").unwrap(), json!({"key": "catalogUrl", "value": null}));
    // hostd's refusal comes back as a failure with its code.
    let r = sb.run(&["--json", "settings", "set", "layers.l3", "on"]);
    assert_eq!(r.code, 1, "{r:?}");
    assert_eq!(r.json()["error"]["code"], "EINVAL");

    for (word, shown) in [("toggle", true), ("toggle", false), ("show", true), ("hide", false)] {
        assert_eq!(sb.run(&["overlay", word]).code, 0);
        assert_eq!(h.st().overlay_shown, shown, "{word}");
    }

    let r = sb.run(&["remote", "pair"]);
    assert!(r.out.contains("Pairing code: 042137") && r.out.contains(&["AB"; 32].join(":")), "{}", r.out);
    let r = sb.run(&["remote", "devices"]);
    assert!(r.out.contains("dev-1") && r.out.contains("Phone"), "{}", r.out);
    assert_eq!(sb.run(&["remote", "revoke", "dev-1"]).code, 0);
    assert_eq!(sb.run(&["remote", "revoke", "dev-1"]).code, 1, "second revoke: ENOENT");

    assert_eq!(sb.run(&["safe-mode", "on"]).code, 0);
    assert!(h.st().safe_mode);
    assert!(!sb.bh().join("state/safe-mode").exists(), "hostd writes the marker itself");

    let r = sb.run(&["plugins", "rollback", LOCAL]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("no new consent was needed"));

    let r = sb.run(&["plugins", "uninstall", LOCAL, "--purge"]);
    assert_eq!(r.code, 0);
    assert_eq!(h.st().last("plugin.uninstall").unwrap(), json!({"id": LOCAL, "purge": true}));
    assert_eq!(sb.run(&["plugins"]).out, "No plugins installed.\n");
    assert_eq!(sb.run(&["plugins", "enable", LOCAL]).code, 1);

    let v = sb.run(&["--json", "version"]).json();
    assert_eq!(v["hostd"], "0.1.0-fake");
    no_violations(&h);
}

#[test]
fn untrusted_connection_is_refused() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    h.st().trusted = false;
    let r = sb.run(&["plugins"]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(r.err.contains("does not trust"));
    let r = sb.run(&["status"]);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("NOT trusted"));
    no_violations(&h);
}

fn bpk(sb: &Sandbox) -> (std::path::PathBuf, String) {
    let p = sb.dir.path().join("notes-1.1.0.bpk");
    std::fs::write(&p, b"not really a tarball, the fake hostd only hashes it").unwrap();
    let sha = bathys_doctor::archive::sha256_hex(&std::fs::read(&p).unwrap());
    (p, sha)
}

#[test]
fn local_install_consent_without_a_terminal() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    let (pkg, sha) = bpk(&sb);
    let pkg = pkg.to_str().unwrap();

    // Developer mode off: hostd refuses; the CLI says how to turn it on.
    let r = sb.run(&["install", "--file", pkg]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(r.err.contains("EPERM") && r.err.contains("bathys settings set developerMode on"), "{r:?}");
    assert_eq!(sb.run(&["settings", "set", "developerMode", "on"]).code, 0);

    // No terminal, no --yes: the prompt is shown, then refused, and hostd gets the refusal.
    let r = sb.run(&["install", "--file", pkg]);
    assert_eq!(r.code, 4, "{r:?}");
    for want in [
        "== Install Game Notes 1.1.0 ==",
        &format!("From a file, not from the catalog. Fingerprint: {sha}  (#source.local)"),
        "Run in the background whenever Game Mode starts",
        "Start by itself when: the device wakes up",
        "Show admin steps you run yourself: Install the helper",
        "Show steps that download or run code: Install the helper",
    ] {
        assert!(r.out.contains(want), "missing {want:?}:\n{}", r.out);
    }
    assert!(r.err.contains("interactive terminal"), "{r:?}");
    assert_eq!(h.st().answers.last().unwrap()["accept"], false);

    // --yes without the list, with a wrong list, with an unknown permission: refused.
    assert_eq!(sb.run(&["install", "--file", pkg, "--yes"]).code, 4);
    let r = sb.run(&["install", "--file", pkg, "--yes", "--accept-permissions", "storage"]);
    assert_eq!(r.code, 4);
    assert!(r.err.contains("not in --accept-permissions: notifications"), "{r:?}");
    let r =
        sb.run(&["install", "--file", pkg, "--yes", "--accept-permissions", "storage,notifications,clipboard.write"]);
    assert_eq!(r.code, 4);
    assert!(r.err.contains("not requested: clipboard.write"), "{r:?}");
    assert_eq!(
        sb.run(&[
            "install",
            "--file",
            pkg,
            "--yes",
            "--accept-permissions",
            "storage,notifications",
            "--accept-sha256",
            &"0".repeat(64)
        ])
        .code,
        4
    );
    let answers = h.st().answers.clone();
    assert_eq!(answers.len(), 5);
    assert!(answers.iter().all(|a| a["accept"] == false));
    assert!(h.st().pending.is_empty(), "every consent was answered");

    // The exact set (any order) with the right checksum: allowed.
    let r = sb.run(&[
        "--json",
        "install",
        "--file",
        pkg,
        "--yes",
        "--accept-permissions",
        "notifications, storage",
        "--accept-sha256",
        &sha.to_uppercase(),
    ]);
    assert_eq!(r.code, 0, "{r:?}");
    let v = r.json();
    assert_eq!(v["accepted"], true);
    assert_eq!(v["consent"]["sha256"], sha.as_str());
    assert!(r.err.contains("From a file, not from the catalog"), "with --json the prompt goes to stderr");
    let last = h.st().answers.last().unwrap().clone();
    assert_eq!(last["accept"], true);
    assert!(last.get("keepData").is_none(), "same source: no data choice");
    assert_eq!(h.st().plugins[0]["version"], "1.1.0");
    let ip = h.st().last("install.start").unwrap();
    assert_eq!(ip["source"], "file");
    assert!(Path::new(ip["path"].as_str().unwrap()).is_absolute());
    assert_eq!(h.st().early_accepts, 0, "the unattended answer waited for hostd's input delay");
    no_violations(&h);
}

/// hostd refuses an `accept` within 1 s of the request (`EBUSY`). An unattended answer comes
/// right after the request, so the CLI waits until the delay has passed (CLI-YES-CONSENT-EBUSY).
#[test]
fn unattended_accept_waits_for_the_input_delay() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    let (pkg, sha) = bpk(&sb);
    h.st().settings.developer_mode = true;
    let t0 = Instant::now();
    let r = sb.run(&[
        "--yes",
        "install",
        "--file",
        pkg.to_str().unwrap(),
        "--accept-permissions",
        "storage,notifications",
        "--accept-sha256",
        &sha,
    ]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(t0.elapsed() >= support::fake_hostd::INPUT_DELAY);
    assert_eq!(h.st().early_accepts, 0);
    assert_eq!(h.st().answers.last().unwrap()["accept"], true);
    // update apply and rollback answer the same way.
    let r = sb.run(&["update", "check"]);
    assert_eq!(r.code, 0);
    let r = sb.run(&["update", "apply", LOCAL, "--yes", "--accept-permissions", "storage,clipboard.write"]);
    let d = digest_of(&r.out);
    let r = sb.run(&[
        "update",
        "apply",
        LOCAL,
        "--yes",
        "--accept-permissions",
        "storage,clipboard.write",
        "--accept-consent",
        &d,
    ]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(h.st().early_accepts, 0);
    no_violations(&h);
}

/// Every unattended answer needs a pin, also for a plugin that asks only for permissions.
#[test]
fn unattended_answer_without_a_pin_is_refused() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    let bare = json!({
        "manifestVersion": 1, "id": "io.example.bare", "name": "Bare", "version": "1.0.0",
        "description": "Only storage.", "authors": ["alice"], "license": "MIT",
        "source": "https://github.com/alice/bare", "api": "^1.1",
        "contributes": {"panels": [{"id": "main", "title": "Bare"}]}, "permissions": ["storage"]
    });
    bathys_proto::Manifest::from_value(&bare).unwrap();
    h.st().catalog_manifests.insert("io.example.bare".into(), bare);
    let r = sb.run(&["install", "io.example.bare", "--yes", "--accept-permissions", "storage"]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(r.err.contains("--accept-consent"), "{r:?}");
    assert_eq!(h.st().answers.last().unwrap()["accept"], false);
    let d = digest_of(&r.out);
    let r = sb.run(&["install", "io.example.bare", "--yes", "--accept-permissions", "storage", "--accept-consent", &d]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(h.st().answers.last().unwrap()["accept"], true);
    no_violations(&h);
}

/// `consent list`, `consent answer` and `consent decline` for a request another client started.
#[test]
fn consent_list_answer_and_decline() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    assert_eq!(sb.run(&["consent"]).out, "No consent request is waiting.\n");
    // A catalog install started elsewhere (the web UI): the request waits in hostd.
    let m = h.st().catalog_manifests[WEATHER].clone();
    let req = h.st().consent_for_test(&m);
    let cid = req["consentId"].as_str().unwrap().to_owned();
    let r = sb.run(&["consent", "list"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains(&cid) && r.out.contains("Weather 2.0.0 (catalog, install)"), "{}", r.out);
    let d = digest_of(&r.out.replace("  digest ", "\nConsent digest: "));
    let v = sb.run(&["--json", "consent", "list"]).json();
    assert_eq!(v[0]["consentId"], cid.as_str());
    assert_eq!(v[0]["digest"], d.as_str());
    // A command line without its pin leaves the request pending (it is not this command's).
    let r = sb.run(&["consent", "answer", &cid, "--yes", "--accept-permissions", "network,notifications"]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(r.err.contains("stays pending"), "{r:?}");
    assert!(h.st().pending.contains_key(&cid));
    assert!(h.st().answers.is_empty());
    // With the pin: allowed, after the input delay.
    let r = sb.run(&[
        "consent",
        "answer",
        &cid,
        "--yes",
        "--accept-permissions",
        "network,notifications",
        "--accept-consent",
        &d,
    ]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("Allowed. hostd is installing Weather 2.0.0"), "{}", r.out);
    assert!(h.st().pending.is_empty());
    assert_eq!(h.st().early_accepts, 0);
    assert_eq!(sb.run(&["consent", "answer", &cid, "--yes"]).code, 1, "no such request any more");
    // Decline.
    let req = h.st().consent_for_test(&m);
    let cid = req["consentId"].as_str().unwrap().to_owned();
    let r = sb.run(&["consent", "decline", &cid]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(h.st().answers.last().unwrap(), &json!({"consentId": cid, "accept": false}));
    assert_eq!(sb.run(&["consent", "answer", "not an id"]).code, 2);
    // On a terminal: the prompt; "Don't allow" declines it.
    let req = h.st().consent_for_test(&m);
    let cid = req["consentId"].as_str().unwrap().to_owned();
    let (code, out, _) = on_pty(&sb, &["consent", "answer", &cid], &[("Type \"allow\"", "\n")]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("Connect to these servers: api.example.com  (#network)"), "{out}");
    assert_eq!(h.st().answers.last().unwrap()["accept"], false);
    no_violations(&h);
}

/// `plugins settings`: all of them, one, and a change typed by the setting's definition.
#[test]
fn plugin_settings_get_and_set() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    h.st().plugins[0]["settings"] = json!([
        {"key": "sync", "type": "toggle", "label": "Sync notes", "default": false},
        {"key": "size", "type": "slider", "label": "Text size", "min": 8, "max": 32, "step": 1, "default": 14},
        {"key": "theme", "type": "select", "label": "Theme", "default": "dark",
         "options": [{"value": "dark", "label": "Dark"}, {"value": "light", "label": "Light"}]}
    ]);
    let r = sb.run(&["plugins", "settings", LOCAL]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("sync   off    toggle  Sync notes") && r.out.contains("size   14"), "{}", r.out);
    assert_eq!(sb.run(&["plugins", "settings", LOCAL, "theme"]).out, "dark\n");
    assert_eq!(sb.run(&["plugins", "settings", LOCAL, "sync", "on"]).code, 0);
    assert_eq!(h.st().last("plugin.settings.set").unwrap(), json!({"id": LOCAL, "key": "sync", "value": true}));
    assert_eq!(sb.run(&["plugins", "settings", LOCAL, "size", "20"]).code, 0);
    assert_eq!(h.st().last("plugin.settings.set").unwrap()["value"], 20);
    assert_eq!(sb.run(&["--json", "plugins", "settings", LOCAL]).json()["size"], 20);
    for bad in [["size", "99"], ["size", "big"], ["theme", "pink"], ["sync", "maybe"], ["nope", "1"]] {
        let r = sb.run(&["plugins", "settings", LOCAL, bad[0], bad[1]]);
        assert_eq!(r.code, 2, "{bad:?}: {r:?}");
    }
    assert_eq!(sb.run(&["plugins", "settings", LOCAL, "nope"]).code, 2);
    assert_eq!(sb.run(&["plugins", "settings", "io.example.missing"]).code, 1);
    no_violations(&h);
}

/// `steam restart`: hostd's refusal (`EBUSY`, naming the condition) is exit 4.
#[test]
fn steam_restart_follows_hostd() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    let r = sb.run(&["steam", "restart"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(h.st().restarts, 1);
    h.st().restart_refusal =
        Some((bathys_proto::ErrorCode::Ebusy, "Celeste is running; confirm the restart in Bathysphere Home".into()));
    let r = sb.run(&["--json", "steam", "restart"]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(r.err.contains("Steam was not restarted: Celeste is running"), "{r:?}");
    assert_eq!(r.json()["error"]["code"], "EBUSY");
    h.st().restart_refusal = Some((bathys_proto::ErrorCode::Enotsup, "switch to Desktop Mode and back".into()));
    assert_eq!(sb.run(&["steam", "restart"]).code, 1);
    h.st().restart_refusal = None;
    assert_eq!(sb.run(&["steam", "restart", "--yes"]).code, 0, "--yes is a global flag");
    assert_eq!(sb.run(&["steam", "restart", "--purge"]).code, 2);
    assert_eq!(h.st().restarts, 2);
    no_violations(&h);
}

/// `l3 add`: developer mode only, the envelope checked, an atomic copy to data/l3/<id>.json.
#[test]
fn l3_add_copies_a_developer_pack() {
    let sb = Sandbox::new();
    let pack = sb.dir.path().join("my pack.json");
    let body = json!({"schema": "bathysphere.l3-anchors/1", "id": "steamui-webpack", "version": 7,
                      "appliesTo": {"bundler": "webpack", "minClstamp": "1700000000"}, "lookups": {}});
    std::fs::write(&pack, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
    let target = sb.bh().join("data/l3/steamui-webpack.json");
    // hostd not running, no state.json: developer mode is off.
    let r = sb.run(&["l3", "add", pack.to_str().unwrap()]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(r.err.contains("developer mode"), "{r:?}");
    // hostd not running, state.json says on.
    std::fs::create_dir_all(sb.bh().join("state")).unwrap();
    std::fs::write(sb.bh().join("state/state.json"), r#"{"settings": {"developerMode": true}}"#).unwrap();
    let r = sb.run(&["--json", "l3", "add", pack.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.json()["id"], "steamui-webpack");
    assert_eq!(std::fs::read(&target).unwrap(), std::fs::read(&pack).unwrap());
    let left: Vec<_> = std::fs::read_dir(target.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "no temporary file is left: {left:?}");
    // While hostd runs, its setting decides.
    let h = FakeHostd::start(&sb.bh());
    let r = sb.run(&["l3", "add", pack.to_str().unwrap()]);
    assert_eq!(r.code, 4, "{r:?}");
    h.st().settings.developer_mode = true;
    let r = sb.run(&["l3", "add", pack.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("steamui-webpack@7 (webpack)"), "{}", r.out);
    // A file that is not a pack hostd loads.
    std::fs::write(&pack, br#"{"schema": "bathysphere.datapack/1"}"#).unwrap();
    let r = sb.run(&["l3", "add", pack.to_str().unwrap()]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(r.err.contains("schema"), "{r:?}");
    assert_eq!(sb.run(&["l3", "add"]).code, 2);
    assert_eq!(sb.run(&["l3", "add", "/nonexistent.json"]).code, 2);
    no_violations(&h);
}

/// The consent digest a prompt printed.
fn digest_of(out: &str) -> String {
    let d = out
        .lines()
        .find_map(|l| l.strip_prefix("Consent digest: "))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or_else(|| panic!("no consent digest in\n{out}"));
    assert_eq!(d.len(), 64, "{d}");
    d.to_owned()
}

#[test]
fn catalog_install_replacing_a_local_package_asks_about_data() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    // A catalog plugin with the id of the installed local one.
    let m = support::fake_hostd::manifest(LOCAL, "3.0.0", &["storage"]);
    h.st().catalog_manifests.insert(LOCAL.into(), m);
    let args = ["install", LOCAL, "--version", "3.0.0", "--yes", "--accept-permissions", "storage", "--keep-data"];
    // The permission list alone does not pin the request (the background, events and
    // instructions it asks for): the digest is mandatory.
    let r = sb.run(&args);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(r.err.contains("pin of the whole request") && r.err.contains("--accept-consent"), "{r:?}");
    assert!(!r.err.contains("--accept-sha256"), "a catalog request has no package checksum: {r:?}");
    assert_eq!(h.st().answers.last().unwrap()["accept"], false, "the refusal reached hostd");
    // A script pins the request it reviewed: the next request (new consent id) has the same digest.
    let d = digest_of(&r.out);
    let r = sb.run(&[&args[..], &["--accept-consent", &d]].concat());
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(digest_of(&r.out), d);
    assert!(r.out.contains("Replaces the copy you installed from a file"), "{}", r.out);
    assert_eq!(h.st().last("install.start").unwrap(), json!({"source": "catalog", "id": LOCAL, "version": "3.0.0"}));
    assert_eq!(h.st().answers.last().unwrap()["keepData"], true);
    let r = sb.run(&["install", WEATHER, "--yes", "--accept-permissions", "network,notifications"]);
    assert_eq!(r.code, 4, "servers are not pinned by a permission list: {r:?}");
    assert!(r.err.contains(&format!("--accept-consent {}", digest_of(&r.out))), "{r:?}");
    for want in [
        "Connect to these servers: api.example.com  (#network)",
        "Connect only while \"Sync\" is on: sync.example.com  (#network.when)",
        "Connect to these servers and show their pictures: img.example.com  (#media)",
        "Show pictures and videos from @steam-media: ",
    ] {
        assert!(r.out.contains(want), "missing {want:?}:\n{}", r.out);
    }
    // A digest made for another request is refused.
    let r2 =
        sb.run(&["install", WEATHER, "--yes", "--accept-permissions", "network,notifications", "--accept-consent", &d]);
    assert_eq!(r2.code, 4);
    assert!(r2.err.contains("differs"), "{r2:?}");
    let w = digest_of(&r.out);
    let r =
        sb.run(&["install", WEATHER, "--yes", "--accept-permissions", "network,notifications", "--accept-consent", &w]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(h.st().answers.last().unwrap().get("keepData").is_none());
    assert_eq!(sb.run(&["install", "io.example.missing", "--yes", "--accept-permissions", "none"]).code, 1);
    assert_eq!(h.st().early_accepts, 0);
    no_violations(&h);
}

#[test]
fn update_apply_shows_what_changed() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    let r = sb.run(&["update", "apply", LOCAL]);
    assert_eq!(r.code, 4);
    assert!(
        r.out.contains("== Update Game Notes from 1.0.0 to 1.2.0 ==")
            && r.out.contains("New permissions in this version: clipboard.write"),
        "{}",
        r.out
    );
    let r = sb.run(&["update", "apply", LOCAL, "--yes", "--accept-permissions", "storage,clipboard.write"]);
    assert_eq!(r.code, 4, "the update also asks for the background, events and instructions: {r:?}");
    let d = digest_of(&r.out);
    let r = sb.run(&[
        "update",
        "apply",
        LOCAL,
        "--yes",
        "--accept-permissions",
        "storage,clipboard.write",
        "--accept-consent",
        &d,
    ]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("Allowed. hostd is updating Game Notes 1.2.0"), "{}", r.out);
    assert_eq!(h.st().plugins[0]["version"], "1.2.0");
    no_violations(&h);
}

#[test]
fn hostile_strings_never_reach_the_terminal_raw() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    h.st().tamper = vec![
        ("/plugin/name".into(), json!("Evil\u{1b}]0;pwned\u{7}\u{1b}[2J\u{9b}31m\u{202e}Name")),
        ("/plugin/description".into(), json!("line1\nline2\r\u{200b}caf\u{e9}")),
        ("/plugin/authors".into(), json!(["\u{1b}[1mBold"])),
        ("/lines/3/values/hosts/0".into(), json!("\u{1b}[8mhidden")),
    ];
    let r = sb.run(&["install", WEATHER]);
    assert_eq!(r.code, 4);
    for raw in [&r.raw[..], r.err.as_bytes()] {
        assert!(raw.is_ascii(), "non-ASCII byte reached the terminal");
        assert!(
            !raw.contains(&0x1b) && !raw.contains(&0x07) && !raw.contains(&b'\r'),
            "control byte reached the terminal"
        );
    }
    for want in [
        "Evil\\u{1b}]0;pwned\\u{7}\\u{1b}[2J\\u{9b}31m\\u{202e}Name",
        "line1\\u{a}line2\\u{d}\\u{200b}caf\\u{e9}",
        "\\u{1b}[1mBold",
        "\\u{1b}[8mhidden",
    ] {
        assert!(r.out.contains(want), "missing {want:?}:\n{}", r.out);
    }
    h.st().tamper = vec![("/plugin/name".into(), json!("Evil\u{1b}\u{9b}\u{202e}"))];
    let r = sb.run(&["--json", "install", WEATHER]);
    assert!(r.raw.is_ascii() && !r.raw.contains(&0x1b));
    assert_eq!(
        r.json()["error"]["consent"]["plugin"]["name"],
        "Evil\u{1b}\u{9b}\u{202e}",
        "JSON keeps the value, escaped"
    );
    assert!(r.out.contains("\\u001b") && r.out.contains("\\u009b") && r.out.contains("\\u202e"));
}

#[test]
fn l2_needs_the_debug_port_notice() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    h.st().origin_check = Some(false);
    let r = sb.run(&["settings", "set", "layers.l2", "on"]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(
        r.out.contains("Steam's debug port")
            && r.out.contains("WARNING: web pages you open could control Steam while this is on."),
        "{}",
        r.out
    );
    assert!(h.st().last("settings.set").is_none(), "nothing was changed");
    let r = sb.run(&["settings", "set", "layers.l2", "on", "--yes"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(h.st().settings.layers.l2);
    // Already on: no notice.
    let r = sb.run(&["settings", "set", "layers.l2", "on"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(!r.out.contains("debug port"));
    no_violations(&h);
}

/// Drive `bathys` on a pseudo-terminal with a Python script (`pty.fork`): `script` is a list of
/// (wait for this text after the previous match, then send this) steps. Returns (exit code,
/// transcript, seconds).
fn on_pty(sb: &Sandbox, args: &[&str], script: &[(&str, &str)]) -> (i32, String, f64) {
    let py = r#"
import json, os, pty, select, sys, time
args, steps = json.loads(sys.argv[1]), json.loads(sys.argv[2])
pid, fd = pty.fork()
if pid == 0:
    os.execv(args[0], args)
buf, pos = b"", 0
def read_until(text, timeout=60):
    global buf, pos
    end = time.time() + timeout
    while buf.find(text.encode(), pos) < 0:
        r, _, _ = select.select([fd], [], [], max(0, end - time.time()))
        if not r:
            raise SystemExit("timeout waiting for %r; got %r" % (text, buf))
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            raise SystemExit("eof waiting for %r; got %r" % (text, buf))
        if not chunk:
            raise SystemExit("eof waiting for %r" % text)
        buf += chunk
    pos = buf.find(text.encode(), pos) + len(text)
t0 = time.time()
for want, send in steps:
    read_until(want)
    os.write(fd, send.encode())
while True:
    try:
        chunk = os.read(fd, 4096)
    except OSError:
        break
    if not chunk:
        break
    buf += chunk
_, status = os.waitpid(pid, 0)
sys.stdout.write(json.dumps({"code": os.waitstatus_to_exitcode(status), "out": buf.decode("utf-8", "replace"), "secs": time.time() - t0}))
"#;
    let c = sb.cmd(args);
    let mut argv = vec![c.get_program().to_string_lossy().into_owned()];
    argv.extend(c.get_args().map(|a| a.to_string_lossy().into_owned()));
    let mut p = Command::new("python3");
    p.arg("-I")
        .arg("-c")
        .arg(py)
        .arg(serde_json::to_string(&argv).unwrap())
        .arg(serde_json::to_string(script).unwrap());
    p.env_clear();
    for (k, v) in c.get_envs() {
        if let Some(v) = v {
            p.env(k, v);
        }
    }
    let o = p.stdin(Stdio::null()).output().unwrap();
    assert!(
        o.status.success(),
        "pty driver: {}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    (v["code"].as_i64().unwrap() as i32, v["out"].as_str().unwrap().to_owned(), v["secs"].as_f64().unwrap())
}

#[test]
fn interactive_consent_on_a_terminal() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    // `allow` typed the moment the prompt appears is thrown away; Enter then means "Don't allow".
    let t0 = Instant::now();
    let (code, out, _) = on_pty(
        &sb,
        &["install", WEATHER],
        &[("Input is ignored for one second.", "allow\n"), ("Type \"allow\"", "\n")],
    );
    assert_eq!(code, 4, "{out}");
    assert!(t0.elapsed() >= Duration::from_secs(1));
    assert!(out.contains("not allowed: you chose \"Don't allow\""), "{out}");
    assert_eq!(h.st().answers.last().unwrap()["accept"], false);
    // Anything but `allow` refuses.
    let (code, _, _) = on_pty(&sb, &["install", WEATHER], &[("Type \"allow\"", "yes\n")]);
    assert_eq!(code, 4);
    // Typed after the delay: allowed.
    let (code, out, secs) = on_pty(&sb, &["install", WEATHER], &[("Type \"allow\"", "allow\n")]);
    assert_eq!(code, 0, "{out}");
    assert!(secs >= 1.0, "input delay: {secs}");
    assert!(out.contains("Allowed. hostd is installing Weather 2.0.0"), "{out}");
    let last = h.st().answers.last().unwrap().clone();
    assert_eq!(last, json!({"consentId": last["consentId"], "accept": true}));
    // A source swap asks about the data; the default is to start empty.
    let (pkg, _) = bpk(&sb);
    h.st().settings.developer_mode = true;
    h.st().file_manifest = support::fake_hostd::manifest(WEATHER, "2.1.0", &["network", "notifications"]);
    let (code, out, _) = on_pty(
        &sb,
        &["install", "--file", pkg.to_str().unwrap()],
        &[("Type \"allow\"", "allow\n"), ("Keep this plugin's data, approvals and hardware rules?", "\n")],
    );
    assert_eq!(code, 0, "{out}");
    assert_eq!(h.st().answers.last().unwrap()["keepData"], false);
    // Same source now (file → file): no data question, so nothing to keep.
    let (code, out, _) = on_pty(&sb, &["install", "--file", pkg.to_str().unwrap()], &[("Type \"allow\"", "allow\n")]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("Keep this plugin's data"), "{out}");
    assert!(h.st().answers.last().unwrap().get("keepData").is_none());
    // Back to a catalog install, then a local one again, keeping the data this time.
    for p in h.st().plugins.iter_mut().filter(|p| p["id"] == WEATHER) {
        p["source"] = "catalog".into();
    }
    let (code, _, _) = on_pty(
        &sb,
        &["install", "--file", pkg.to_str().unwrap()],
        &[("Type \"allow\"", "allow\n"), ("Keep this plugin's data, approvals and hardware rules?", "keep\n")],
    );
    assert_eq!(code, 0);
    assert_eq!(h.st().answers.last().unwrap()["keepData"], true);
    // L2 notice on a terminal.
    let (code, out, _) = on_pty(&sb, &["settings", "set", "layers.l2", "on"], &[("to turn L2 on", "\n")]);
    assert_eq!(code, 4, "{out}");
    let (code, _, _) = on_pty(&sb, &["settings", "set", "layers.l2", "on"], &[("to turn L2 on", "on\n")]);
    assert_eq!(code, 0);
    assert!(h.st().settings.layers.l2);
    no_violations(&h);
}

/// The doctor's prompts on a terminal: "Start? [y/N]", `--steps` (each guided step asks for a
/// number and a note) and "Write it? [y/N]" for `--report`.
#[test]
fn doctor_prompts_on_a_terminal() {
    let sb = Sandbox::new();
    let (code, out, _) = on_pty(&sb, &["doctor", "--profile", "v0"], &[("Start? [y/N] ", "\n")]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("not started"), "{out}");
    // How many guided steps this machine has (they depend on it).
    let v = sb.run(&["--json", "doctor", "--yes", "--profile", "v0"]).json();
    let steps = v["guidedSteps"].as_array().unwrap().len();
    let mut script = vec![("Start? [y/N] ", "y\n")];
    for i in 0..steps {
        if i == 0 {
            script.push(("Answer (number, Enter skips): ", "1\n"));
            script.push(("Note (optional, no names or addresses): ", "checked by the test\n"));
        } else {
            script.push(("Answer (number, Enter skips): ", "\n"));
        }
    }
    script.push(("Write it? [y/N] ", "n\n"));
    let (code, out, _) = on_pty(&sb, &["doctor", "--profile", "v0", "--steps", "--report"], &script);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("{steps} guided steps. Press Enter to skip one.")), "{out}");
    if steps > 0 {
        assert!(out.contains(&format!("[1/{steps}]")), "{out}");
    }
    assert!(out.contains("== Summary ==") && out.contains("No report written."), "{out}");
    assert!(!sb.bh().join("reports").exists() || std::fs::read_dir(sb.bh().join("reports")).unwrap().count() == 0);
    // "y" writes the report.
    let (code, out, _) = on_pty(
        &sb,
        &["doctor", "--profile", "v0", "--report"],
        &[("Start? [y/N] ", "y\n"), ("Write it? [y/N] ", "y\n")],
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Report written: "), "{out}");
    assert_eq!(std::fs::read_dir(sb.bh().join("reports")).unwrap().count(), 1);
}

/// Every file and folder under `dir` (relative path → content, `None` for a folder).
fn tree(dir: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    let mut out = std::collections::BTreeMap::new();
    fn walk(base: &Path, d: &Path, out: &mut std::collections::BTreeMap<String, Option<Vec<u8>>>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            if e.file_type().unwrap().is_dir() {
                out.insert(rel, None);
                walk(base, &p, out);
            } else {
                out.insert(rel, Some(std::fs::read(&p).unwrap()));
            }
        }
    }
    walk(dir, dir, &mut out);
    out
}

/// What installer/uninstall.sh does with the manifest's path entries (README "The install
/// manifest"): files go (a `removeIf` rule must hold: `empty-steam-shortcuts` only while the file
/// holds no shortcuts, `unchanged` only while its SHA-256 is the recorded one; any other rule
/// keeps the file), then folders with rmdir, deepest first.
fn uninstall_by_manifest(manifest: &Path) {
    let entries = bathys_doctor::install_manifest::read(manifest).unwrap_or_default();
    let mut dirs = Vec::new();
    for e in &entries {
        let Some(p) = e.path() else { continue };
        let p = Path::new(p);
        if e.0.get("dir").is_some() {
            dirs.push(p.to_owned());
            continue;
        }
        let Ok(bytes) = std::fs::read(p) else { continue };
        let go = match e.remove_if() {
            None => true,
            Some("empty-steam-shortcuts") => bytes == b"\x00shortcuts\x00\x08\x08",
            Some("unchanged") => e.sha256() == Some(bathys_doctor::archive::sha256_hex(&bytes).as_str()),
            Some(_) => false,
        };
        if go {
            std::fs::remove_file(p).unwrap();
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.as_os_str().len()));
    for d in dirs {
        let _ = std::fs::remove_dir(d);
    }
}

#[test]
fn home_shortcut_add_and_remove() {
    let sb = Sandbox::new();
    let root = fake_steam(&sb.home(), 52079950);
    let vdf = root.join("userdata/52079950/config/shortcuts.vdf");
    let manifest_file = sb.bh().join("state/install-manifest.json");
    let state_file = sb.bh().join("state/state.json");
    let steam_before = tree(&root);

    // Not installed yet.
    let r = sb.run(&["home", "add"]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(r.err.contains("bathys-overlay is not installed"), "{r:?}");
    let overlay = sb.bh().join("prefix/bin/bathys-overlay");
    std::fs::write(&overlay, b"#!/bin/sh\n").unwrap();
    std::fs::create_dir_all(state_file.parent().unwrap()).unwrap();
    // hostd's other state.json keys (HOSTD-STATEFILE-EXT) are kept.
    let state = json!({"enabled": ["com.example.notes"], "settings": {"autoUpdate": true},
        "pluginSettings": {"com.example.notes": {"sync": true}},
        "hardwareConfirms": {"com.example.notes": {"version": "1.0.0", "knobs": ["fan"]}},
        "suspended": ["com.example.crashy"], "shimCallsSuspended": ["com.example.notes"]});
    std::fs::write(&state_file, serde_json::to_vec(&state).unwrap()).unwrap();

    // Steam running: refused, nothing written.
    sb.steam_running(true);
    let r = sb.run(&["home", "add"]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(r.err.contains("Steam is running") && r.err.contains("never restarts Steam"), "{r:?}");
    assert!(!vdf.exists());
    assert!(!manifest_file.exists(), "nothing recorded either");
    assert_eq!(sb.run(&["home", "remove"]).code, 4);
    sb.steam_running(false);

    let r = sb.run(&["--json", "home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    let v = r.json();
    let f = ShortcutsFile::load(&vdf).unwrap();
    let s = f.find_owned(HOME_KEY).expect("our shortcut");
    assert_eq!(s.app_name, "Bathysphere");
    assert!(s.exe.contains("bathys-overlay"), "{}", s.exe);
    assert!(
        s.launch_options.contains("--mode home") && s.launch_options.contains("--bathys-shortcut=home"),
        "{}",
        s.launch_options
    );
    // The new shortcuts.vdf was recorded with its rule (HOME-MANIFEST-RECORD), and the appid.
    let vdf_entry = json!({"file": vdf.to_str().unwrap(), "removeIf": "empty-steam-shortcuts"});
    assert_eq!(v["recorded"], json!([vdf_entry]));
    let entries: Vec<Value> =
        bathys_doctor::install_manifest::read(&manifest_file).unwrap().into_iter().map(|e| e.0).collect();
    assert_eq!(entries, [vdf_entry.clone(), json!({"shortcut": s.appid})]);
    let st: Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(st["homeAppid"], s.appid);
    let mut want = state.clone();
    want["homeAppid"] = s.appid.into();
    assert_eq!(st, want, "other state is kept");
    check_state(&st);

    // Again: idempotent, nothing recorded twice.
    let r = sb.run(&["--json", "home", "add"]);
    assert_eq!(r.code, 0);
    let v = r.json();
    assert_eq!((v["created"].clone(), v["changed"].clone()), (json!(false), json!(false)));
    assert_eq!(bathys_doctor::install_manifest::read(&manifest_file).unwrap().len(), 2);

    // Remove: shortcuts.vdf is backed up first, and the backup is recorded with its checksum.
    let with_ours = std::fs::read(&vdf).unwrap();
    let r = sb.run(&["--json", "home", "remove"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(ShortcutsFile::load(&vdf).unwrap().find_owned(HOME_KEY).is_none());
    let backup = bathys_steam::shortcuts::backup_path(&vdf);
    assert_eq!(std::fs::read(&backup).unwrap(), with_ours);
    let backup_entry = json!({"file": backup.to_str().unwrap(), "removeIf": "unchanged",
                              "sha256": bathys_doctor::archive::sha256_hex(&with_ours)});
    assert_eq!(r.json()["recorded"], json!([backup_entry]));
    let entries: Vec<Value> =
        bathys_doctor::install_manifest::read(&manifest_file).unwrap().into_iter().map(|e| e.0).collect();
    assert_eq!(entries, [vdf_entry, backup_entry], "the shortcut entry is gone");
    let st: Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(st, state);
    check_state(&st);
    assert_eq!(sb.run(&["home", "remove"]).out, "There is no Bathysphere Home shortcut in your Steam library.\n");
    // What uninstall does with these entries leaves the Steam folder as it was.
    uninstall_by_manifest(&manifest_file);
    assert_eq!(tree(&root), steam_before, "uninstall leaves the Steam folder as it was");

    // While hostd runs, state.json is hostd's: the CLI leaves it alone.
    std::fs::remove_file(&manifest_file).unwrap();
    let h = FakeHostd::start(&sb.bh());
    let before = std::fs::read(&state_file).unwrap();
    let r = sb.run(&["home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("hostd is running"), "{}", r.out);
    assert_eq!(std::fs::read(&state_file).unwrap(), before);
    assert_eq!(bathys_doctor::install_manifest::read(&manifest_file).unwrap().len(), 2);
    drop(h);

    // Two accounts and no login record: the CLI asks which one.
    let sb2 = Sandbox::new();
    let root2 = fake_steam(&sb2.home(), 1001);
    std::fs::remove_file(root2.join("config/loginusers.vdf")).unwrap();
    std::fs::create_dir_all(root2.join("userdata/1002/config")).unwrap();
    std::fs::write(sb2.bh().join("prefix/bin/bathys-overlay"), b"").unwrap();
    let r = sb2.run(&["home", "add"]);
    assert_eq!(r.code, 2, "{r:?}");
    assert!(r.err.contains("--account"));
    assert_eq!(sb2.run(&["home", "add", "--account", "1002"]).code, 0);
    assert!(
        root2.join("userdata/1002/config/shortcuts.vdf").exists()
            && !root2.join("userdata/1001/config/shortcuts.vdf").exists()
    );
    assert_eq!(sb2.run(&["home", "add", "--account", "7"]).code, 2);
}

/// HOME-MANIFEST-RECORD: whatever `home add` and `home remove` create in the Steam folder is
/// recorded first, never twice (also not next to install.sh's advance records), and uninstall's
/// rules then leave the folder exactly as it was: an account without `userdata/<id>/`, the
/// user's own shortcuts file, and a backup that was the user's.
#[test]
fn home_records_what_it_creates() {
    let sb = Sandbox::new();
    std::fs::write(sb.bh().join("prefix/bin/bathys-overlay"), b"#!/bin/sh\n").unwrap();
    let manifest_file = sb.bh().join("state/install-manifest.json");
    let account = 52079950u32;
    let root = fake_steam(&sb.home(), account);
    let acct = root.join(format!("userdata/{account}"));

    // 1. Steam has the login record but no userdata/<id>/ yet: the folders are recorded too.
    std::fs::remove_dir_all(root.join("userdata")).unwrap();
    let before = tree(&root);
    let r = sb.run(&["--json", "home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    let s = |p: &Path| p.to_str().unwrap().to_owned();
    assert_eq!(
        r.json()["recorded"],
        json!([{"dir": s(&root.join("userdata"))}, {"dir": s(&acct)}, {"dir": s(&acct.join("config"))},
               {"file": s(&acct.join("config/shortcuts.vdf")), "removeIf": "empty-steam-shortcuts"}])
    );
    assert_eq!(sb.run(&["home", "remove"]).code, 0);
    uninstall_by_manifest(&manifest_file);
    assert_eq!(tree(&root), before, "an account Steam had not made a folder for");
    std::fs::remove_file(&manifest_file).unwrap();

    // 2. The user's own shortcuts.vdf: the backup is the file as it was, recorded with its sum.
    std::fs::create_dir_all(acct.join("config")).unwrap();
    let vdf = acct.join("config/shortcuts.vdf");
    let original = user_shortcuts(Path::new("/elsewhere/bathys-overlay"));
    std::fs::write(&vdf, &original).unwrap();
    let before = tree(&root);
    let r = sb.run(&["--json", "home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    let backup = bathys_steam::shortcuts::backup_path(&vdf);
    assert_eq!(
        r.json()["recorded"],
        json!([{"file": s(&backup), "removeIf": "unchanged", "sha256": bathys_doctor::archive::sha256_hex(&original)}])
    );
    // The backup is made once: remove neither replaces nor records it again.
    let r = sb.run(&["--json", "home", "remove"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.json()["recorded"], json!([]));
    assert_eq!(std::fs::read(&vdf).unwrap(), original);
    assert_eq!(bathys_doctor::install_manifest::read(&manifest_file).unwrap().len(), 1);
    uninstall_by_manifest(&manifest_file);
    assert_eq!(tree(&root), before, "the user's shortcuts file, and no backup left");
    std::fs::remove_file(&manifest_file).unwrap();

    // 3. A backup that was there before is the user's: never recorded, never changed.
    std::fs::write(&backup, b"USER BACKUP FROM LAST YEAR\n").unwrap();
    let before = tree(&root);
    let r = sb.run(&["--json", "home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.json()["recorded"], json!([]));
    assert_eq!(sb.run(&["home", "remove"]).code, 0);
    assert_eq!(std::fs::read(&backup).unwrap(), b"USER BACKUP FROM LAST YEAR\n");
    uninstall_by_manifest(&manifest_file);
    assert_eq!(tree(&root), before, "the user's backup stays");
    std::fs::remove_file(&backup).unwrap();
    std::fs::remove_file(&manifest_file).unwrap();

    // 4. install.sh recorded config/ and shortcuts.vdf in advance (its forms, HOME as given, in
    // the line form): nothing is recorded twice, and the form is kept.
    std::fs::remove_dir_all(acct.join("config")).unwrap();
    let pre = format!(
        "{}\n{}\n",
        json!({"dir": s(&acct.join("config"))}),
        json!({"file": s(&acct.join("config/shortcuts.vdf")), "removeIf": "empty-steam-shortcuts"})
    );
    std::fs::write(&manifest_file, &pre).unwrap();
    let r = sb.run(&["--json", "home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.json()["recorded"], json!([]));
    let text = std::fs::read_to_string(&manifest_file).unwrap();
    assert!(text.starts_with(&pre), "the lines stay as written: {text}");
    assert_eq!(text.lines().count(), 3, "only the shortcut entry was added: {text}");

    // 5. A failed write records nothing that it did not create.
    std::fs::remove_file(&manifest_file).unwrap();
    let junk = b"\x00shortcuts\x00\x00\x30\x00\x01AppName\x00My game";
    std::fs::write(acct.join("config/shortcuts.vdf"), junk).unwrap();
    assert_eq!(sb.run(&["home", "add"]).code, 1);
    assert!(bathys_doctor::install_manifest::read(&manifest_file).unwrap_or_default().is_empty());
}

/// Home is removed from every Steam installation it is in: a shortcut `home add` made while
/// only Flatpak Steam was there is still removed after a native Steam appears (which `home add`
/// now prefers), and uninstall's rules then leave both Steam folders as they were.
#[test]
fn home_remove_clears_every_steam_installation() {
    let sb = Sandbox::new();
    std::fs::write(sb.bh().join("prefix/bin/bathys-overlay"), b"#!/bin/sh\n").unwrap();
    let manifest_file = sb.bh().join("state/install-manifest.json");
    let account = 52079950u32;
    let flatpak = sb.home().join(".var/app/com.valvesoftware.Steam");
    let fp = fake_steam_at(&flatpak.join("data/Steam"), account);
    let fp_vdf = fp.join(format!("userdata/{account}/config/shortcuts.vdf"));
    let flatpak_before = tree(&flatpak);
    let r = sb.run(&["home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(ShortcutsFile::load(&fp_vdf).unwrap().find_owned(HOME_KEY).is_some());

    let native = fake_steam(&sb.home(), account);
    let native_before = tree(&native);
    let r = sb.run(&["--json", "home", "remove"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(
        ShortcutsFile::load(&fp_vdf).unwrap().find_owned(HOME_KEY).is_none(),
        "the Flatpak Steam shortcut is gone: {}",
        r.out
    );
    assert_eq!(r.json()["removed"].as_array().map(Vec::len), Some(1), "{}", r.out);
    assert_eq!(sb.run(&["home", "remove"]).out, "There is no Bathysphere Home shortcut in your Steam library.\n");
    uninstall_by_manifest(&manifest_file);
    assert_eq!(tree(&flatpak), flatpak_before, "Flatpak Steam's folder is as it was");
    assert_eq!(tree(&native), native_before, "native Steam's folder is untouched");

    // --account picks the account in every installation that has it; one none has is refused.
    let r = sb.run(&["home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(native.join(format!("userdata/{account}/config/shortcuts.vdf")).is_file(), "add prefers native Steam");
    assert_eq!(sb.run(&["home", "remove", "--account", "7"]).code, 2);
    let r = sb.run(&["home", "remove", "--account", &account.to_string()]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.starts_with("Removed the \"Bathysphere\" shortcut"), "{}", r.out);
}

/// A `shortcuts.vdf` with the kinds of entries users have: a game with tags, play time and odd
/// value types; one the user tagged "Bathysphere"; one the user made for bathys-overlay by hand
/// (no ownership token, so not ours); look-alike tokens; a non-UTF-8 name and a gap in the keys.
fn user_shortcuts(overlay: &Path) -> Vec<u8> {
    use bathys_steam::vdf::binary::{Document, Map, Value as V};
    let mut doc = Document::empty_shortcuts();
    let list = doc.root.get_map_mut("shortcuts").unwrap();
    let entry = |appid: i32, name: &[u8], exe: &str, launch: &str, tags: &[&str], extra: &dyn Fn(&mut Map)| {
        let mut m = Map::new();
        m.push("appid", V::Int32(appid));
        m.push("AppName", V::String(name.to_vec()));
        m.push("Exe", V::string(exe));
        m.push("StartDir", V::string("\"/home/someone/Games\""));
        m.push("icon", V::string(""));
        m.push("LaunchOptions", V::string(launch));
        m.push("IsHidden", V::Int32(0));
        m.push("LastPlayTime", V::Int32(1_790_000_000));
        let mut t = Map::new();
        for (i, tag) in tags.iter().enumerate() {
            t.push(&i.to_string(), V::string(tag));
        }
        m.push("tags", V::Map(t));
        extra(&mut m);
        V::Map(m)
    };
    list.push(
        "0",
        entry(
            -1_234_567_890,
            b"Celeste",
            "\"/home/someone/Games/Celeste/Celeste\"",
            "%command% --fullscreen",
            &["Favorites", "Platformers"],
            &|m| {
                m.push("Devkit", V::Int32(0));
                m.push("SortAs", V::string("celeste"));
                m.push("Weird64", V::UInt64(u64::MAX - 7));
                m.push("WeirdFloat", V::Float32Bits(0x7fc0_0001));
                m.push("WeirdWide", V::WideString(vec![0x48, 0xd800, 0x49]));
            },
        ),
    );
    list.push("1", entry(-1_000_000_001, b"My Bathysphere notes", "\"/usr/bin/kate\"", "", &["Bathysphere"], &|_| {}));
    let mine = format!("\"{}\"", overlay.display());
    list.push("2", entry(-1_000_000_002, b"Bathysphere", &mine, "--mode home", &["Bathysphere"], &|_| {}));
    list.push(
        "3",
        entry(
            -1_000_000_003,
            b"Look-alike tokens",
            "\"/usr/bin/true\"",
            "--bathys-shortcut=Home X=\"--bathys-shortcut=home\" --bathys-shortcutx=home %command%",
            &[],
            &|_| {},
        ),
    );
    list.push("7", entry(-1_000_000_007, b"Caf\xe9 \xff\xfe", "\"/opt/game\"", "", &[], &|_| {}));
    let bytes = doc.to_bytes();
    let back = ShortcutsFile::from_bytes(&bytes).unwrap();
    assert!(back.find_owned(HOME_KEY).is_none(), "none of these is Bathysphere's");
    assert_eq!(back.to_bytes(), bytes, "round trip");
    bytes
}

/// `bathys home add/remove` never changes, renumbers or removes a shortcut it did not create.
#[test]
fn home_shortcut_writer_never_touches_user_shortcuts() {
    let sb = Sandbox::new();
    let root = fake_steam(&sb.home(), 52079950);
    let overlay = sb.bh().join("prefix/bin/bathys-overlay");
    std::fs::write(&overlay, b"#!/bin/sh\n").unwrap();
    let vdf = root.join("userdata/52079950/config/shortcuts.vdf");
    let original = user_shortcuts(&overlay);
    std::fs::write(&vdf, &original).unwrap();
    // A second account on the device with its own shortcuts: `remove` looks at it, never writes it.
    std::fs::create_dir_all(root.join("userdata/1002/config")).unwrap();
    let other = root.join("userdata/1002/config/shortcuts.vdf");
    let other_bytes = user_shortcuts(Path::new("/elsewhere/bathys-overlay"));
    std::fs::write(&other, &other_bytes).unwrap();
    let other_mtime = std::fs::metadata(&other).unwrap().modified().unwrap();
    let user_ids: Vec<u32> = ShortcutsFile::from_bytes(&original).unwrap().list().iter().map(|s| s.appid).collect();

    let r = sb.run(&["--json", "home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    let v = r.json();
    assert_eq!(v["created"], true, "the hand-made bathys-overlay shortcut is not ours: a new one is added");
    let backup = bathys_steam::shortcuts::backup_path(&vdf);
    assert_eq!(std::fs::read(&backup).unwrap(), original, "the backup is the user's file as it was");
    let after = std::fs::read(&vdf).unwrap();
    let f = ShortcutsFile::from_bytes(&after).unwrap();
    let ours = f.find_owned(HOME_KEY).expect("ours");
    assert!(!user_ids.contains(&ours.appid), "our app id is not one of the user's");
    assert_eq!(ours.entry_key, "8", "appended after the highest key, so no user entry is renumbered");
    // Without our entry, the file is the user's file byte for byte.
    let mut doc = f.document().clone();
    doc.root.get_map_mut("shortcuts").unwrap().entries.retain(|e| e.key != b"8");
    assert_eq!(doc.to_bytes(), original, "user shortcuts kept byte for byte");

    // Again: nothing changes.
    let r = sb.run(&["--json", "home", "add"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.json()["changed"], false);
    assert_eq!(std::fs::read(&vdf).unwrap(), after);

    // Remove: only ours goes; the file is the original again, byte for byte.
    let r = sb.run(&["--json", "home", "remove"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.json()["removed"].as_array().unwrap().len(), 1, "{}", r.out);
    assert_eq!(std::fs::read(&vdf).unwrap(), original);
    assert_eq!(std::fs::read(&other).unwrap(), other_bytes, "the other account's file is untouched");
    assert_eq!(std::fs::metadata(&other).unwrap().modified().unwrap(), other_mtime, "and not rewritten");
    // Nothing of ours is left to remove: the user's entries stay, the file is not rewritten.
    let mtime = std::fs::metadata(&vdf).unwrap().modified().unwrap();
    let r = sb.run(&["home", "remove"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(std::fs::read(&vdf).unwrap(), original);
    assert_eq!(std::fs::metadata(&vdf).unwrap().modified().unwrap(), mtime);

    // A file we cannot parse is never replaced.
    let junk = b"\x00shortcuts\x00\x00\x30\x00\x01AppName\x00My game";
    std::fs::write(&vdf, junk).unwrap();
    let r = sb.run(&["home", "add"]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(r.err.contains("cannot write"), "{r:?}");
    assert_eq!(std::fs::read(&vdf).unwrap(), junk);
    let r = sb.run(&["home", "remove"]);
    assert_eq!(r.code, 1, "{r:?}");
    assert_eq!(std::fs::read(&vdf).unwrap(), junk);
}

/// The file the CLI wrote still parses as hostd's `state.json` (strict), with hostd's own keys.
fn check_state(v: &Value) {
    let s: bathys_proto::api::StateFile =
        serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("state.json: {e}: {v}"));
    assert_eq!(s.plugin_settings.len(), 1, "pluginSettings kept: {v}");
    assert_eq!(s.hardware_confirms.len(), 1, "hardwareConfirms kept: {v}");
    assert_eq!(s.suspended.len(), 1, "suspended kept: {v}");
    assert_eq!(s.shim_calls_suspended.len(), 1, "shimCallsSuspended kept: {v}");
}

#[test]
fn doctor_report_archive() {
    let sb = Sandbox::new();
    // No terminal and no --yes: refused; bad profile: usage.
    assert_eq!(sb.run(&["doctor"]).code, 4);
    assert_eq!(sb.run(&["doctor", "--yes", "--profile", "v9"]).code, 2);
    assert_eq!(sb.run(&["doctor", "--yes", "--consent", "bogus"]).code, 2);

    let t = Instant::now();
    let r = sb.run(&["--json", "doctor", "--yes", "--profile", "v0", "--alias", "cli-test", "--report"]);
    let secs = t.elapsed().as_secs_f64();
    assert_eq!(r.code, 0, "{r:?}");
    let v = r.json();
    assert_eq!(v["report"]["schema"], "bathys-doctor-report/1");
    assert_eq!(v["report"]["tester"]["profile"], "v0");
    assert_eq!(v["report"]["tester"]["alias"], "cli-test");
    assert!(!v["report"]["results"].as_array().unwrap().is_empty());
    assert!(v["guidedSteps"].is_array());
    let path = Path::new(v["archive"]["path"].as_str().unwrap()).to_owned();
    assert_eq!(path.parent().unwrap(), sb.bh().join("reports"));
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("bathys-report-") && name.contains("-v0-") && name.ends_with(".tar.gz"), "{name}");
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.len() <= 25 * 1024 * 1024);
    assert_eq!(v["archive"]["sha256"], bathys_doctor::archive::sha256_hex(&bytes).as_str());
    let list = Command::new("tar").arg("tzf").arg(&path).output().unwrap();
    let list = String::from_utf8_lossy(&list.stdout);
    for f in ["report.json", "summary.txt", "consent.json", "SHA256SUMS"] {
        assert!(list.lines().any(|l| l.ends_with(&format!("/{f}"))), "{f} missing: {list}");
    }
    // report.json in the archive matches the schema.
    let x = tempfile::tempdir().unwrap();
    assert!(Command::new("tar").arg("xzf").arg(&path).arg("-C").arg(x.path()).status().unwrap().success());
    let top = path.file_name().unwrap().to_str().unwrap().trim_end_matches(".tar.gz");
    let report = x.path().join(top).join("report.json");
    let schema = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/doctor-report.schema.json");
    let check = "import json,sys,jsonschema\nv=jsonschema.Draft202012Validator(json.load(open(sys.argv[1])))\nerrs=list(v.iter_errors(json.load(open(sys.argv[2]))))\nprint('\\n'.join(e.message for e in errs))\nsys.exit(1 if errs else 0)";
    let o = Command::new("python3").arg("-I").arg("-c").arg(check).arg(&schema).arg(&report).output().unwrap();
    assert!(o.status.success(), "schema: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    // Human output: the summary and the guided steps.
    let r = sb.run(&["doctor", "--yes", "--profile", "v0"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.out.contains("== Summary =="), "{}", r.out);
    let guided = v["guidedSteps"].as_array().unwrap();
    assert_eq!(r.out.contains("== Guided steps"), !guided.is_empty(), "{}", r.out);
    for g in guided {
        assert!(r.out.contains(&format!("[{}]", g["step"].as_str().unwrap())), "{}", r.out);
    }
    assert_eq!(std::fs::read_dir(sb.bh().join("reports")).unwrap().count(), 1, "no --report, no archive");
    eprintln!("doctor --profile v0 --report took {secs:.2} s");
    let _ = std::io::stderr().flush();
}

/// `doctor --logs` adds hostd's health and log after the summary, redacted (also in `--json`).
#[test]
fn doctor_logs_follow_the_summary() {
    let sb = Sandbox::new();
    let h = FakeHostd::start(&sb.bh());
    std::fs::create_dir_all(sb.bh().join("state/logs")).unwrap();
    std::fs::write(sb.bh().join("state/logs/hostd.log"), format!("shim-l3 loaded from {}/x\n", sb.home().display()))
        .unwrap();
    let r = sb.run(&["doctor", "--yes", "--profile", "v0", "--logs"]);
    assert_eq!(r.code, 0, "{r:?}");
    let (summary, logs) = r.out.split_once("== Logs ==").unwrap_or_else(|| panic!("{}", r.out));
    assert!(summary.contains("== Summary =="), "{}", r.out);
    assert!(logs.contains("\"build\": \"1764194476\"") && logs.contains("shim-l3 loaded from ~/x"), "{logs}");
    let v = sb.run(&["--json", "doctor", "--yes", "--profile", "v0", "--logs"]).json();
    assert!(v["logs"].as_str().unwrap().contains("shim-l3 loaded from ~/x"), "{v}");
    assert_eq!(sb.run(&["--json", "doctor", "--yes", "--profile", "v0"]).json()["logs"], Value::Null);
    no_violations(&h);
}
