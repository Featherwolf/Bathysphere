// SPDX-License-Identifier: GPL-2.0-or-later
//! End to end, a Decky-style fork (`tests/fixtures/e2e/decky`, see `tests/e2e_support`): its frontend is written
//! against @decky/api and @decky/ui and built with `bathys-plugin build --decky`, its backend is a Python `main.py`
//! with a `plugin.json`. hostd installs it from the `.bpk` with its consent lines (the fork, the backend, what it
//! reads in Steam, its Steam write by the reviewed reason, its page), and runs it with the real runtime and sandbox,
//! the backend in the native sandbox with the repository's bridge, and a fake shim link for Steam (§7.2).
//!
//! The Quick Access tab's frontend calls its backend on mount and shows the reply (a tree pushed after the render
//! reply); the backend's event reaches the frontend; a 9 MiB reply arrives in part lines; the backend fetches a
//! URL from a local TLS site under its declared network permission, through `files/`, and is refused an undeclared
//! host before anything is sent. The plugin registers for app lifetime notifications when it starts. A press runs
//! its reviewed Steam write, and arguments the write's rules do not allow never reach the shim. A press that calls
//! `Navigation.Navigate` with its route's path opens the route page where it was pressed (`route.open`), and the
//! page draws with the path's `:appid` (§5.6); its `Navigation.NavigateBack` closes it there (`route.close`). Its
//! game-page section draws the component of `definePlugin`'s `gamePageSections` with the section's ctx, for a game
//! installed here and for one that is not. With the tab and the page closed, a game's start reaches the plugin's
//! callback, and the write it makes 5 s after a press is refused (`EPERM`). Disabling the plugin ends its
//! registration.

mod e2e_support;
mod harness;

use std::time::Duration;

use serde_json::{json, Value};

use bathys_hostd::steam::shim::{FakeShimLink, ShimRequest};
use bathys_hostd::types::ClientKind;
use bathys_proto::shim::ShimCallback;
use e2e_support::{build_fork, install, Pushes, TlsSite};
use harness::Client;

const ID: &str = "io.github.featherwolf.e2e.decky";
const PUSH: Duration = Duration::from_secs(30);

/// Every node of `tree`, depth first.
fn nodes(tree: &Value) -> Vec<&Value> {
    let kids = tree["children"].as_array().into_iter().flatten();
    std::iter::once(tree).chain(kids.flat_map(nodes)).collect()
}

/// The text of the first `text` node that starts with `prefix`.
fn line<'a>(tree: &'a Value, prefix: &str) -> &'a str {
    nodes(tree).into_iter().filter_map(|n| n["text"].as_str()).find(|t| t.starts_with(prefix)).unwrap_or_default()
}

/// The next tree whose line `prefix` goes on with `want`.
async fn wait(pushes: &mut Pushes, home: &mut Client, prefix: &str, want: &str) -> Value {
    let what = format!("{prefix}{want}");
    pushes
        .tree(home, ID, PUSH, &what, |t| line(t, prefix).strip_prefix(prefix).is_some_and(|l| l.starts_with(want)))
        .await
}

/// Press the button labelled `label` of the open tab `inst`.
async fn press(c: &mut Client, inst: &Value, tree: &Value, label: &str) {
    let button = nodes(tree).into_iter().find(|n| n["type"] == "button" && n["label"] == label);
    let handler = button.unwrap_or_else(|| panic!("no button {label} in {tree}"))["onClick"].clone();
    let p = json!({"plugin": ID, "surface": "quickAccessTab", "id": "main", "inst": inst, "handler": handler});
    c.request("ui.event", p).await.unwrap_or_else(|e| panic!("press {label}: {e:?}"));
}

/// The requests of `kind` the shim got, once there are `n` (within 30 s).
async fn shim_got(link: &FakeShimLink, n: usize, kind: fn(&ShimRequest) -> bool) -> Vec<ShimRequest> {
    for _ in 0..600 {
        let got: Vec<ShimRequest> = link.requests().into_iter().filter(kind).collect();
        if got.len() >= n {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the shim did not get {n} such requests: {:?}", link.requests());
}

/// The plugin's log messages, once one is `want` (within 30 s).
async fn logged(c: &mut Client, want: &str) -> Vec<String> {
    for _ in 0..600 {
        let v = c.request("plugin.logs", json!({"id": ID, "lines": 500})).await.unwrap();
        let msgs: Vec<String> =
            v.as_array().unwrap().iter().filter_map(|e| e["msg"].as_str().map(str::to_owned)).collect();
        if msgs.iter().any(|m| m == want) {
            return msgs;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the plugin did not log {want:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_decky_fork_installs_and_its_frontend_backend_page_and_steam_calls_work() {
    if !harness::backends_usable() {
        return;
    }
    e2e_support::artifacts();
    let out = tempfile::tempdir().unwrap();
    let fork = build_fork("decky", out.path());
    for f in ["main.js", "main.py", "plugin.json"] {
        assert!(fork.dir.join(f).is_file(), "the package holds {f}");
    }
    let site = TlsSite::start(&["api.example.com"], "hello from the site").await;
    let link = FakeShimLink::connected();
    link.respond(|_| Ok(Value::Null));
    let shim = link.clone();
    let h = e2e_support::backend_host(Some(site.egress(&["api.example.com"])))
        .configure(move |c| c.steam.link_override = Some(shim))
        .start()
        .await;
    let mut home = h.connect(ClientKind::Home).await;
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    let req = install(&mut home, &fork).await;
    let lines = req["lines"].as_array().unwrap();
    let ids: Vec<&str> = lines.iter().map(|l| l["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "source.local",
            "fork.local",
            "prompt.can",
            "backend",
            "files.plugin",
            "network",
            "steam.apps.read",
            "steam.shim",
            "steam.writes",
            "routes"
        ]
    );
    assert_eq!(lines[8]["values"], json!({"changes": ["Change the resolution a game runs at"]}));
    assert_eq!(lines[9]["values"], json!({"pages": ["Board"]}));
    assert!(req["plugin"]["icon"].is_string(), "its icon, which its page's bar draws (docs/device-test.md, 7.5)");

    // On mount the frontend calls its backend: the reply comes in a tree pushed after the render reply.
    let r = home
        .request("surface.open", json!({"plugin": ID, "surface": "quickAccessTab", "id": "main", "ctx": {}}))
        .await
        .unwrap();
    let (inst, mut tree) = (r["inst"].clone(), r["tree"].clone());
    let mut pushes = Pushes::new();
    if line(&tree, "greeting: ") != "greeting: hello the frontend from Device Test Plugin" {
        tree = wait(&mut pushes, &mut home, "greeting: ", "hello the frontend from Device Test Plugin").await;
    }

    // The plugin registered for app lifetime notifications when it started.
    let is_register = |r: &ShimRequest| matches!(r, ShimRequest::Register { .. });
    let ShimRequest::Register { handle, method, args } = shim_got(&link, 1, is_register).await.remove(0) else {
        unreachable!()
    };
    assert_eq!((method.as_str(), args), ("GameSessions.RegisterForAppLifetimeNotifications", vec![]));

    // The backend's event reaches the frontend's listener.
    press(&mut home, &inst, &tree, "Tick").await;
    tree = wait(&mut pushes, &mut home, "events: ", "1 one").await;

    // A 9 MiB reply: part lines from the backend to hostd, and from hostd to the runtime at its pace (more than the
    // 8 MiB that may wait for a runtime).
    press(&mut home, &inst, &tree, "Big").await;
    tree = wait(&mut pushes, &mut home, "size: ", &(9u32 << 20).to_string()).await;

    // A fetch under the declared permission reaches the site, the body comes back through files/.
    press(&mut home, &inst, &tree, "Fetch").await;
    tree = wait(&mut pushes, &mut home, "fetched: ", "hello from the site").await;
    let hits = site.hits();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!((hits[0].sni.as_deref(), hits[0].target.as_str()), (Some("api.example.com"), "/hello"));
    let files = h.paths.plugin_files_dir(&bathys_hostd::types::PluginId::new(ID).unwrap()).join("fetched");
    assert_eq!(std::fs::read_dir(&files).unwrap().count(), 0, "the bridge deleted the saved body");

    // An undeclared host is refused before anything is sent.
    press(&mut home, &inst, &tree, "Denied").await;
    let t = wait(&mut pushes, &mut home, "fetched: ", "refused: ").await;
    assert!(line(&t, "fetched: ").contains("EPERM"), "{}", line(&t, "fetched: "));
    assert_eq!(site.hits().len(), 1);

    // A press runs the reviewed Steam write on a game of the fake Steam; arguments its rules do not allow never reach
    // the shim.
    press(&mut home, &inst, &tree, "Default").await;
    tree = wait(&mut pushes, &mut home, "resolution: ", "Default").await;
    let is_call = |r: &ShimRequest| matches!(r, ShimRequest::Call { .. });
    let write =
        ShimRequest::Call { method: "Apps.SetAppResolutionOverride".into(), args: vec![json!(620), json!("Default")] };
    assert_eq!(shim_got(&link, 1, is_call).await, std::slice::from_ref(&write));
    press(&mut home, &inst, &tree, "Bad").await;
    tree = wait(&mut pushes, &mut home, "resolution: ", "refused: EINVAL").await;

    // Navigation.Navigate after a press opens the declared route here, and its page draws with the path's params.
    press(&mut home, &inst, &tree, "Board").await;
    let open = home.push_named("route.open", PUSH).await.expect("route.open");
    assert_eq!(open.p, json!({"plugin": ID, "id": "board"}));
    let r = home
        .request("surface.open", json!({"plugin": ID, "surface": "route", "id": "board", "ctx": {}}))
        .await
        .unwrap();
    assert_eq!(line(&r["tree"], "board: "), "board: 570", "{}", r["tree"]);
    // Navigation.NavigateBack on the page closes it where it is shown (`route.close`), as B does.
    let back = nodes(&r["tree"]).into_iter().find(|n| n["type"] == "button" && n["label"] == "Back").expect("Back");
    let p = json!({"plugin": ID, "surface": "route", "id": "board", "inst": r["inst"], "handler": back["onClick"]});
    home.request("ui.event", p).await.unwrap();
    let close = home.push_named("route.close", PUSH).await.expect("route.close");
    assert_eq!(close.p, json!({"plugin": ID, "id": "board"}));

    // Its game-page section draws the component of `definePlugin`'s `gamePageSections` with the section's ctx, also on
    // the page of a game never installed here.
    for (appid, want) in [(620, "store: 620 installed"), (570, "store: 570 not installed")] {
        let p = json!({"plugin": ID, "surface": "gamePageSection", "id": "store", "ctx": {"appid": appid}});
        let s = home.request("surface.open", p).await.unwrap();
        assert_eq!(line(&s["tree"], "store: "), want, "{}", s["tree"]);
        let p = json!({"plugin": ID, "surface": "gamePageSection", "id": "store", "inst": s["inst"]});
        home.request("surface.close", p).await.unwrap();
    }

    // With the tab and the page closed, a game's start reaches the plugin's callback, and the write Later makes 5 s
    // after its press is refused.
    press(&mut home, &inst, &tree, "Later").await;
    for (surface, id, inst) in [("route", "board", &r["inst"]), ("quickAccessTab", "main", &inst)] {
        home.request("surface.close", json!({"plugin": ID, "surface": surface, "id": id, "inst": inst})).await.unwrap();
    }
    let started = json!([{"unAppID": 570, "nInstanceID": 7, "bRunning": true}]);
    let cb = ShimCallback { handles: vec![handle], args: serde_json::from_value(started).unwrap() };
    h.ctx().svc().steam.steam_callback(cb).await;
    let logs = logged(&mut home, "resolution: refused: EPERM").await;
    assert!(logs.iter().any(|m| m == "app: 570 running"), "{logs:?}");
    assert_eq!(link.requests().into_iter().filter(is_call).collect::<Vec<_>>(), [write]);

    // Disabling the plugin ends its registration.
    home.request("plugin.disable", json!({"id": ID})).await.unwrap();
    let is_unregister = |r: &ShimRequest| matches!(r, ShimRequest::Unregister { .. });
    assert_eq!(shim_got(&link, 1, is_unregister).await, [ShimRequest::Unregister { handle }]);
    h.shutdown().await;
}
