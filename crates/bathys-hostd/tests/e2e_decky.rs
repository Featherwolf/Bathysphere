// SPDX-License-Identifier: GPL-2.0-or-later
//! End to end, a Decky-style fork (`tests/fixtures/e2e/decky`, see `tests/e2e_support`): its frontend is written
//! against @decky/api and @decky/ui and built with `bathys-plugin build --decky`, its backend is a Python `main.py`
//! with a `plugin.json`. hostd installs it from the `.bpk` with its consent lines (the fork, the backend), and runs it
//! with the real runtime and sandbox, the backend in the native sandbox with the repository's bridge.
//!
//! The Quick Access tab's frontend calls its backend on mount and shows the reply (a tree pushed after the render
//! reply); the backend's event reaches the frontend; a 9 MiB reply arrives in part lines; the backend fetches a
//! URL from a local TLS site under its declared network permission, through `files/`, and is refused an undeclared
//! host before anything is sent. A press that calls `Navigation.Navigate` with its route's path opens the route
//! page where it was pressed (`route.open`), and the page draws with the path's `:appid` (§5.6).

mod e2e_support;
mod harness;

use std::time::Duration;

use serde_json::{json, Value};

use bathys_hostd::types::ClientKind;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_decky_fork_installs_and_its_frontend_and_backend_work() {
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
    let h = e2e_support::backend_host(Some(site.egress(&["api.example.com"]))).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    let req = install(&mut home, &fork).await;
    let ids: Vec<&str> = req["lines"].as_array().unwrap().iter().map(|l| l["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["source.local", "fork.local", "prompt.can", "backend", "files.plugin", "network", "routes"]);

    // On mount the frontend calls its backend: the reply comes in a tree pushed after the render reply.
    let r = home
        .request("surface.open", json!({"plugin": ID, "surface": "quickAccessTab", "id": "main", "ctx": {}}))
        .await
        .unwrap();
    let (inst, mut tree) = (r["inst"].clone(), r["tree"].clone());
    let mut pushes = Pushes::new();
    if line(&tree, "greeting: ") != "greeting: hello the frontend from E2E Decky" {
        tree = wait(&mut pushes, &mut home, "greeting: ", "hello the frontend from E2E Decky").await;
    }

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

    // Navigation.Navigate after a press opens the declared route here, and its page draws with the path's params.
    press(&mut home, &inst, &tree, "Board").await;
    let open = home.push_named("route.open", PUSH).await.expect("route.open");
    assert_eq!(open.p, json!({"plugin": ID, "id": "board"}));
    let r = home
        .request("surface.open", json!({"plugin": ID, "surface": "route", "id": "board", "ctx": {}}))
        .await
        .unwrap();
    assert_eq!(line(&r["tree"], "board: "), "board: 570", "{}", r["tree"]);
    h.shutdown().await;
}
