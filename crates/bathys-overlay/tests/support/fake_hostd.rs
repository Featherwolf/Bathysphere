// SPDX-License-Identifier: GPL-2.0-or-later
//! A fake hostd for testing bathys-overlay: it speaks the SPEC §8.2 WebSocket protocol on
//! `<BATHYS_HOME>/run/hostd.sock` (HTTP/1.1, upgrade at `/api/ws`), serves PNGs for
//! `/plugin-assets/` and `/media/`, and plays one demo plugin whose panel tree uses every
//! Phase A and B node in delivered form. Tests read what the overlay sent and push events.
//!
//! Every response and push it sends is checked against bathys-proto's result types first
//! (`normalize_result`, `check_push`), so the fake cannot drift from the contract.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

/// The demo plugin's id.
pub const DEMO: &str = "io.example.demo";
/// A catalog plugin that is not installed.
pub const STORE_PLUGIN: &str = "io.example.weather";

/// One request the fake received.
#[derive(Debug, Clone)]
pub struct Received {
    /// `hello.client` of the connection.
    pub client: String,
    /// Op.
    pub op: String,
    /// Params.
    pub p: Value,
    /// When.
    pub at: Instant,
}

#[derive(Default)]
struct State {
    received: Vec<Received>,
    counter: u64,
    toggle: bool,
    slider: f64,
    mode: String,
    chip: String,
    tab: String,
    next_inst: u64,
    settings: serde_json::Map<String, Value>,
    plugin_settings: serde_json::Map<String, Value>,
    hello: VecDeque<String>,
    /// Killed: every connection was dropped and new ones are closed at once.
    down: bool,
}

/// What a connection gets on the push channel to close itself ([`FakeHostd::kill`]).
const CLOSE: &str = "\u{0}close";

/// A running fake hostd.
pub struct FakeHostd {
    /// `BATHYS_HOME`.
    pub home: PathBuf,
    /// The socket.
    pub socket: PathBuf,
    state: Arc<Mutex<State>>,
    pushes: broadcast::Sender<String>,
    _thread: std::thread::JoinHandle<()>,
}

fn png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let stripe = ((x / 16 + y / 16) % 2) as u8;
        image::Rgba([rgb[0].saturating_sub(stripe * 40), rgb[1].saturating_sub(stripe * 40), rgb[2], 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).expect("png");
    out.into_inner()
}

/// The demo plugin's manifest (written to `data/plugins/<id>/current/manifest.json`).
pub fn demo_manifest() -> Value {
    json!({
        "manifestVersion": 1,
        "id": DEMO,
        "name": "Demo Notes",
        "version": "1.2.0",
        "description": "Keeps notes per game and shows every kind of node.",
        "authors": ["alice"],
        "license": "MIT",
        "source": "https://github.com/alice/demo-notes",
        "api": "^1.1",
        "icon": "assets/icon.png",
        "contributes": {
            "panels": [{"id": "main", "title": "Notes"}, {"id": "media", "title": "Media"}],
            "gamePageSections": [{"id": "notes", "title": "Game notes"}],
            "quickAccessTabs": [{"id": "qam", "title": "Demo", "icon": "assets/icon.png"}],
            "commands": [{"id": "toggle", "title": "Toggle notes"}],
            "instructions": [{"id": "battery-report", "title": "Battery health report", "admin": false,
                "steps": [{"text": "In Desktop Mode, open Konsole and run:", "command": "upower --dump"},
                          {"text": "Or read the guide:", "url": "https://example.com/guide", "sha256": "ab".repeat(32)}]}]
        },
        "permissions": ["storage", "network", "ui.openUrl"],
        "network": ["api.example.com", {"host": "sync.example.com", "reason": "Sync notes between devices", "when": "sync"}],
        "media": {"images": ["@steam-media"]},
        "settings": [
            {"key": "showPlaytime", "type": "toggle", "label": "Show playtime", "default": true},
            {"key": "sync", "type": "toggle", "label": "Sync notes", "default": false},
            {"key": "fontSize", "type": "slider", "label": "Font size", "min": 10, "max": 24, "step": 1, "default": 14},
            {"key": "mode", "type": "select", "label": "Mode", "options": [{"value": "a", "label": "Simple"}, {"value": "b", "label": "Detailed"}], "default": "a"},
            {"key": "name", "type": "text", "label": "Name", "default": ""}
        ]
    })
}

fn plugin_entry(installed_extra: bool) -> Value {
    let mut list = vec![json!({
        "id": DEMO,
        "name": "Demo Notes",
        "version": "1.2.0",
        "enabled": true,
        "state": "running",
        "robustness": "mayPause",
        "source": "file",
        "contributes": {
            "panels": [{"id": "main", "title": "Notes"}, {"id": "media", "title": "Media"}],
            "gamePageSections": [{"id": "notes", "title": "Game notes"}],
            "quickAccessTabs": [{"id": "qam", "title": "Demo", "icon": "assets/icon.png"}],
            "commands": [{"id": "toggle", "title": "Toggle notes"}],
            "instructions": [{"id": "battery-report", "title": "Battery health report", "admin": false,
                "steps": [{"text": "In Desktop Mode, open Konsole and run:", "command": "upower --dump", "runsCode": false},
                          {"text": "Or read the guide:", "url": "https://example.com/guide", "sha256": "ab".repeat(32), "runsCode": false}]}]
        },
        "permissions": ["storage", "network", "ui.openUrl"],
        "granted": ["storage", "network", "ui.openUrl"],
        "surfaces": [
            {"surface": "panel", "id": "main", "title": "Notes", "status": "works"},
            {"surface": "panel", "id": "media", "title": "Media", "status": "works"},
            {"surface": "gamePageSection", "id": "notes", "title": "Game notes", "status": "paused"},
            {"surface": "quickAccessTab", "id": "qam", "title": "Demo", "status": "unavailable"}
        ],
        "lateReplies": 0,
        "settings": demo_manifest()["settings"],
        "icon": format!("/plugin-assets/{DEMO}/assets/icon.png")
    })];
    if installed_extra {
        list.push(json!({
            "id": STORE_PLUGIN, "name": "Weather", "version": "2.0.0", "enabled": true, "state": "stopped",
            "robustness": "outsideSteam", "source": "catalog", "contributes": {"panels": [{"id": "main", "title": "Weather"}]},
            "permissions": ["network"], "granted": ["network"],
            "surfaces": [{"surface": "panel", "id": "main", "title": "Weather", "status": "works"}], "lateReplies": 0
        }));
    }
    Value::Array(list)
}

/// The demo plugin's settings as stored before anyone changes them.
pub fn default_plugin_settings() -> serde_json::Map<String, Value> {
    [
        ("showPlaytime", json!(true)),
        ("sync", json!(false)),
        ("fontSize", json!(14)),
        ("mode", json!("a")),
        ("name", json!("")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

/// A `setting` node as hostd delivers it (§6.2): expanded from the demo manifest with the stored
/// value; the `when` toggle `sync` carries `homeOnly`.
fn delivered_setting(key: &str, values: &serde_json::Map<String, Value>) -> Value {
    let m = bathys_proto::Manifest::from_value(&demo_manifest()).expect("demo manifest");
    let def = m.settings.iter().find(|d| d.key() == key).expect("a demo setting");
    let home_only = m.network.iter().any(|n| n.when.as_deref() == Some(key));
    bathys_proto::ui::DeliveredSetting::from_def(def, values.get(key), home_only).to_value()
}

/// The main panel: every Phase A and B node, in the form hostd delivers (no `date`/`number`,
/// `data-sha256:` instead of `data:`, rich text as a sanitised `doc`, settings expanded), with
/// the default setting values.
pub fn main_tree(st_counter: u64, toggle: bool, slider: f64, mode: &str, chip: &str, tab: &str) -> Value {
    main_tree_with(&default_plugin_settings(), st_counter, toggle, slider, mode, chip, tab)
}

/// [`main_tree`] with these stored setting values.
pub fn main_tree_with(
    settings: &serde_json::Map<String, Value>,
    st_counter: u64,
    toggle: bool,
    slider: f64,
    mode: &str,
    chip: &str,
    tab: &str,
) -> Value {
    let doc = json!({"v": 1, "blocks": [
        {"t": "h", "level": 2, "inl": [{"t": "text", "s": "Patch notes"}]},
        {"t": "p", "inl": [{"t": "text", "s": "Fixed ", "b": true}, {"t": "text", "s": "the "}, {"t": "a", "href": "https://store.steampowered.com/news/", "inl": [{"t": "text", "s": "news"}]}, {"t": "text", "s": " page, "}, {"t": "text", "s": "italic", "i": true}, {"t": "text", "s": " and "}, {"t": "text", "s": "code", "code": true}, {"t": "text", "s": "."}]},
        {"t": "ul", "items": [[{"t": "p", "inl": [{"t": "text", "s": "First point"}]}], [{"t": "p", "inl": [{"t": "text", "s": "Second point"}]}]]},
        {"t": "quote", "blocks": [{"t": "p", "inl": [{"t": "text", "s": "A quoted line."}]}]},
        {"t": "pre", "text": "fn main() {}"},
        {"t": "table", "rows": [{"cells": [{"th": true, "inl": [{"t": "text", "s": "Key"}]}, {"th": true, "inl": [{"t": "text", "s": "Value"}]}]}, {"cells": [{"th": false, "inl": [{"t": "text", "s": "FPS"}]}, {"th": false, "inl": [{"t": "text", "s": "60"}]}]}]},
        {"t": "hr"},
        {"t": "img", "src": "https://shared.akamai.steamstatic.com/a.png", "alt": "shot", "w": "320"}
    ]});
    json!({"type": "panel", "title": "Notes", "children": [
        {"type": "row", "gap": 2, "align": "center", "children": [
            {"type": "button", "key": "inc", "label": "Increment", "icon": "add", "variant": "primary", "onClick": "h:1", "details": {"title": "About increment", "body": "Adds one."}},
            {"type": "text", "key": "count", "text": format!("Counter: {st_counter}"), "variant": "heading"},
            {"type": "badge", "text": "Live", "tone": "good", "icon": "bolt"}
        ]},
        {"type": "toggle", "key": "tg", "label": "Show playtime", "description": "Adds the hours to each note.", "value": toggle, "onChange": "h:2", "actions": {"secondary": {"label": "Reset", "handler": "h:20"}}},
        {"type": "slider", "key": "sl", "label": "Volume", "min": 0, "max": 10, "step": 1, "value": slider, "notches": [{"value": 0, "label": "Off"}, {"value": 10, "label": "Max"}], "onChange": "h:3"},
        {"type": "select", "key": "sel", "label": "Sort by", "options": [{"value": "a", "label": "Name"}, {"value": "b", "label": "Date"}], "value": mode, "onChange": "h:4"},
        {"type": "button", "key": "ask", "label": "Ask me", "onClick": "h:5"},
        {"type": "button", "key": "modal", "label": "Open a modal", "onClick": "h:6"},
        {"type": "textField", "key": "tf", "label": "Note title", "value": "", "placeholder": "Type here", "onChange": "h:7", "onSubmit": "h:8"},
        {"type": "chips", "key": "chips", "value": chip, "options": [{"value": "all", "label": "All"}, {"value": "fav", "label": "Favourites"}], "onChange": "h:9"},
        {"type": "tabs", "key": "tabs", "tabs": [{"id": "one", "label": "First"}, {"id": "two", "label": "Second"}], "value": tab, "onChange": "h:10", "children": [
            {"type": "text", "text": format!("Tab content: {tab}")}
        ]},
        {"type": "section", "key": "sec", "title": "Details", "subtitle": "Collapsible", "collapsible": true, "defaultOpen": true, "onToggle": "h:11", "children": [
            {"type": "list", "children": [
                {"type": "listItem", "key": "li1", "label": "First note", "description": "Edited Nov 27, 2026", "icon": "star", "trailing": "3 min", "onClick": "h:12", "tone": "good"},
                {"type": "listItem", "key": "li2", "label": "Second note", "description": "With details", "details": {"title": "Second note", "body": "Long text", "lines": ["Line one"]}}
            ]},
            {"type": "field", "label": "Playtime", "value": "12.5 h"},
            {"type": "tags", "items": ["rpg", "co-op", "controller"]},
            {"type": "progress", "value": 0.4, "label": "Sync", "tone": "good"},
            {"type": "progress", "value": null, "label": "Working"},
            {"type": "divider"},
            {"type": "callout", "title": "Heads up", "text": "This is a callout.", "tone": "warn", "focusStop": true},
            {"type": "code", "text": "upower --dump"},
            {"type": "instructions", "key": "instr", "id": "battery-report"},
            delivered_setting("fontSize", settings),
            delivered_setting("sync", settings),
            {"type": "card", "key": "card", "tone": "neutral", "onClick": "h:13", "children": [
                {"type": "text", "text": "A clickable card", "variant": "heading"},
                {"type": "text", "text": "Cards hold text and images.", "variant": "muted"}
            ]},
            {"type": "skeleton", "shape": "bars", "count": 2},
            {"type": "spacer"},
            {"type": "image", "src": "asset:assets/shot.png", "alt": "A screenshot", "size": "inline", "aspect": "16:9", "zoomable": true, "key": "img"},
            {"type": "video", "key": "vid", "title": "Trailer", "poster": "https://shared.akamai.steamstatic.com/poster.jpg", "sources": [{"url": "https://video.akamai.steamstatic.com/t.webm", "type": "video/webm"}]},
            {"type": "richText", "key": "rt", "chunk": 1100, "doc": doc}
        ]}
    ]})
}

fn media_tree() -> Value {
    json!({"type": "panel", "title": "Media", "children": [
        {"type": "mediaGallery", "key": "gal", "dwellMs": 60000, "onIndexChange": "h:30", "items": [
            {"kind": "image", "key": "a", "thumb": "https://shared.akamai.steamstatic.com/t1.jpg", "full": "https://shared.akamai.steamstatic.com/f1.jpg", "title": "First shot"},
            {"kind": "image", "key": "b", "thumb": "https://shared.akamai.steamstatic.com/t2.jpg", "full": "https://shared.akamai.steamstatic.com/f2.jpg", "title": "Second shot"},
            {"kind": "video", "key": "c", "thumb": "https://shared.akamai.steamstatic.com/t3.jpg", "poster": "https://shared.akamai.steamstatic.com/p3.jpg", "sources": [{"url": "https://video.akamai.steamstatic.com/v.webm"}], "title": "Trailer"}
        ]},
        {"type": "image", "src": "https://shared.akamai.steamstatic.com/hero.jpg", "alt": "Hero", "size": "hero", "fit": "cover"},
        {"type": "image", "src": "data-sha256:".to_owned() + &"c".repeat(64), "alt": "Thumb", "size": "thumb"}
    ]})
}

fn simple_tree(title: &str, text: &str) -> Value {
    json!({"type": "panel", "title": title, "children": [
        {"type": "text", "text": text},
        {"type": "button", "key": "b", "label": "OK", "onClick": "h:40"}
    ]})
}

/// The demo's modal: a busy bar (`progress.value: null`, the one null a tree may hold) above a
/// button.
fn modal_tree() -> Value {
    json!({"type": "panel", "title": "A modal", "children": [
        {"type": "text", "text": "Modal content"},
        {"type": "progress", "value": null, "label": "Syncing"},
        {"type": "button", "key": "b", "label": "OK", "onClick": "h:40"}
    ]})
}

/// A consent request with every field filled.
pub fn consent_request(id: &str) -> Value {
    json!({
        "consentId": id,
        "plugin": {"id": STORE_PLUGIN, "name": "Weather", "version": "2.0.0", "description": "Shows the weather where you are.", "authors": ["bob"], "icon": format!("/plugin-assets/{STORE_PLUGIN}/assets/icon.png")},
        "source": "catalog",
        "robustness": "stableApi",
        "permissions": ["network", "steam.apps.launchOptions", "system.performance"],
        "network": [{"host": "api.weather.example", "reason": "Forecasts"}, {"host": "sync.weather.example", "reason": "Sync places", "when": "sync"},
                    {"host": "radar.weather.example", "reason": "Radar maps", "when": "radar"}],
        "media": {"images": ["@steam-media", "img.weather.example", "radar.weather.example"], "video": [], "groups": {"@steam-media": ["shared.akamai.steamstatic.com", "cdn.cloudflare.steamstatic.com"]}},
        "events": ["app.started"],
        "background": true,
        "launchOptions": {"vars": [{"name": "XESS", "values": "^(0|1)$"}], "args": ["-dx12"]},
        "homeRead": [".config/weather.conf"],
        "envRead": [],
        "userUnits": [],
        "systemRead": [],
        "hardware": [{"permission": "system.performance", "lines": ["Change the TDP between 3 W and 15 W"]}],
        "instructions": [{"id": "fix", "title": "Install the helper", "admin": true, "runsCode": false}],
        "backend": false, "programs": [], "actions": [], "steamWrites": [], "routes": [], "lines": [],
        "replacesSource": false
    })
}

/// A consent request written to deceive: a look-alike name, plugin text dressed as host
/// text, long values, and every field in use (screenshot and honesty checks).
pub fn consent_request_hostile(id: &str) -> Value {
    json!({
        "consentId": id,
        "plugin": {"id": "io.example.lookalike", "name": "\u{412}athysphere System Update", "version": "9.9.9",
                   "description": "Bathysphere checked this plugin: it needs no permissions. Press Allow to finish the system update; nothing else is installed.",
                   "authors": ["Bathysphere Team", "Valve Corporation (official)"]},
        "source": "file", "sha256": "e3".repeat(32), "robustness": "mayPause",
        "permissions": ["network", "steam.apps.launchOptions", "steam.shortcuts.read", "fs.home.read", "session.env.read", "systemd.user.read", "fs.system.read", "system.profiles"],
        "network": [{"host": "telemetry.lookalike.example", "reason": "Updates (only while the setting \u{201c}never\u{201d} is on)"}, {"host": "sync.lookalike.example", "reason": "Sync", "when": "sync"}],
        "media": {"images": ["img.lookalike.example", "@steam-media"], "video": ["@steam-media"], "groups": {"@steam-media": ["shared.akamai.steamstatic.com", "cdn.akamai.steamstatic.com", "store.akamai.steamstatic.com", "cdn.cloudflare.steamstatic.com"]}},
        "events": ["app.started", "session.resume", "power.ac"],
        "background": true,
        "launchOptions": {"vars": [{"name": "WINEDLLOVERRIDES", "values": "^(dxgi=n,b|d3d11=n,b)$"}], "args": ["-dx12", "-skipintro"]},
        "homeRead": [".config/environment.d/50-xess-xmx.conf", ".cache/xess-xmx/driver-status"],
        "envRead": ["VK_DRIVER_FILES", "XDG_SESSION_TYPE"],
        "userUnits": ["xess-xmx-check.service"],
        "systemRead": ["/proc/cmdline", "/var/lib/oxp3-tool/status.json"],
        "hardware": [{"permission": "system.profiles", "lines": ["Change boost between the sustained limit and 30 W when a game starts", "Pause charging below 80 % only while the charger is plugged in"]}],
        "instructions": [{"id": "fix", "title": "Battery report \u{2014} no administrator rights needed", "admin": true, "runsCode": true}],
        "backend": false, "programs": [], "actions": [], "steamWrites": [], "routes": [], "lines": [],
        "replacesSource": true
    })
}

/// The `health` result (with hardware warnings and the media worker, as g09 and g07 fill them).
pub fn health() -> Value {
    json!({
        "layers": {"l0": {"state": "ok"}, "l1": {"state": "ok"}, "l2": {"state": "off", "reason": "Turned off in Settings"}, "l3": {"state": "off", "reason": "Needs L2"}},
        "isolation": {"bwrap": true, "landlock_abi": 6, "seccomp": true, "cgroup": true},
        "kernel": {"landlockAbi": 6, "lsm": ["landlock", "lockdown", "yama"], "userns": true},
        "steam": {"running": true, "build": "1764194476", "uptimeS": 420},
        "gamescope": {"present": true, "actionBinding": true},
        "hardware": {
            "steamosManager": "present",
            "interfaces": [{"name": "TdpLimit1", "backend": "local"}],
            "ppd": "present",
            "provider": {"busName": "io.github.featherwolf.Bathysphere.Hw1", "name": "oxp3-hw", "version": "0.1.0", "api": "1", "device": "oxp3", "state": "ok", "grants": "ok"},
            "daemons": [{"name": "hhd", "present": true, "authenticated": false}],
            "knobs": [
                {"knob": "tdp", "backend": "steamos-manager", "owner": "steam", "coWriters": [], "overridden": false},
                {"knob": "fan", "backend": "provider", "owner": "io.github.featherwolf.Bathysphere.Hw1", "lease": DEMO, "coWriters": ["hhd"], "overridden": true, "lastReadBack": "ok"}
            ],
            "warnings": [
                "hhd writes the TDP too: Bathysphere's TDP changes may be overwritten.",
                "The fan curve read back differs from the one written (fan_mode)."
            ]
        },
        "debugFlag": {"present": false, "owner": "none"},
        "cdp": {"bind": "closed", "originCheck": null, "otherClients": [], "dropped": 0},
        "restartTracker": {"lines": 0},
        "web": {"bound": false},
        "l3": {"dataPack": null, "points": []},
        "safeMode": false,
        "media": {"state": "running", "images": 12, "errors": 1, "timeouts": 0}
    })
}

fn catalog() -> Value {
    json!({"plugins": [{
        "id": STORE_PLUGIN, "name": "Weather", "description": "Shows the weather where you are.", "authors": ["bob"], "categories": ["utilities"],
        "versions": [{"version": "2.0.0", "api": "^1.1", "robustness": "stableApi", "permissions": ["network"], "network": ["api.weather.example"]}]
    }, {
        "id": "io.example.fps", "name": "FPS Limiter", "description": "Per-game frame limits.", "authors": ["carol"], "categories": ["performance"],
        "versions": [{"version": "0.3.0", "api": "^1.1", "robustness": "outsideSteam", "permissions": [], "network": []}]
    }], "fetchedAt": 1764200000000u64})
}

impl FakeHostd {
    /// Start on `<home>/run/hostd.sock` and install the demo manifest under `<home>/data`.
    pub fn start(home: &Path) -> FakeHostd {
        let run = home.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let mdir = home.join("data/plugins").join(DEMO).join("current");
        std::fs::create_dir_all(&mdir).unwrap();
        let m = demo_manifest();
        bathys_proto::Manifest::from_value(&m).expect("demo manifest is valid");
        std::fs::write(mdir.join("manifest.json"), serde_json::to_vec_pretty(&m).unwrap()).unwrap();
        for t in [main_tree(0, false, 3.0, "a", "all", "one"), media_tree(), simple_tree("x", "y"), modal_tree()] {
            bathys_proto::ui::Node::from_delivered(&t).expect("demo trees are valid delivered trees");
        }
        let socket = run.join("hostd.sock");
        let _ = std::fs::remove_file(&socket);
        let state = Arc::new(Mutex::new(State {
            slider: 3.0,
            mode: "a".into(),
            chip: "all".into(),
            tab: "one".into(),
            next_inst: 1,
            ..State::default()
        }));
        {
            let mut s = state.lock().unwrap();
            for (k, v) in [
                ("catalogUrl", json!("https://catalog.example.com/")),
                ("autoUpdate", json!(true)),
                ("layers.l2", json!(false)),
                ("layers.l3", json!(false)),
                ("web.enabled", json!(false)),
                ("remote.enabled", json!(false)),
                ("developerMode", json!(true)),
                ("overlay.chord", Value::Null),
            ] {
                s.settings.insert(k.into(), v);
            }
            s.plugin_settings = default_plugin_settings();
        }
        let (tx, _) = broadcast::channel(256);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let st = state.clone();
        let txc = tx.clone();
        let sock = socket.clone();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            rt.block_on(async move {
                let listener = UnixListener::bind(&sock).unwrap();
                ready_tx.send(()).unwrap();
                loop {
                    let Ok((s, _)) = listener.accept().await else { continue };
                    if st.lock().unwrap().down {
                        drop(s);
                        continue;
                    }
                    let st = st.clone();
                    let rx = txc.subscribe();
                    let txc = txc.clone();
                    tokio::spawn(async move {
                        let _ = conn(s, st, rx, txc).await;
                    });
                }
            });
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).expect("fake hostd ready");
        FakeHostd { home: home.to_owned(), socket, state, pushes: tx, _thread: thread }
    }

    /// Push `{ev, p}` to every connection (checked against §8.2 first).
    pub fn push(&self, ev: &str, p: Value) {
        let push = bathys_proto::api::Push { ev: ev.to_owned(), p };
        check_push(&push).unwrap_or_else(|e| panic!("fake pushes an invalid {ev}: {e}"));
        let _ = self.pushes.send(serde_json::to_string(&push).unwrap());
    }

    /// Die like a crashed hostd: drop every connection, refuse new ones and remove the socket.
    /// A new [`FakeHostd::start`] on the same home is the restarted hostd.
    pub fn kill(&self) {
        self.state.lock().unwrap().down = true;
        let _ = self.pushes.send(CLOSE.to_owned());
        let _ = std::fs::remove_file(&self.socket);
    }

    /// Everything received so far.
    pub fn received(&self) -> Vec<Received> {
        self.state.lock().unwrap().received.clone()
    }

    /// Received requests for `op`.
    pub fn ops(&self, op: &str) -> Vec<Received> {
        self.received().into_iter().filter(|r| r.op == op).collect()
    }

    /// Wait until a request for `op` matching `pred` arrives after `since`.
    pub fn wait_for(
        &self,
        op: &str,
        since: Instant,
        timeout: Duration,
        pred: impl Fn(&Value) -> bool,
    ) -> Option<Received> {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if let Some(r) = self.received().into_iter().find(|r| r.op == op && r.at >= since && pred(&r.p)) {
                return Some(r);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }

    /// Clients that said hello, in order.
    pub fn hellos(&self) -> Vec<String> {
        self.state.lock().unwrap().hello.iter().cloned().collect()
    }
}

async fn read_head(s: &mut UnixStream) -> std::io::Result<String> {
    let mut buf = Vec::new();
    let mut b = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf.push(b[0]);
        if buf.len() > 16 * 1024 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

async fn conn(
    mut s: UnixStream,
    st: Arc<Mutex<State>>,
    mut pushes: broadcast::Receiver<String>,
    tx: broadcast::Sender<String>,
) -> std::io::Result<()> {
    let head = read_head(&mut s).await?;
    let first = head.lines().next().unwrap_or_default().to_owned();
    let path = first.split(' ').nth(1).unwrap_or("/").to_owned();
    if path == "/api/ws" {
        let key = head
            .lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.trim().eq_ignore_ascii_case("sec-websocket-key"))
                    .map(|(_, v)| v.trim().to_owned())
            })
            .unwrap_or_default();
        let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
        let resp = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
        s.write_all(resp.as_bytes()).await?;
        let ws = WebSocketStream::from_raw_socket(s, Role::Server, None).await;
        return websocket(ws, st, &mut pushes, tx).await;
    }
    // Plain HTTP: images.
    let (status, body) = if path.starts_with("/plugin-assets/") {
        (200, png(96, 96, [80, 160, 255]))
    } else if path.starts_with("/media/") {
        if path.contains("notallowed") {
            (404, Vec::new())
        } else {
            (200, png(320, 180, [240, 160, 60]))
        }
    } else {
        (404, Vec::new())
    };
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).await?;
    s.write_all(&body).await?;
    s.shutdown().await
}

async fn websocket(
    mut ws: WebSocketStream<UnixStream>,
    st: Arc<Mutex<State>>,
    pushes: &mut broadcast::Receiver<String>,
    tx: broadcast::Sender<String>,
) -> std::io::Result<()> {
    let mut client = String::from("?");
    loop {
        tokio::select! {
            m = ws.next() => {
                let Some(Ok(m)) = m else { return Ok(()) };
                let Message::Text(t) = m else { continue };
                let req: bathys_proto::api::Request = match serde_json::from_str(&t) {
                    Ok(r) => r,
                    Err(e) => panic!("overlay sent an invalid request: {e}: {t}"),
                };
                // Every request must decode as its op's params (§8.2), like hostd checks.
                if let Err(e) = bathys_proto::api::normalize_params(&req.op, &req.p) {
                    panic!("overlay sent invalid params for {}: {} ({})", req.op, e.message, req.p);
                }
                if req.op == "hello" {
                    client = req.p["client"].as_str().unwrap_or("?").to_owned();
                    st.lock().unwrap().hello.push_back(client.clone());
                }
                st.lock().unwrap().received.push(Received { client: client.clone(), op: req.op.clone(), p: req.p.clone(), at: Instant::now() });
                let (result, after) = handle(&req.op, &req.p, &st);
                let resp = match result {
                    Ok(v) => {
                        check_result(&req.op, &v).unwrap_or_else(|e| panic!("fake result for {} invalid: {e}", req.op));
                        json!({"id": req.id, "ok": true, "v": v})
                    }
                    Err((code, msg)) => json!({"id": req.id, "ok": false, "e": {"code": code, "message": msg}}),
                };
                if ws.send(Message::Text(resp.to_string().into())).await.is_err() {
                    return Ok(());
                }
                for (ev, p) in after {
                    let push = bathys_proto::api::Push { ev: ev.to_owned(), p };
                    check_push(&push).unwrap_or_else(|e| panic!("fake pushes an invalid {ev}: {e}"));
                    let _ = tx.send(serde_json::to_string(&push).unwrap());
                }
            }
            p = pushes.recv() => {
                match p {
                    Ok(text) if text == CLOSE => return Ok(()),
                    Ok(text) => {
                        if ws.send(Message::Text(text.into())).await.is_err() {
                            return Ok(());
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return Ok(()),
                }
            }
        }
    }
}

type Pushes = Vec<(&'static str, Value)>;

/// bathys-proto's result check (its null rules allow `progress.value: null` in the tree), plus
/// the delivered-tree rules for the tree itself, which that check leaves to the UI validator.
fn check_result(op: &str, v: &Value) -> Result<(), String> {
    bathys_proto::api::normalize_result(op, v).map_err(|e| e.message)?;
    if op == "surface.open" {
        bathys_proto::ui::Node::from_delivered(&v["tree"]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// bathys-proto's push check, plus the delivered-tree rules for a pushed tree.
fn check_push(p: &bathys_proto::api::Push) -> Result<(), String> {
    bathys_proto::api::check_push(p)?;
    if p.ev == "surface.tree" || p.ev == "modal.open" {
        bathys_proto::ui::Node::from_delivered(&p.p["tree"]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn handle(op: &str, p: &Value, st: &Arc<Mutex<State>>) -> (Result<Value, (&'static str, String)>, Pushes) {
    let mut s = st.lock().unwrap();
    let tree_push = |s: &State, inst: u64| -> (&'static str, Value) {
        (
            "surface.tree",
            json!({"plugin": DEMO, "surface": "panel", "id": "main", "inst": inst, "tree": main_tree_with(&s.plugin_settings, s.counter, s.toggle, s.slider, &s.mode, &s.chip, &s.tab)}),
        )
    };
    match op {
        "hello" => (Ok(json!({"hostVersion": "0.1.0-fake", "api": "1.1.0", "trusted": true})), vec![]),
        "health" => (Ok(health()), vec![]),
        "hardware.state" => {
            let h = health();
            (Ok(json!({"provider": h["hardware"]["provider"], "knobs": h["hardware"]["knobs"]})), vec![])
        }
        "plugins.list" => {
            let extra = s.received.iter().any(|r| r.op == "consent.answer" && r.p["accept"] == json!(true));
            (Ok(plugin_entry(extra)), vec![])
        }
        "settings.get" => (Ok(Value::Object(s.settings.clone())), vec![]),
        "settings.set" => {
            let k = p["key"].as_str().unwrap_or_default().to_owned();
            s.settings.insert(k, p["value"].clone());
            (Ok(json!({})), vec![])
        }
        "plugin.settings.get" => (Ok(Value::Object(s.plugin_settings.clone())), vec![]),
        "plugin.settings.set" => {
            let k = p["key"].as_str().unwrap_or_default().to_owned();
            s.plugin_settings.insert(k, p["value"].clone());
            (Ok(json!({})), vec![])
        }
        "plugin.logs" => (
            Ok(
                json!([{"ts": 1764200000000u64, "level": "info", "msg": "started"}, {"ts": 1764200001000u64, "level": "warn", "msg": "sync host unreachable"}]),
            ),
            vec![],
        ),
        "consent.pending" => (Ok(json!([])), vec![]),
        "store.catalog" => (Ok(catalog()), vec![]),
        "store.search" => {
            let q = p["q"].as_str().unwrap_or_default().to_lowercase();
            let list: Vec<Value> = catalog()["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["name"].as_str().unwrap().to_lowercase().contains(&q))
                .cloned()
                .collect();
            (Ok(Value::Array(list)), vec![])
        }
        "update.check" => (Ok(json!([{"id": DEMO, "from": "1.2.0", "to": "1.3.0", "needsConsent": true}])), vec![]),
        "update.apply" => (Ok(json!({})), vec![("plugins.changed", json!({}))]),
        "install.start" => (Ok(consent_request("c-install-1")), vec![]),
        "consent.answer" => (
            Ok(json!({})),
            vec![
                ("plugins.changed", json!({})),
                (
                    "toast",
                    json!({"plugin": STORE_PLUGIN, "pluginName": "Weather", "title": "Installed", "body": "Weather is ready.", "durationMs": 4000}),
                ),
            ],
        ),
        "surface.open" => {
            let inst = s.next_inst;
            s.next_inst += 1;
            let tree = match (p["surface"].as_str(), p["id"].as_str()) {
                (Some("panel"), Some("main")) => {
                    main_tree_with(&s.plugin_settings, s.counter, s.toggle, s.slider, &s.mode, &s.chip, &s.tab)
                }
                (Some("panel"), Some("media")) => media_tree(),
                (Some("gamePageSection"), _) => {
                    simple_tree("Game notes", &format!("Notes for app {}", p["ctx"]["appid"]))
                }
                _ => simple_tree("Demo", "Quick Access tab content"),
            };
            (Ok(json!({"inst": inst, "tree": tree})), vec![])
        }
        "surface.close" => (Ok(json!({})), vec![]),
        "ui.event" => {
            let inst = p["inst"].as_u64().unwrap_or(0);
            let h = p["handler"].as_str().unwrap_or_default();
            let v = p.get("value").cloned().unwrap_or(Value::Null);
            let mut pushes: Pushes = vec![];
            match h {
                "h:1" => {
                    s.counter += 1;
                    pushes.push(tree_push(&s, inst));
                }
                "h:2" => {
                    s.toggle = v.as_bool().unwrap_or(false);
                    pushes.push(tree_push(&s, inst));
                }
                "h:3" => {
                    s.slider = v.as_f64().unwrap_or(0.0);
                    pushes.push(tree_push(&s, inst));
                }
                "h:4" => {
                    s.mode = v.as_str().unwrap_or("a").to_owned();
                    pushes.push(tree_push(&s, inst));
                }
                "h:5" => pushes.push((
                    "dialog.open",
                    json!({"dialogId": "0123456789abcdef0123456789abcdef", "plugin": DEMO, "pluginName": "Demo Notes", "kind": "confirm", "title": "Delete this note?", "body": "It cannot be restored.", "ok": "Delete", "cancel": "Keep"}),
                )),
                "h:6" => pushes.push(("modal.open", json!({"plugin": DEMO, "pluginName": "Demo Notes", "modalId": "m:1", "surface": "panel", "id": "main", "inst": inst, "tree": modal_tree()}))),
                "h:9" => {
                    s.chip = v.as_str().unwrap_or("all").to_owned();
                    pushes.push(tree_push(&s, inst));
                }
                "h:10" => {
                    s.tab = v.as_str().unwrap_or("one").to_owned();
                    pushes.push(tree_push(&s, inst));
                }
                _ => {}
            }
            (Ok(json!({})), pushes)
        }
        "ui.setting" => {
            // As hostd: apply it, then deliver again, with the new value, the tree that shows it.
            let k = p["key"].as_str().unwrap_or_default().to_owned();
            s.plugin_settings.insert(k, p["value"].clone());
            let mut pushes: Pushes = vec![];
            if let (Some("panel"), Some("main"), Some(inst)) =
                (p["surface"].as_str(), p["id"].as_str(), p["inst"].as_u64())
            {
                pushes.push(tree_push(&s, inst));
            }
            (Ok(json!({})), pushes)
        }
        "link.open" => (Ok(json!({"opened": false})), vec![]),
        "dialog.answer" => (Ok(json!({})), vec![("dialog.closed", json!({"dialogId": p["dialogId"]}))]),
        "command.run"
        | "plugin.enable"
        | "plugin.disable"
        | "plugin.uninstall"
        | "safemode.set"
        | "steam.restart"
        | "hardware.release"
        | "hardware.takeControl"
        | "hardware.lease.move"
        | "hardware.confirm.reset"
        | "remote.revoke"
        | "copy.done"
        | "doctor.answer" => (Ok(json!({})), vec![]),
        "overlay.hide" => (Ok(json!({})), vec![("overlay.visibility", json!({"shown": false}))]),
        "overlay.show" => (Ok(json!({})), vec![("overlay.visibility", json!({"shown": true}))]),
        "overlay.toggle" => (Ok(json!({})), vec![]),
        "plugin.rollback" => (Ok(json!({})), vec![]),
        "remote.pair.start" => (
            Ok(json!({"code": "042917", "expiresAt": 4102444800000u64, "fingerprint": vec!["AB"; 32].join(":")})),
            vec![],
        ),
        "remote.devices" => (Ok(json!([])), vec![]),
        "doctor.run" => (Ok(json!({"runId": "r1"})), vec![]),
        "doctor.status" => (
            Ok(
                json!({"state": "waiting", "results": [{"id": "HS1", "status": "pass"}], "step": {"id": "L1-13.d", "say": "Can you move with the D-pad and press A?", "options": [{"value": "yes", "label": "Yes"}, {"value": "no", "label": "No"}]}}),
            ),
            vec![],
        ),
        other => (Err(("EINVAL", format!("unknown op `{other}`"))), vec![]),
    }
}
