// SPDX-License-Identifier: GPL-2.0-or-later
//! Headless tests: egui runs without a window (`Context::run` with a synthetic `RawInput`), so
//! layout, focus and tree rendering are tested without X11 or GL.

use std::path::{Path, PathBuf};

use bathys_proto::manifest::PluginId;
use bathys_proto::ui::Node;
use eframe::egui;
use serde_json::{json, Value};

use crate::app::{App, Config, Pending, Screen};
use crate::args::Args;
use crate::focus::{FocusEngine, FocusKey};
use crate::input::{Action, Button, ButtonEvent, Dir};
use crate::media::Media;
use crate::tree::{render_tree, DeliveredSettings, Env, LocalState, TreeAction};

fn schemas() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fixtures")
}

fn raw(size: egui::Vec2) -> egui::RawInput {
    egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() }
}

/// Draw `tree` for one frame with `actions` applied, returning the actions it emitted.
struct Harness {
    ctx: egui::Context,
    focus: FocusEngine,
    media: Media,
    local: LocalState,
    editing: Option<crate::widgets::Editing>,
    size: egui::Vec2,
    plugin: PluginId,
    /// The drawn tree's expanded settings (as `App` keeps them per instance).
    settings: DeliveredSettings,
    /// What the last frame painted.
    shapes: Vec<egui::epaint::ClippedShape>,
}

impl Harness {
    fn new(size: egui::Vec2, ppp: f32) -> Harness {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        crate::theme::apply_style(&ctx);
        ctx.set_pixels_per_point(ppp);
        // Fonts take effect at the next pass.
        let _ = ctx.run(raw(size), |_| {});
        Harness {
            ctx,
            focus: FocusEngine::new(),
            media: Media::new(None),
            local: LocalState::default(),
            editing: None,
            size,
            plugin: PluginId::new("io.example.demo").unwrap(),
            settings: DeliveredSettings::new(),
            shapes: Vec::new(),
        }
    }

    /// Draw the expanded settings of this delivered tree from now on.
    fn delivered(&mut self, tree: &Value) -> Node {
        let (node, settings) = crate::app::deliver_with_settings("Demo", tree);
        self.settings = settings;
        node
    }

    fn frame(&mut self, tree: &Node, actions: &[Action]) -> Vec<TreeAction> {
        let mut out = Vec::new();
        let instructions = vec![bathys_proto::api::InstructionView {
            id: "battery-report".into(),
            title: "Battery report".into(),
            admin: true,
            steps: vec![bathys_proto::api::StepView {
                text: "Run".into(),
                command: Some("upower --dump".into()),
                url: None,
                sha256: None,
                runs_code: false,
            }],
        }];
        let Harness { ctx, focus, media, local, editing, size, plugin, settings, shapes } = self;
        *shapes = ctx
            .clone()
            .run(raw(*size / ctx.pixels_per_point()), |ctx| {
                media.begin_frame();
                focus.begin_frame(actions);
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let mut env = Env {
                            plugin,
                            scope: "test".into(),
                            focus,
                            media,
                            local,
                            editing,
                            settings: Some(settings),
                            instructions: &instructions,
                            links: true,
                            out: &mut out,
                            now: 1.0,
                            viewport: ctx.screen_rect().size(),
                        };
                        render_tree(ui, tree, &mut env);
                    });
                });
                focus.end_frame();
            })
            .shapes;
        out
    }

    /// Where the last frame painted the text `what` (its top-left), if it did.
    fn painted_at(&self, what: &str) -> Option<egui::Pos2> {
        fn find(shape: &egui::Shape, what: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == what => Some(t.pos),
                egui::Shape::Vec(v) => v.iter().find_map(|x| find(x, what)),
                _ => None,
            }
        }
        self.shapes.iter().find_map(|c| find(&c.shape, what))
    }
}

fn demo_manifest() -> Value {
    json!({
        "manifestVersion": 1, "id": "io.example.demo", "name": "Demo", "version": "1.0.0", "description": "d",
        "authors": ["a"], "license": "MIT", "api": "^1.1",
        "contributes": {"instructions": [{"id": "battery-report", "title": "Battery report", "admin": false, "steps": [{"text": "Run", "command": "upower --dump"}]}]},
        "permissions": ["storage"],
        "settings": [
            {"key": "showPlaytime", "type": "toggle", "label": "Show playtime", "default": true},
            {"key": "fontSize", "type": "slider", "label": "Font size", "min": 10, "max": 24, "step": 1, "default": 14},
            {"key": "mode", "type": "select", "label": "Mode", "options": [{"value": "a", "label": "A"}], "default": "a"},
            {"key": "name", "type": "text", "label": "Name", "default": ""}
        ]
    })
}

fn fake_hash(s: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    format!("{:016x}", h.finish()).repeat(4)
}

/// Turn a plugin tree into the form hostd delivers (§6, §6.2, §6.4): formatted `date`/`number`,
/// `data:` URLs as `data-sha256:` references, `richText` as a sanitised `doc`.
fn to_delivered(v: &mut Value, docs: &[Value], n: &mut usize) {
    let Some(o) = v.as_object_mut() else { return };
    let ty = o.get("type").and_then(Value::as_str).unwrap_or_default().to_owned();
    for k in ["src", "srcFull", "poster"] {
        if let Some(Value::String(s)) = o.get(k) {
            if s.starts_with("data:") {
                let r = format!("data-sha256:{}", fake_hash(s));
                o.insert(k.into(), Value::String(r));
            }
        }
    }
    if let Some(items) = o.get_mut("items").and_then(Value::as_array_mut) {
        for it in items {
            if let Some(io) = it.as_object_mut() {
                for k in ["thumb", "full", "poster"] {
                    if let Some(Value::String(s)) = io.get(k) {
                        if s.starts_with("data:") {
                            let r = format!("data-sha256:{}", fake_hash(s));
                            io.insert(k.into(), Value::String(r));
                        }
                    }
                }
            }
        }
    }
    let had = o.remove("date").is_some() | o.remove("number").is_some();
    o.remove("dateStyle");
    if had {
        let target = match ty.as_str() {
            "text" => "text",
            "listItem" => "description",
            _ => "value",
        };
        let filled = match o.get(target).and_then(Value::as_str) {
            Some(t) => t.replacen("{}", "1,234.5", 1),
            None => "Nov 27, 2026".to_owned(),
        };
        o.insert(target.into(), Value::String(filled));
    }
    if ty == "richText" {
        o.remove("html");
        o.remove("format");
        o.insert("doc".into(), docs[*n % docs.len()].clone());
        *n += 1;
        o.entry("chunk").or_insert(json!(1100));
    }
    if let Some(ch) = o.get_mut("children").and_then(Value::as_array_mut) {
        for c in ch {
            to_delivered(c, docs, n);
        }
    }
}

fn json_files(dir: &Path) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap(),
            )
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Walk every focusable widget with Down and press A, X and Y on each: the tree must survive
/// every interaction and return to a stable focus.
fn exercise(h: &mut Harness, tree: &Node) -> (usize, Vec<TreeAction>) {
    let mut all = Vec::new();
    all.extend(h.frame(tree, &[]));
    all.extend(h.frame(tree, &[]));
    let mut seen = std::collections::HashSet::new();
    for _ in 0..400 {
        let Some(cur) = h.focus.current().cloned() else { break };
        if !seen.insert(cur.clone()) {
            break;
        }
        all.extend(h.frame(tree, &[Action::Activate]));
        all.extend(h.frame(tree, &[Action::Secondary, Action::Options]));
        all.extend(h.frame(tree, &[Action::Move(Dir::Right)]));
        all.extend(h.frame(tree, &[Action::Move(Dir::Left)]));
        // A started text edit is closed again.
        h.editing = None;
        all.extend(h.frame(tree, &[Action::Move(Dir::Down)]));
    }
    (seen.len(), all)
}

#[test]
fn every_shared_valid_fixture_renders_in_plugin_and_delivered_form() {
    let docs: Vec<Value> = json_files(&schemas().join("richtext/valid")).into_iter().map(|(_, v)| v).collect();
    assert!(!docs.is_empty());
    let mut files = json_files(&schemas().join("ui-trees/valid"));
    files.extend(json_files(&schemas().join("ui-trees/sdk-generated")));
    assert!(files.len() >= 20, "expected the shared fixtures, found {}", files.len());
    let mut n = 0;
    let mut total_stops = 0;
    for (size, ppp) in [(egui::vec2(1280.0, 800.0), 1.0), (egui::vec2(1920.0, 1200.0), 1.5)] {
        for (name, v) in &files {
            // As the plugin wrote it (rich text drawn as "Not available here").
            let plugin = Node::from_value(v).unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut h = Harness::new(size, ppp);
            let (stops, _) = exercise(&mut h, &plugin);
            // As hostd delivers it.
            let mut d = v.clone();
            to_delivered(&mut d, &docs, &mut n);
            let delivered = Node::from_delivered(&d).unwrap_or_else(|e| panic!("{name} (delivered): {e}"));
            let mut h = Harness::new(size, ppp);
            let (stops_d, actions) = exercise(&mut h, &delivered);
            total_stops += stops + stops_d;
            // Every emitted event names a handler of the tree.
            let handlers = delivered.handlers_deep();
            for a in &actions {
                if let TreeAction::Event { handler, .. } = a {
                    assert!(handlers.contains(handler), "{name}: event for unknown handler {handler}");
                }
            }
        }
    }
    assert!(total_stops > 100, "fixtures should have many focus stops, got {total_stops}");
}

trait Deep {
    fn handlers_deep(&self) -> Vec<bathys_proto::ui::HandlerId>;
}

impl Deep for Node {
    fn handlers_deep(&self) -> Vec<bathys_proto::ui::HandlerId> {
        bathys_proto::ui::handler_ids(&self.to_value())
    }
}

#[test]
fn richtext_fixture_docs_render() {
    for (name, doc) in json_files(&schemas().join("richtext/valid")) {
        let tree = Node::from_delivered(
            &json!({"type": "panel", "children": [{"type": "richText", "key": "rt", "chunk": 80, "doc": doc}]}),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
        exercise(&mut h, &tree);
        let tree = Node::from_delivered(
            &json!({"type": "panel", "children": [{"type": "richText", "chunk": 1100, "clamp": 2, "doc": doc}]}),
        )
        .unwrap();
        exercise(&mut h, &tree);
    }
}

/// A clip of a centred heading (its block's `align`, §6.4) is drawn centred, as Decky draws it (the VM device test).
#[test]
fn an_aligned_clip_is_drawn_so() {
    let label = "Clip (plays in Steam and in the web UI)";
    let x = |align: Value| {
        let clip = json!({"t": "clip", "sources": [{"url": "https://video.akamai.steamstatic.com/a.webm"}], "poster": "https://shared.akamai.steamstatic.com/a.jpg", "align": align});
        let tree = Node::from_delivered(
            &json!({"type": "panel", "children": [{"type": "richText", "key": "rt", "chunk": 80, "doc": {"v": 1, "blocks": [clip]}}]}),
        )
        .unwrap();
        let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
        h.frame(&tree, &[]);
        h.painted_at(label).expect("the clip's label").x
    };
    assert!(x(json!("center")) > x(json!("left")) + 300.0);
}

/// The richText sanitiser fixtures (§6.4): every `<case>.doc.json` hostd's sanitiser must
/// produce is drawn, chunked and clamped, and walked with every button.
#[test]
fn richtext_sanitise_fixture_docs_render() {
    let dir = schemas().join("richtext/sanitise");
    let docs: Vec<(String, Value)> =
        json_files(&dir).into_iter().filter(|(name, _)| name.ends_with(".doc.json")).collect();
    assert!(docs.len() >= 15, "expected the shared sanitiser fixtures, found {}", docs.len());
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    for (name, doc) in docs {
        for rt in [
            json!({"type": "richText", "key": "rt", "chunk": 80, "doc": doc}),
            json!({"type": "richText", "chunk": 1100, "clamp": 2, "doc": doc}),
        ] {
            let t = Node::from_delivered(&json!({"type": "panel", "children": [rt]}))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let (_, actions) = exercise(&mut h, &t);
            for a in actions {
                assert!(
                    matches!(a, TreeAction::Link(_) | TreeAction::LinkList(_) | TreeAction::Viewer { .. }),
                    "{name}: a rich text only opens links and images: {a:?}"
                );
            }
        }
    }
}

/// The shared delivered trees (§6.4 fixtures): each is drawn as hostd delivers it, expanded
/// settings as controls and bare ones as host lines.
#[test]
fn every_shared_delivered_fixture_renders() {
    let files = json_files(&schemas().join("ui-trees/delivered"));
    assert!(files.len() >= 20, "expected the shared delivered trees, found {}", files.len());
    for (size, ppp) in [(egui::vec2(1280.0, 800.0), 1.0), (egui::vec2(1920.0, 1200.0), 1.5)] {
        for (name, v) in &files {
            Node::from_delivered(v).unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut h = Harness::new(size, ppp);
            let t = h.delivered(v);
            exercise(&mut h, &t);
        }
    }
}

#[test]
fn expanded_settings_are_controls_and_bare_ones_host_lines() {
    let all = std::fs::read_to_string(schemas().join("ui-trees/delivered/settings--all-controls.json")).unwrap();
    let all: Value = serde_json::from_str(&all).unwrap();
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    let t = h.delivered(&all);
    assert_eq!(h.settings.len(), 6);
    assert!(h.settings["sync"].home_only, "{:?}", h.settings["sync"]);
    let setting_stops = |h: &Harness| h.focus.last_items().iter().filter(|i| i.key.0.contains("/s:")).count();
    exercise(&mut h, &t);
    // Six controls; `homeOnly` stays changeable in a host window.
    assert_eq!(setting_stops(&h), 6, "{:?}", h.focus.last_frame());
    // Each control acts on its delivered value.
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    let t = h.delivered(&all);
    h.frame(&t, &[]);
    h.frame(&t, &[]);
    let press = |h: &mut Harness, key: &str, a: Action| {
        let k = h.focus.last_items().iter().find(|i| i.key.0.contains(&format!("/s:{key}@"))).unwrap().key.clone();
        h.focus.focus(k);
        h.frame(&t, &[]);
        h.frame(&t, &[a])
    };
    assert_eq!(
        press(&mut h, "sync", Action::Activate),
        [TreeAction::Setting { key: "sync".into(), value: json!(true) }]
    );
    assert_eq!(
        press(&mut h, "showBadges", Action::Activate),
        [TreeAction::Setting { key: "showBadges".into(), value: json!(false) }]
    );
    assert_eq!(
        press(&mut h, "fontSize", Action::Move(Dir::Right)),
        [TreeAction::Setting { key: "fontSize".into(), value: json!(19) }],
        "the slider steps from the delivered 18"
    );
    let out = press(&mut h, "region", Action::Activate);
    assert!(
        matches!(&out[..], [TreeAction::Select { value, target: crate::tree::SelectTarget::Setting(k), options, .. }] if value == "eu" && k == "region" && options.len() == 3),
        "{out:?}"
    );
    press(&mut h, "nickname", Action::Activate);
    assert_eq!(h.editing.as_ref().map(|e| e.buf.as_str()), Some("Deck"), "a text setting edits its delivered value");
    assert_eq!(h.frame(&t, &[]), [TreeAction::KeyboardWanted]);
    let bare = std::fs::read_to_string(schemas().join("ui-trees/delivered/settings--legacy-bare.json")).unwrap();
    let bare: Value = serde_json::from_str(&bare).unwrap();
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    let t = h.delivered(&bare);
    assert!(h.settings.is_empty());
    let (stops, actions) = exercise(&mut h, &t);
    assert_eq!((stops, setting_stops(&h)), (1, 0), "only the Done button: bare settings are host lines");
    assert!(!actions.iter().any(|a| matches!(a, TreeAction::Setting { .. })), "{actions:?}");
}

/// The shared invalid delivered trees draw the error card, naming the pointer and the code the
/// fixtures expect.
#[test]
fn delivered_invalid_fixtures_draw_the_error_card() {
    let dir = schemas().join("ui-trees/delivered-invalid");
    let exp: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("expectations.json")).unwrap()).unwrap();
    let exp = exp["invalid"].as_object().unwrap();
    let files: Vec<(String, Value)> = json_files(&dir).into_iter().filter(|(n, _)| n != "expectations.json").collect();
    assert_eq!(files.len(), exp.len(), "every invalid tree has an expectation");
    for (name, v) in files {
        let want = &exp[&name];
        let e = Node::from_delivered(&v).err().unwrap_or_else(|| panic!("{name} was accepted"));
        assert_eq!(
            (e.pointer.as_str(), e.kind.code()),
            (want["pointer"].as_str().unwrap(), want["code"].as_str().unwrap()),
            "{name}"
        );
        assert!(e.to_string().contains(&format!("at `{}`", e.pointer)), "{name}: the card names the pointer: {e}");
        let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
        let card = h.delivered(&v);
        assert!(h.settings.is_empty(), "{name}: an error card has no settings");
        assert_eq!(card, Node::from_value(&bathys_proto::ui::error_card("Demo", &e)).unwrap(), "{name}");
        exercise(&mut h, &card);
    }
}

fn tree(v: Value) -> Node {
    Node::from_delivered(&v).unwrap()
}

#[test]
fn down_moves_through_a_column_and_a_activates_the_focused_button() {
    let t = tree(json!({"type": "panel", "children": [
        {"type": "button", "key": "one", "label": "One", "onClick": "h:1"},
        {"type": "button", "key": "two", "label": "Two", "onClick": "h:2"},
        {"type": "toggle", "key": "tg", "label": "T", "value": false, "onChange": "h:3"}
    ]}));
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    h.frame(&t, &[]);
    h.frame(&t, &[]);
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:one")));
    h.frame(&t, &[Action::Move(Dir::Down)]);
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:two")));
    let out = h.frame(&t, &[Action::Activate]);
    assert_eq!(out, vec![TreeAction::Event { handler: "h:2".parse().unwrap(), value: None }]);
    h.frame(&t, &[Action::Move(Dir::Down)]);
    let out = h.frame(&t, &[Action::Activate]);
    assert_eq!(out, vec![TreeAction::Event { handler: "h:3".parse().unwrap(), value: Some(json!(true)) }]);
    // The toggle shows the new value at once (optimistic) and A again turns it back.
    let out = h.frame(&t, &[Action::Activate]);
    assert_eq!(out, vec![TreeAction::Event { handler: "h:3".parse().unwrap(), value: Some(json!(false)) }]);
}

#[test]
fn focus_is_restored_by_key_and_moves_on_when_the_node_goes() {
    let a = tree(json!({"type": "panel", "children": [
        {"type": "button", "key": "a", "label": "A", "onClick": "h:1"},
        {"type": "button", "key": "b", "label": "B", "onClick": "h:2"},
        {"type": "button", "key": "c", "label": "C", "onClick": "h:3"}
    ]}));
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    h.frame(&a, &[]);
    h.frame(&a, &[Action::Move(Dir::Down)]);
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:b")));
    // Re-render with new handler ids and a new node above: focus stays on "b".
    let b = tree(json!({"type": "panel", "children": [
        {"type": "text", "text": "new line"},
        {"type": "button", "key": "z", "label": "Z", "onClick": "h:9"},
        {"type": "button", "key": "a", "label": "A", "onClick": "h:4"},
        {"type": "button", "key": "b", "label": "B", "onClick": "h:5"},
        {"type": "button", "key": "c", "label": "C", "onClick": "h:6"}
    ]}));
    h.frame(&b, &[]);
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:b")));
    let out = h.frame(&b, &[Action::Activate]);
    assert_eq!(
        out,
        vec![TreeAction::Event { handler: "h:5".parse().unwrap(), value: None }],
        "A uses the new tree's handler"
    );
    // "b" disappears: the next node in reading order ("c") gets focus.
    let c = tree(json!({"type": "panel", "children": [
        {"type": "button", "key": "a", "label": "A", "onClick": "h:7"},
        {"type": "button", "key": "c", "label": "C", "onClick": "h:8"}
    ]}));
    h.frame(&c, &[]);
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:c")));
    // The last one disappears: the previous one gets focus.
    let d =
        tree(json!({"type": "panel", "children": [{"type": "button", "key": "a", "label": "A", "onClick": "h:7"}]}));
    h.frame(&d, &[]);
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:a")));
}

#[test]
fn sliders_step_and_tabs_switch_with_lb_rb() {
    let t = tree(json!({"type": "panel", "children": [
        {"type": "tabs", "key": "tabs", "tabs": [{"id": "one", "label": "One"}, {"id": "two", "label": "Two"}, {"id": "three", "label": "Three"}], "value": "one", "onChange": "h:1", "children": [
            {"type": "slider", "key": "sl", "label": "Volume", "min": 0, "max": 1, "step": 0.1, "value": 0.5, "onChange": "h:2"}
        ]}
    ]}));
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    h.frame(&t, &[]);
    h.frame(&t, &[]);
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:tabs")));
    let out = h.frame(&t, &[Action::TabNext]);
    assert_eq!(out, vec![TreeAction::Event { handler: "h:1".parse().unwrap(), value: Some(json!("two")) }]);
    let out = h.frame(&t, &[Action::Move(Dir::Left)]);
    assert_eq!(
        out,
        vec![TreeAction::Event { handler: "h:1".parse().unwrap(), value: Some(json!("one")) }],
        "left on the strip goes back"
    );
    h.frame(&t, &[Action::Move(Dir::Down)]);
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:sl")));
    let out = h.frame(&t, &[Action::Move(Dir::Right)]);
    assert_eq!(
        out,
        vec![TreeAction::Event { handler: "h:2".parse().unwrap(), value: Some(json!(0.6)) }],
        "right adds one step"
    );
    // Held: the repeats (from input.rs) arrive as further moves; each steps again from the shown value.
    let out = h.frame(&t, &[Action::Move(Dir::Right), Action::Move(Dir::Right)]);
    assert_eq!(out.len(), 1, "one event per frame with the newest value: {out:?}");
    // LB inside the tab content switches this tabs node.
    let out = h.frame(&t, &[Action::TabPrev]);
    assert!(matches!(&out[..], [TreeAction::Event { value: Some(v), .. }] if v == &json!("three")), "{out:?}");
    // Focus stayed on the slider (left/right never left it).
    assert_eq!(h.focus.current(), Some(&FocusKey::new("test/k:sl")));
}

#[test]
fn details_actions_and_select_open_host_dialogs() {
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    let t = h.delivered(&json!({"type": "panel", "children": [
        {"type": "listItem", "key": "li", "label": "Row", "onClick": "h:1", "actions": {"secondary": {"label": "Pin", "handler": "h:2"}, "options": {"label": "More", "handler": "h:3"}}},
        {"type": "button", "key": "b", "label": "B", "onClick": "h:4", "details": {"title": "About", "body": "Text"}},
        {"type": "select", "key": "s", "label": "Sort", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}], "value": "a", "onChange": "h:5"},
        {"type": "instructions", "id": "battery-report"},
        {"type": "setting", "key": "showPlaytime", "label": "Show playtime", "control": "toggle", "value": true}
    ]}));
    h.frame(&t, &[]);
    h.frame(&t, &[]);
    let out = h.frame(&t, &[Action::Secondary]);
    assert_eq!(out, vec![TreeAction::Event { handler: "h:2".parse().unwrap(), value: None }]);
    let out = h.frame(&t, &[Action::Options]);
    assert_eq!(out, vec![TreeAction::Event { handler: "h:3".parse().unwrap(), value: None }]);
    assert_eq!(h.focus.legend().unwrap().x.as_deref(), Some("Pin"));
    h.frame(&t, &[Action::Move(Dir::Down)]);
    let out = h.frame(&t, &[Action::Options]);
    assert!(matches!(&out[..], [TreeAction::Details(d)] if d.title == "About"), "{out:?}");
    assert_eq!(h.focus.legend().unwrap().y.as_deref(), Some("Details"));
    h.frame(&t, &[Action::Move(Dir::Down)]);
    let out = h.frame(&t, &[Action::Activate]);
    assert!(matches!(&out[..], [TreeAction::Select { value, .. }] if value == "a"), "{out:?}");
    h.frame(&t, &[Action::Move(Dir::Down)]);
    let out = h.frame(&t, &[Action::Activate]);
    assert_eq!(out, vec![TreeAction::Instructions { id: "battery-report".into(), steps: vec![] }]);
    h.frame(&t, &[Action::Move(Dir::Down)]);
    let out = h.frame(&t, &[Action::Activate]);
    assert_eq!(
        out,
        vec![TreeAction::Setting { key: "showPlaytime".into(), value: json!(false) }],
        "delivered on, A turns it off"
    );
}

#[test]
fn readable_stops_have_no_a_legend_and_collapsible_sections_hide_children() {
    let t = tree(json!({"type": "panel", "children": [
        {"type": "text", "key": "t", "text": "Read me", "focusStop": true},
        {"type": "section", "key": "sec", "title": "More", "collapsible": true, "defaultOpen": false, "onToggle": "h:1", "children": [
            {"type": "button", "key": "inner", "label": "Inner", "onClick": "h:2"}
        ]}
    ]}));
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
    h.frame(&t, &[]);
    h.frame(&t, &[]);
    assert_eq!(h.focus.legend().unwrap().a, None);
    assert!(
        !h.focus.last_frame().iter().any(|(k, _)| k.0.contains("inner")),
        "a closed section's children are not focusable"
    );
    h.frame(&t, &[Action::Move(Dir::Down)]);
    let out = h.frame(&t, &[Action::Activate]);
    assert_eq!(out, vec![TreeAction::Event { handler: "h:1".parse().unwrap(), value: Some(json!(true)) }]);
    h.frame(&t, &[]);
    assert!(h.focus.last_frame().iter().any(|(k, _)| k.0.contains("inner")));
}

#[test]
fn layout_scales_to_both_target_screens() {
    for (px, ppp) in [(egui::vec2(1280.0, 800.0), 1.0f32), (egui::vec2(1920.0, 1200.0), 1.5)] {
        assert_eq!(crate::theme::scale_for(px), ppp);
        let t = tree(
            json!({"type": "panel", "children": [{"type": "button", "key": "b", "label": "Wide enough", "onClick": "h:1"}]}),
        );
        let mut h = Harness::new(px, ppp);
        h.frame(&t, &[]);
        h.frame(&t, &[]);
        let r = h.focus.current_rect().unwrap();
        // Buttons are at least one control tall in logical points; in pixels that scales.
        assert!(r.height() >= crate::theme::size::CONTROL - 0.5, "{r:?}");
        assert!(r.height() * ppp >= crate::theme::size::CONTROL * ppp - 1.0);
        assert!(r.max.x <= px.x / ppp, "fits in the logical width");
    }
}

// ---------------------------------------------------------------------------------------------
// The app, headless (no hostd: requests are recorded in `sent`)
// ---------------------------------------------------------------------------------------------

fn app(tester: bool) -> (App, egui::Context) {
    let dir = std::env::temp_dir();
    let cfg = Config {
        args: Args { tester, ..Args::default() },
        paths: bathys_proto::Paths::under(&dir),
        home_dir: None,
        home_appid: None,
    };
    let mut a = App::new(cfg, None, None, None);
    let ctx = egui::Context::default();
    a.setup(&ctx);
    (a, ctx)
}

fn frame(a: &mut App, ctx: &egui::Context, presses: &[Button]) {
    for b in presses {
        a.input.push(ButtonEvent::Pressed(*b));
        a.input.push(ButtonEvent::Released(*b));
    }
    let _ = ctx.run(raw(egui::vec2(1280.0, 800.0)), |ctx| a.frame(ctx));
}

fn plugins_json() -> Value {
    json!([{
        "id": "io.example.demo", "name": "Demo", "version": "1.0.0", "enabled": true, "state": "stopped",
        "robustness": "outsideSteam", "source": "catalog",
        "contributes": {"panels": [{"id": "main", "title": "Main"}]},
        "permissions": [], "granted": [],
        "surfaces": [{"surface": "panel", "id": "main", "title": "Main", "status": "works"}], "lateReplies": 0
    }])
}

#[test]
fn app_opens_a_plugin_page_and_its_panel_and_goes_back() {
    let (mut a, ctx) = app(false);
    a.conn = crate::app::Conn::Up(bathys_proto::api::HelloResult {
        host_version: "t".into(),
        api: "1.1.0".into(),
        trusted: true,
    });
    a.on_response(Pending::PluginsList, Ok(plugins_json()));
    for _ in 0..3 {
        frame(&mut a, &ctx, &[]);
    }
    assert_eq!(a.focus.current(), Some(&FocusKey::new("rail:Plugins")));
    frame(&mut a, &ctx, &[Button::Dir(Dir::Right)]);
    assert_eq!(a.focus.current(), Some(&FocusKey::new("plug:io.example.demo")));
    frame(&mut a, &ctx, &[Button::A]);
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    assert!(matches!(a.screen(), Screen::Plugin(_)));
    assert!(
        a.sent.iter().any(|(op, p)| op == "surface.open"
            && p["surface"] == "panel"
            && p["id"] == "main"
            && p["ctx"] == json!({})),
        "{:?}",
        a.sent
    );
    assert!(
        a.focus.current().is_some_and(|k| k.0.starts_with("ptabs:")),
        "focus moves into the page: {:?}",
        a.focus.current()
    );
    // B goes back, with focus where it was.
    frame(&mut a, &ctx, &[Button::B]);
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    assert!(matches!(a.screen(), Screen::Section(_)));
    assert_eq!(a.focus.current(), Some(&FocusKey::new("plug:io.example.demo")));
    // The page's instance is closed only once it was open (no inst here: nothing to close).
    assert!(!a.sent.iter().any(|(op, _)| op == "surface.close"));
}

#[test]
fn consent_ignores_input_for_a_second_and_allow_needs_focus_first() {
    let (mut a, ctx) = app(false);
    a.conn = crate::app::Conn::Up(bathys_proto::api::HelloResult {
        host_version: "t".into(),
        api: "1.1.0".into(),
        trusted: true,
    });
    let req: bathys_proto::api::ConsentRequest = serde_json::from_value(json!({
        "consentId": "c1",
        "plugin": {"id": "io.example.demo", "name": "Demo", "version": "1.0.0", "description": "d", "authors": ["a"]},
        "source": "catalog", "robustness": "outsideSteam", "permissions": ["storage"], "network": [],
        "media": {"images": [], "video": [], "groups": {}}, "events": [], "background": false, "launchOptions": null,
        "homeRead": [], "envRead": [], "userUnits": [], "systemRead": [], "hardware": [], "instructions": [],
        "backend": false, "programs": [], "actions": [], "steamWrites": [], "routes": [], "lines": [], "replacesSource": false
    }))
    .unwrap();
    frame(&mut a, &ctx, &[]);
    a.add_consent(req);
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    assert_eq!(a.focus.current(), Some(&FocusKey::new("consent:c1:deny")), "focus starts on Don't allow");
    // A and B in the first second do nothing.
    frame(&mut a, &ctx, &[Button::A]);
    frame(&mut a, &ctx, &[Button::B]);
    assert!(!a.sent.iter().any(|(op, _)| op == "consent.answer"));
    a.start -= std::time::Duration::from_millis(1100);
    frame(&mut a, &ctx, &[Button::Dir(Dir::Right)]);
    assert_eq!(a.focus.current(), Some(&FocusKey::new("consent:c1:allow")));
    frame(&mut a, &ctx, &[Button::A]);
    let ans: Vec<_> = a.sent.iter().filter(|(op, _)| op == "consent.answer").collect();
    assert_eq!(ans.len(), 1);
    assert_eq!(ans[0].1, json!({"consentId": "c1", "accept": true}));
    assert!(a.consents.is_empty());
}

#[test]
fn hostd_dialogs_answer_and_b_cancels() {
    let (mut a, ctx) = app(false);
    frame(&mut a, &ctx, &[]);
    let push = |a: &mut App, id: &str, extra: Value| {
        let mut p = json!({"dialogId": id, "plugin": "io.example.demo", "pluginName": "Demo", "kind": "confirm", "title": "Sure?", "body": "Really."});
        if let (Value::Object(m), Value::Object(e)) = (&mut p, extra) {
            m.extend(e);
        }
        a.on_push(bathys_proto::api::Push { ev: "dialog.open".into(), p });
    };
    push(&mut a, &"a".repeat(32), json!({}));
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[Button::A]);
    assert!(
        a.sent.iter().any(|(op, p)| op == "dialog.answer" && p == &json!({"dialogId": "a".repeat(32), "value": true})),
        "{:?}",
        a.sent
    );
    push(&mut a, &"b".repeat(32), json!({"destructive": true}));
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    assert!(a.focus.current().unwrap().0.ends_with(":cancel"), "destructive confirms focus Cancel");
    frame(&mut a, &ctx, &[Button::B]);
    assert!(a
        .sent
        .iter()
        .any(|(op, p)| op == "dialog.answer" && p == &json!({"dialogId": "b".repeat(32), "value": false})));
    // A hardware confirm ignores input for 1 s.
    push(&mut a, &"c".repeat(32), json!({"kind": "hardware", "knob": "fan"}));
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[Button::B]);
    assert!(!a.sent.iter().any(|(op, p)| op == "dialog.answer" && p["dialogId"] == json!("c".repeat(32))));
}

/// A health change asks for the plugin list again: its surfaces' status follows the layers and Steam points (the VM
/// device test: chips stayed "Paused" after the points were fine).
#[test]
fn a_health_change_refetches_surface_status() {
    let (mut a, _ctx) = app(false);
    a.on_push(bathys_proto::api::Push { ev: "health.changed".into(), p: json!({}) });
    let ops: Vec<_> = a.sent.iter().map(|(op, _)| op.as_str()).collect();
    assert_eq!(ops, ["health", "settings.get", "plugins.list"]);
}

/// Before Phase D is served: an action dialog (Home's approval prompt, §12) is not shown, a route
/// is listed as a page in Steam (§7.3), and an update names the Phase D consent fields.
#[test]
fn phase_d_action_dialogs_routes_and_consent_fields() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    let mut list = plugins_json();
    list[0]["surfaces"] = json!([{"surface": "route", "id": "big", "title": "Big", "status": "paused"}]);
    a.on_response(Pending::PluginsList, Ok(list));
    let p = json!({"dialogId": "d".repeat(32), "plugin": "io.example.demo", "pluginName": "Demo", "kind": "action",
                   "title": "Allow?", "prompt": [{"id": "approval.password", "values": {}}]});
    a.on_push(bathys_proto::api::Push { ev: "dialog.open".into(), p });
    assert_eq!((a.dialogs.len(), a.prompts.len()), (0, 1), "Home's approval prompt, not a dialog");
    a.prompts.clear();
    let mut req = serde_json::to_value(consent("c1")).unwrap();
    req["update"] = json!({"from": "0.9.0", "addedPermissions": [], "changed": ["backend", "programs", "actions", "steamWrites", "routes"]});
    a.add_consent(serde_json::from_value(req).unwrap());
    frame(&mut a, &ctx, &[]);
    let text = frame_text(&mut a, &ctx);
    assert!(text.contains("Page in Steam “Big”: "), "{text}");
    let words = "a background program, programs it starts, admin actions, changes in Steam, pages in Steam.";
    assert!(text.contains(&format!("Changed: {words}")), "{text}");
}

fn action_push(a: &mut App, id: &str, prompt: Value) {
    let p = json!({"dialogId": id, "plugin": "io.example.demo", "pluginName": "Demo", "kind": "action",
                   "title": "Allow an admin action?", "prompt": prompt});
    a.on_push(bathys_proto::api::Push { ev: "dialog.open".into(), p });
}

fn press(a: &mut App, ctx: &egui::Context, key: &str) {
    a.focus.focus(FocusKey::new(key));
    frame(a, ctx, &[Button::A]);
}

/// The approval prompt (§12): its lines in order, focus on "Don't allow", input ignored for 1 s,
/// the password typed on Home's own keys (pad and touch), Allow impossible without one, and the
/// password sent nowhere but `dialog.answer`.
#[test]
fn approval_prompt_types_the_password_on_its_own_keys_and_answers() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    let id = "e".repeat(32);
    let prompt = json!([
        {"id": "source.local", "values": {"sha256": "ab".repeat(32)}},
        {"id": "approval.admin", "values": {"action": "Turn on automatic clock setting: set-ntp true"}},
        {"id": "approval.password", "values": {}},
        {"id": "approval.everyone", "values": {}},
    ]);
    action_push(&mut a, &id, prompt);
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    let key = |n: &str| format!("act:{id}:{n}");
    assert_eq!(a.focus.current(), Some(&FocusKey::new(key("deny"))));
    let text = frame_text(&mut a, &ctx);
    let order = [
        "“Demo” · io.example.demo",
        "From a file, not from the catalog.",
        "Runs as admin on this device: Turn on automatic clock setting: set-ntp true",
        "Enter your password to allow it (admins only)",
        "Type it with the keys below",
        "No password yet? Set one in Desktop Mode first",
        "Also allow it for everyone else on this device",
    ];
    let at: Vec<usize> = order.iter().map(|t| text.find(t).unwrap_or_else(|| panic!("{t} in {text}"))).collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "{text}");
    // Input is ignored for 1 s: B and keys do nothing.
    press(&mut a, &ctx, &key("k1:0"));
    frame(&mut a, &ctx, &[Button::B]);
    assert!(a.prompts[0].password.is_empty() && a.sent.is_empty(), "{:?}", a.sent);
    a.start -= std::time::Duration::from_millis(1100);
    // Without a password, Allow is no stop and answers nothing.
    frame(&mut a, &ctx, &[]);
    assert!(!a.focus.last_items().iter().any(|i| i.key.0 == key("allow")));
    a.answer_prompt(true);
    assert!(a.sent.is_empty());
    // Pad: q, Shift, 7 (&) twice, Delete, 3 (#), Shift; touch: a.
    for n in ["k1:0", "shift", "k0:6", "k0:6", "back", "k0:2", "shift"] {
        press(&mut a, &ctx, &key(n));
    }
    frame(&mut a, &ctx, &[]);
    let r = a.focus.last_items().iter().find(|i| i.key.0 == key("k2:0")).unwrap().rect;
    let click = |pressed| egui::Event::PointerButton {
        pos: r.center(),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let _ =
        frame_events(&mut a, &ctx, egui::vec2(1280.0, 800.0), vec![egui::Event::PointerMoved(r.center()), click(true)]);
    let _ = frame_events(&mut a, &ctx, egui::vec2(1280.0, 800.0), vec![click(false)]);
    assert_eq!(a.prompts[0].password.as_str(), "q&#a");
    // Typed text and pastes from outside never reach the field.
    let typed = vec![egui::Event::Text("zz".into()), egui::Event::Paste("zz".into())];
    let _ = frame_events(&mut a, &ctx, egui::vec2(1280.0, 800.0), typed);
    assert_eq!(a.prompts[0].password.as_str(), "q&#a");
    assert!(frame_text(&mut a, &ctx).contains("••••") && !frame_text(&mut a, &ctx).contains("q&#a"));
    press(&mut a, &ctx, &key("everyone"));
    press(&mut a, &ctx, &key("allow"));
    assert_eq!(
        a.sent,
        [("dialog.answer".to_owned(), json!({"dialogId": id, "value": {"password": "q&#a", "everyone": true}}))]
    );
    assert!(a.prompts.is_empty());
}

/// "Don't allow", B and `dialog.closed` close the prompt with its password; only the first
/// prompt is shown, and the next starts its own 1 s; the overlay never shows one.
#[test]
fn approval_prompt_declines_closes_and_is_home_only() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    let prompt =
        json!([{"id": "approval.admin", "values": {"action": "x"}}, {"id": "approval.password", "values": {}}]);
    let (one, two, three) = ("1".repeat(32), "2".repeat(32), "3".repeat(32));
    for id in [&one, &two, &three] {
        action_push(&mut a, id, prompt.clone());
    }
    frame(&mut a, &ctx, &[]);
    a.start -= std::time::Duration::from_millis(1100);
    press(&mut a, &ctx, &format!("act:{one}:k1:0"));
    assert_eq!(a.prompts[0].password.as_str(), "q");
    frame(&mut a, &ctx, &[Button::B]);
    assert_eq!(a.sent, [("dialog.answer".to_owned(), json!({"dialogId": one, "value": null}))]);
    assert_eq!(a.prompts[0].d.dialog_id, two);
    assert!(a.input_delayed(), "the next prompt ignores input for 1 s");
    a.start -= std::time::Duration::from_millis(1100);
    frame(&mut a, &ctx, &[]);
    press(&mut a, &ctx, &format!("act:{two}:k1:1"));
    a.on_push(bathys_proto::api::Push { ev: "dialog.closed".into(), p: json!({"dialogId": two}) });
    assert_eq!(a.prompts.len(), 1);
    assert!(a.prompts[0].password.is_empty());
    a.start -= std::time::Duration::from_millis(1100);
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[Button::A]);
    assert_eq!(
        a.sent[1],
        ("dialog.answer".to_owned(), json!({"dialogId": three, "value": null})),
        "focus starts on Don't allow"
    );
    assert_eq!(a.sent.len(), 2);
    let cfg = Config {
        args: Args { mode: crate::args::Mode::Overlay, ..Args::default() },
        paths: bathys_proto::Paths::under(&std::env::temp_dir()),
        home_dir: None,
        home_appid: None,
    };
    let mut o = App::new(cfg, None, None, None);
    action_push(&mut o, &one, prompt);
    assert!(o.prompts.is_empty() && o.dialogs.is_empty());
}

/// A plugin's text field being typed in when the approval prompt opens stops taking text: keys,
/// typed text and pastes reach neither the plugin nor the password, and the prompt's heading is
/// the host's own, not the plugin's title (§12).
#[test]
fn approval_prompt_ends_plugin_typing_and_keeps_its_own_heading() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    frame(&mut a, &ctx, &[]);
    let tree = json!({"type": "panel", "title": "Notes", "children": [
        {"type": "textField", "key": "note", "label": "Note", "value": "", "onChange": "h:8", "onSubmit": "h:9"}]});
    let p = json!({"plugin": "io.example.demo", "pluginName": "Demo", "modalId": "m:1", "surface": "panel",
                   "id": "main", "inst": 7, "tree": tree});
    a.on_push(bathys_proto::api::Push { ev: "modal.open".into(), p });
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    let field = a.focus.last_items().iter().find(|i| i.key.0.contains("note")).unwrap().key.0.clone();
    press(&mut a, &ctx, &field);
    frame(&mut a, &ctx, &[]);
    assert!(a.editing.is_some() && ctx.wants_keyboard_input());
    a.sent.clear();
    let id = "f".repeat(32);
    let p = json!({"dialogId": id, "plugin": "io.example.demo", "pluginName": "Demo", "kind": "action",
                   "title": "Bathysphere update needs your password",
                   "prompt": [{"id": "approval.admin", "values": {"action": "Clock\non"}}]});
    a.on_push(bathys_proto::api::Push { ev: "dialog.open".into(), p });
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let typed = || {
        vec![
            egui::Event::Text("hunter2".into()),
            egui::Event::Paste("x".into()),
            key(egui::Key::H, true),
            key(egui::Key::Delete, true),
            key(egui::Key::Delete, false),
        ]
    };
    for _ in 0..3 {
        let _ = frame_events(&mut a, &ctx, egui::vec2(1280.0, 800.0), typed());
        a.start -= std::time::Duration::from_millis(1100);
    }
    let text = frame_text(&mut a, &ctx);
    assert!(a.sent.is_empty(), "{:?}", a.sent);
    assert!(a.editing.is_none() && !ctx.wants_keyboard_input());
    assert!(a.prompts[0].password.is_empty());
    assert!(text.contains("Allow an admin action?") && !text.contains("Bathysphere update"), "{text}");
    assert!(text.contains("Runs as admin on this device: Clock\\u{a}on"), "{text}");
}

/// Keys and focus moves on the approval keyboard are never logged, not even in the frame after
/// `dialog.closed`, where focus is still on the last key (§12).
#[test]
fn approval_prompt_keys_and_focus_are_not_logged() {
    #[derive(Clone, Default)]
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let log = Log::default();
    let w = log.clone();
    let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::DEBUG).with_writer(move || w.clone()).finish();
    tracing::subscriber::with_default(sub, || {
        let (mut a, ctx) = app(false);
        trusted(&mut a);
        let id = "9".repeat(32);
        action_push(&mut a, &id, json!([{"id": "approval.admin", "values": {"action": "x"}}]));
        frame(&mut a, &ctx, &[]);
        a.start -= std::time::Duration::from_millis(1100);
        let right = |pressed| egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        press(&mut a, &ctx, &format!("act:{id}:k1:0"));
        let _ = frame_events(&mut a, &ctx, egui::vec2(1280.0, 800.0), vec![right(true), right(false)]);
        a.on_push(bathys_proto::api::Push { ev: "dialog.closed".into(), p: json!({"dialogId": id}) });
        let _ = frame_events(&mut a, &ctx, egui::vec2(1280.0, 800.0), vec![right(true), right(false)]);
        assert!(a.prompts.is_empty());
    });
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(!text.contains("act:") && !text.contains("key "), "{text}");
}

/// A plugin's page lists its approvals with their runs, revokes one or all and reads the list
/// again; without the helper (ENOTSUP) it shows nothing and no error.
#[test]
fn plugin_page_lists_and_revokes_approvals() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    a.on_response(Pending::PluginsList, Ok(plugins_json()));
    a.open_plugin(&demo());
    a.plugin_tab.insert(demo(), crate::app::PluginTab::About);
    assert!(a.sent.iter().any(|s| *s == ("actions.list".to_owned(), json!({"plugin": "io.example.demo"}))));
    a.on_response(
        Pending::Approvals(demo()),
        Err(bathys_proto::rpc::RpcError::new(bathys_proto::rpc::ErrorCode::Enotsup, "no helper")),
    );
    assert!(a.toasts.is_empty() && !frame_text(&mut a, &ctx).contains("Admin actions"));
    let list = json!([{"plugin": "io.example.demo", "action": "ntp-on", "title": "Clock on", "type": "time.ntp-on",
        "description": "Turns on automatic clock setting", "everyone": true, "approvedAt": 0,
        "runs": [{"at": 0, "outcome": "ran", "code": 0}, {"at": 0, "outcome": "failed", "code": 3}]}]);
    a.on_response(Pending::Approvals(demo()), Ok(list));
    let text = frame_text(&mut a, &ctx);
    for t in [
        "Admin actions you approved",
        "Clock on",
        "Turns on automatic clock setting",
        "for everyone on this device",
        ": ran, exit code 0",
        ": failed, exit code 3",
    ] {
        assert!(text.contains(t), "{t} in {text}");
    }
    a.sent.clear();
    press(&mut a, &ctx, "forget:io.example.demo:ntp-on");
    press(&mut a, &ctx, "forget:io.example.demo");
    let plugin = json!({"plugin": "io.example.demo"});
    let forget = |p: &Value| ("actions.forget".to_owned(), p.clone());
    assert_eq!(a.sent, [forget(&json!({"plugin": "io.example.demo", "action": "ntp-on"})), forget(&plugin)]);
    a.on_response(Pending::Action("Revoking".into(), crate::app::Refresh::Approvals), Ok(json!({})));
    assert_eq!(a.sent.last(), Some(&("actions.list".to_owned(), plugin)));
}

#[test]
fn back_at_the_root_hides_the_overlay() {
    let dir = std::env::temp_dir();
    let cfg = Config {
        args: Args { mode: crate::args::Mode::Overlay, ..Args::default() },
        paths: bathys_proto::Paths::under(&dir),
        home_dir: None,
        home_appid: None,
    };
    let mut a = App::new(cfg, None, None, None);
    let ctx = egui::Context::default();
    a.setup(&ctx);
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[Button::B]);
    assert!(a.sent.iter().any(|(op, _)| op == "overlay.hide"));
    assert_eq!(a.want_shown, Some(false));
}

#[test]
fn tester_screen_runs_the_doctor_with_consent_flags() {
    let (mut a, ctx) = app(true);
    a.conn = crate::app::Conn::Up(bathys_proto::api::HelloResult {
        host_version: "t".into(),
        api: "1.1.0".into(),
        trusted: true,
    });
    for _ in 0..3 {
        frame(&mut a, &ctx, &[]);
    }
    assert!(matches!(a.screen(), Screen::Section(crate::app::Section::Tester)));
    // Find the Run button and press it.
    for _ in 0..40 {
        if a.focus.current().is_some_and(|k| k.0 == "tester:run") {
            break;
        }
        frame(&mut a, &ctx, &[Button::Dir(Dir::Down)]);
        if a.focus.current().is_some_and(|k| k.0.starts_with("rail:")) {
            frame(&mut a, &ctx, &[Button::Dir(Dir::Right)]);
        }
    }
    assert_eq!(a.focus.current(), Some(&FocusKey::new("tester:run")));
    frame(&mut a, &ctx, &[Button::A]);
    let run = a.sent.iter().find(|(op, _)| op == "doctor.run").expect("doctor.run sent");
    for f in bathys_proto::doctor::REQUIRED_CONSENT_FLAGS {
        assert_eq!(run.1["consent"][f], json!(false), "{f}");
    }
    assert!(a.input.presses > 0);
}

fn trusted(a: &mut App) {
    a.conn = crate::app::Conn::Up(bathys_proto::api::HelloResult {
        host_version: "t".into(),
        api: "1.1.0".into(),
        trusted: true,
    });
}

fn consent(id: &str) -> bathys_proto::api::ConsentRequest {
    serde_json::from_value(json!({
        "consentId": id,
        "plugin": {"id": "io.example.demo", "name": "Demo", "version": "1.0.0", "description": "d", "authors": ["a"]},
        "source": "catalog", "robustness": "outsideSteam", "permissions": ["storage"], "network": [],
        "media": {"images": [], "video": [], "groups": {}}, "events": [], "background": false, "launchOptions": null,
        "homeRead": [], "envRead": [], "userUnits": [], "systemRead": [], "hardware": [], "instructions": [],
        "backend": false, "programs": [], "actions": [], "steamWrites": [], "routes": [], "lines": [], "replacesSource": false
    }))
    .unwrap()
}

/// The prompt draws hostd's lines (§4.1) and none of its own words: every value escaped, and
/// `keep.data` as the data toggle with its FAQ's words on leaving it off.
#[test]
fn consent_draws_the_lines() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    let mut req = serde_json::to_value(consent("c3")).unwrap();
    req["source"] = json!("file");
    req["sha256"] = json!("ab".repeat(32));
    req["replacesSource"] = json!(true);
    req["lines"] = json!([
        {"id": "source.local", "values": {"sha256": "ab".repeat(32)}},
        {"id": "prompt.can", "values": {"plugin": "Demo"}},
        {"id": "network.when", "values": {"hosts": ["sync.example.com"], "setting": "Sync\u{202e}"}},
        {"id": "steam.writes.background", "values": {"changes": ["Change the resolution a game runs at"]}},
        {"id": "routes", "values": {"pages": ["Board", "Notes"]}},
        {"id": "keep.data", "values": {}}
    ]);
    a.add_consent(serde_json::from_value(req).unwrap());
    frame(&mut a, &ctx, &[]);
    let text = frame_text(&mut a, &ctx);
    for want in [
        format!("From a file, not from the catalog. Fingerprint: {}", "ab".repeat(32)),
        "Demo can:".into(),
        "Connect only while “Sync\\u{202e}” is on: sync.example.com".into(),
        "Make these changes in Steam while its panel is closed: Change the resolution a game runs at".into(),
        "Add these pages to Steam: Board, Notes".into(),
        "Keep this plugin's data, approvals and hardware rules\n".into(),
        "Left off, the new copy starts fresh and can't read anything the old copy saved.".into(),
    ] {
        assert!(text.contains(&want), "missing {want:?} in {text}");
    }
    assert!(!text.contains("Local package") && !text.contains("It can"), "{text}");
}

/// Right and A in the same frame (two presses queued together) do not allow: focus has to be on
/// "Allow" before the frame in which A arrives (§4).
#[test]
fn consent_move_and_a_in_one_frame_does_not_allow() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    frame(&mut a, &ctx, &[]);
    a.add_consent(consent("c2"));
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    a.start -= std::time::Duration::from_millis(1100);
    frame(&mut a, &ctx, &[Button::Dir(Dir::Right), Button::A]);
    assert_eq!(a.focus.current(), Some(&FocusKey::new("consent:c2:allow")));
    assert!(!a.sent.iter().any(|(op, _)| op == "consent.answer"), "{:?}", a.sent);
    // A in the next frame, with focus already on Allow, allows.
    frame(&mut a, &ctx, &[Button::A]);
    let ans: Vec<_> = a.sent.iter().filter(|(op, _)| op == "consent.answer").collect();
    assert_eq!(ans.len(), 1);
    assert_eq!(ans[0].1, json!({"consentId": "c2", "accept": true}));
}

/// After a reconnect (hostd restarted), prompts of the previous hostd are dropped; hostd's
/// consent.pending brings back the live ones, each with a fresh input delay.
#[test]
fn reconnect_drops_stale_consent_prompts() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    frame(&mut a, &ctx, &[]);
    a.add_consent(consent("old"));
    frame(&mut a, &ctx, &[]);
    assert_eq!(a.consents.len(), 1);
    a.on_net(&ctx, crate::client::NetEvent::Disconnected("gone".into()));
    a.on_net(
        &ctx,
        crate::client::NetEvent::Connected(bathys_proto::api::HelloResult {
            host_version: "t".into(),
            api: "1.1.0".into(),
            trusted: true,
        }),
    );
    assert!(a.consents.is_empty(), "the stale prompt is gone");
    assert!(a.sent.iter().any(|(op, _)| op == "consent.pending"), "the live ones are asked for");
    a.start -= std::time::Duration::from_millis(5000);
    frame(&mut a, &ctx, &[]);
    a.on_response(Pending::ConsentPending, Ok(json!([serde_json::to_value(consent("live")).unwrap()])));
    frame(&mut a, &ctx, &[]);
    frame(&mut a, &ctx, &[]);
    assert_eq!(a.focus.current(), Some(&FocusKey::new("consent:live:deny")));
    frame(&mut a, &ctx, &[Button::B]);
    assert!(!a.sent.iter().any(|(op, _)| op == "consent.answer"), "a re-listed prompt ignores input for 1 s again");
}

/// An overlay whose hostd went away hides at once and quits (hostd owns it, §4); Home keeps
/// trying, because Steam started it.
#[test]
fn overlay_hides_and_quits_when_hostd_is_gone_home_keeps_retrying() {
    for mode in [crate::args::Mode::Overlay, crate::args::Mode::Home] {
        let dir = std::env::temp_dir();
        let cfg = Config {
            args: Args { mode, ..Args::default() },
            paths: bathys_proto::Paths::under(&dir),
            home_dir: None,
            home_appid: None,
        };
        let mut a = App::new(cfg, None, None, None);
        let ctx = egui::Context::default();
        a.setup(&ctx);
        frame(&mut a, &ctx, &[]);
        trusted(&mut a);
        a.on_net(
            &ctx,
            crate::client::NetEvent::Connected(bathys_proto::api::HelloResult {
                host_version: "t".into(),
                api: "1.1.0".into(),
                trusted: true,
            }),
        );
        a.want_shown = None;
        frame(&mut a, &ctx, &[]);
        a.on_net(&ctx, crate::client::NetEvent::Disconnected("connection reset".into()));
        frame(&mut a, &ctx, &[]);
        assert!(!a.should_quit(), "{mode:?}: not at once");
        if mode == crate::args::Mode::Overlay {
            assert_eq!(a.want_shown, Some(false), "the overlay hides at once");
        } else {
            assert_eq!(a.want_shown, None);
        }
        a.start -= std::time::Duration::from_secs_f64(crate::app::HOSTD_GONE_SECS + 0.1);
        frame(&mut a, &ctx, &[]);
        assert_eq!(a.should_quit(), mode == crate::args::Mode::Overlay, "{mode:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// Busy bars in pushes, toast durations, copy.done, plugins.list fields, health, the Key test
// ---------------------------------------------------------------------------------------------

/// Draw one frame with these egui events and return the output.
fn frame_events(a: &mut App, ctx: &egui::Context, size: egui::Vec2, events: Vec<egui::Event>) -> egui::FullOutput {
    let mut r = raw(size);
    r.events = events;
    ctx.run(r, |ctx| a.frame(ctx))
}

/// Every piece of text a frame painted (a tall window, so long screens are drawn whole).
fn frame_text(a: &mut App, ctx: &egui::Context) -> String {
    fn walk(shape: &egui::Shape, s: &mut String) {
        match shape {
            egui::Shape::Text(t) => {
                s.push_str(t.galley.text());
                s.push('\n');
            }
            egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, s)),
            _ => {}
        }
    }
    let out = frame_events(a, ctx, egui::vec2(1280.0, 6000.0), Vec::new());
    let mut s = String::new();
    out.shapes.iter().for_each(|c| walk(&c.shape, &mut s));
    s
}

fn demo() -> PluginId {
    PluginId::new("io.example.demo").unwrap()
}

/// `progress.value: null` (a busy bar) is the one null a tree may hold, in pushes too (§6.2,
/// SPEC Conventions): a modal and tree pushes carrying one are drawn as delivered.
#[test]
fn a_modal_and_tree_pushes_with_a_busy_bar_are_drawn() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    frame(&mut a, &ctx, &[]);
    let busy = |label: &str| {
        json!({"type": "panel", "title": "Working", "children": [
            {"type": "progress", "value": null, "label": label},
            {"type": "button", "key": "stop", "label": "Stop", "onClick": "h:1"}
        ]})
    };
    let push = |ev: &str, p: Value| bathys_proto::api::Push { ev: ev.into(), p };
    a.on_push(push(
        "modal.open",
        json!({"plugin": "io.example.demo", "pluginName": "Demo", "modalId": "m:1", "surface": "panel", "id": "main", "inst": 7, "tree": busy("Copying")}),
    ));
    assert_eq!(a.modals.len(), 1, "the modal push is accepted");
    assert_eq!(a.modals[0].tree, tree(busy("Copying")), "drawn as delivered, not as the error card");
    // egui lays a new layer out invisibly once first.
    frame(&mut a, &ctx, &[]);
    assert!(frame_text(&mut a, &ctx).contains("Copying"));
    a.on_push(push(
        "surface.tree",
        json!({"plugin": "io.example.demo", "surface": "modal", "id": "m:1", "tree": busy("Still copying")}),
    ));
    assert_eq!(a.modals[0].tree, tree(busy("Still copying")));
    let sid = crate::app::SurfaceId {
        plugin: demo(),
        surface: bathys_proto::manifest::SurfaceKind::Panel,
        id: "main".into(),
        appid: None,
    };
    a.surfaces.insert(sid.clone(), crate::app::SurfaceInst { inst: Some(7), ..Default::default() });
    a.on_push(push(
        "surface.tree",
        json!({"plugin": "io.example.demo", "surface": "panel", "id": "main", "inst": 7, "tree": busy("Indexing")}),
    ));
    assert_eq!(a.surfaces[&sid].tree, Some(tree(busy("Indexing"))));
    // A null outside the tree is refused; one elsewhere in the tree makes it the error card.
    a.on_push(push(
        "surface.tree",
        json!({"plugin": "io.example.demo", "surface": "panel", "id": "main", "inst": 7, "tree": busy("Done"), "x": null}),
    ));
    assert_eq!(a.surfaces[&sid].tree, Some(tree(busy("Indexing"))), "an invalid push is ignored");
    a.on_push(push(
        "surface.tree",
        json!({"plugin": "io.example.demo", "surface": "panel", "id": "main", "inst": 7, "tree": {"type": "panel", "title": null, "children": []}}),
    ));
    let card = a.surfaces[&sid].tree.clone().unwrap();
    assert!(
        matches!(&card.children[..], [_, n] if matches!(&n.kind, bathys_proto::ui::NodeKind::Text { text: Some(t), .. } if t.contains("`/title`"))),
        "{card:?}"
    );
}

/// Toasts stay for the push's `durationMs`, 4 s without one, clamped to 1–10 s (§5.3).
#[test]
fn toasts_stay_for_their_duration() {
    let (mut a, ctx) = app(false);
    frame(&mut a, &ctx, &[]);
    for ms in [Some(json!(2000)), None, Some(json!(60_000)), Some(json!(10)), Some(json!(2500.7))] {
        let mut p = json!({"plugin": "io.example.demo", "pluginName": "Demo", "title": "Saved"});
        if let Some(ms) = ms {
            p["durationMs"] = ms;
        }
        a.on_push(bathys_proto::api::Push { ev: "toast".into(), p });
    }
    let secs: Vec<f64> = a.toasts.iter().map(|t| t.secs).collect();
    assert_eq!(secs, [2.0, 4.0, 10.0, 1.0, 2.501]);
    a.start -= std::time::Duration::from_millis(2600);
    frame(&mut a, &ctx, &[]);
    assert_eq!(a.toasts.iter().map(|t| t.secs).collect::<Vec<_>>(), [4.0, 10.0]);
    a.start -= std::time::Duration::from_millis(2000);
    frame(&mut a, &ctx, &[]);
    assert_eq!(a.toasts.iter().map(|t| t.secs).collect::<Vec<_>>(), [10.0]);
}

/// A host Copy button copies here and reports `copy.done {plugin}` (D-COPY-PATH).
#[test]
fn a_host_copy_is_reported_with_copy_done() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    a.on_response(Pending::PluginsList, Ok(plugins_json()));
    frame(&mut a, &ctx, &[]);
    let sref = crate::app::SurfaceRef {
        plugin: demo(),
        surface: bathys_proto::manifest::Surface::Panel,
        id: "main".into(),
        inst: Some(1),
        sid: None,
    };
    a.tree_actions.push((sref, TreeAction::Copy("upower --dump".into())));
    let out = frame_events(&mut a, &ctx, egui::vec2(1280.0, 800.0), Vec::new());
    assert!(
        out.platform_output.commands.contains(&egui::OutputCommand::CopyText("upower --dump".into())),
        "{:?}",
        out.platform_output.commands
    );
    let done: Vec<_> = a.sent.iter().filter(|(op, _)| op == "copy.done").collect();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].1, json!({"plugin": "io.example.demo"}));
    bathys_proto::api::normalize_params("copy.done", &done[0].1).unwrap();
    // hostd refusing it (ERATE) is not the user's business: no toast beyond "Copied".
    let n = a.toasts.len();
    a.on_response(
        Pending::CopyDone,
        Err(bathys_proto::rpc::RpcError::new(bathys_proto::rpc::ErrorCode::Erate, "at most 4 per second")),
    );
    assert_eq!(a.toasts.len(), n);
}

/// A plugin page for a plugin whose Steam functions the crash breaker paused offers "Re-enable
/// Steam functions", which sends `plugin.enable` (§4).
#[test]
fn a_paused_plugin_offers_re_enable_steam_functions() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    let mut list = plugins_json();
    list[0]["shimCallsSuspended"] = json!(true);
    a.on_response(Pending::PluginsList, Ok(list));
    frame(&mut a, &ctx, &[]);
    assert!(frame_text(&mut a, &ctx).contains("Steam functions paused"), "the plugin list says so");
    a.open_plugin(&demo());
    for _ in 0..3 {
        frame(&mut a, &ctx, &[]);
    }
    assert!(frame_text(&mut a, &ctx).contains("Re-enable Steam functions"));
    assert_eq!(a.focus.current(), Some(&FocusKey::new("shimresume:io.example.demo")), "first on the page");
    frame(&mut a, &ctx, &[Button::A]);
    assert!(
        a.sent.iter().any(|(op, p)| op == "plugin.enable" && p == &json!({"id": "io.example.demo"})),
        "{:?}",
        a.sent
    );
    // Without the suspension there is no such button.
    let (mut b, ctx) = app(false);
    b.on_response(Pending::PluginsList, Ok(plugins_json()));
    b.open_plugin(&demo());
    frame(&mut b, &ctx, &[]);
    assert!(!frame_text(&mut b, &ctx).contains("Re-enable Steam functions"));
}

/// The settings form and the plugin's icon come from `plugins.list` (§8.2), not from disk.
#[test]
fn the_settings_form_and_icon_come_from_plugins_list() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    let mut list = plugins_json();
    list[0]["settings"] = demo_manifest()["settings"].clone();
    list[0]["icon"] = json!("/plugin-assets/io.example.demo/assets/icon.png");
    a.on_response(Pending::PluginsList, Ok(list));
    assert_eq!(crate::screens::plugin_icon(&a.plugins[0]), Some("/plugin-assets/io.example.demo/assets/icon.png"));
    let mut odd = a.plugins[0].clone();
    for bad in ["https://example.com/x.png", "/plugin-assets/x/../../etc", "/media/x.png", "/plugin-assets/a b.png"] {
        odd.icon = Some(bad.into());
        assert_eq!(crate::screens::plugin_icon(&odd), None, "{bad}");
    }
    assert!(a.manifests[&demo()].is_none(), "nothing is installed on disk here");
    a.open_plugin(&demo());
    a.on_response(Pending::PluginSettings(demo()), Ok(json!({"showPlaytime": false, "fontSize": 20})));
    a.plugin_tab.insert(demo(), crate::app::PluginTab::Settings);
    for _ in 0..3 {
        frame(&mut a, &ctx, &[]);
    }
    let text = frame_text(&mut a, &ctx);
    for label in ["Show playtime", "Font size", "Mode", "Name"] {
        assert!(text.contains(label), "{label}: {text}");
    }
    for _ in 0..10 {
        if a.focus.current().is_some_and(|k| k.0.contains("/s:showPlaytime")) {
            break;
        }
        frame(&mut a, &ctx, &[Button::Dir(Dir::Down)]);
    }
    frame(&mut a, &ctx, &[Button::A]);
    let set: Vec<_> = a.sent.iter().filter(|(op, _)| op == "plugin.settings.set").collect();
    assert_eq!(set.len(), 1, "{:?}", a.sent);
    assert_eq!(
        set[0].1,
        json!({"id": "io.example.demo", "key": "showPlaytime", "value": true}),
        "stored off, A turns it on"
    );
}

/// Health lists `health.hardware.warnings` and `health.media`; Hardware lists the warnings too.
#[test]
fn health_lists_hardware_warnings_and_the_media_worker() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    let mut h = crate::nav_tests::fake_hostd::health();
    a.on_response(Pending::Health, Ok(h.clone()));
    a.on_response(
        Pending::Hardware,
        Ok(json!({"provider": h["hardware"]["provider"], "knobs": h["hardware"]["knobs"]})),
    );
    a.go_section(crate::app::Section::Health);
    let text = frame_text(&mut a, &ctx);
    for w in h["hardware"]["warnings"].as_array().unwrap() {
        assert!(text.contains(w.as_str().unwrap()), "{w}: {text}");
    }
    assert!(text.contains("Image worker:") && text.contains("running"), "{text}");
    assert!(text.contains("12 images, 1 refused or failed, 0 too slow"), "{text}");
    a.go_section(crate::app::Section::Hardware);
    assert!(frame_text(&mut a, &ctx).contains("Problems found"));
    // Without warnings or media.
    h["hardware"].as_object_mut().unwrap().remove("warnings");
    h.as_object_mut().unwrap().remove("media");
    a.on_response(Pending::Health, Ok(h));
    a.go_section(crate::app::Section::Health);
    let text = frame_text(&mut a, &ctx);
    assert!(!text.contains("Problems found") && text.contains("not reported"), "{text}");
}

/// The tester's Key test screen (D-KEY-TEST-APP) lists key and button presses and releases with
/// counters, shows the chord to bind, and B leaves it.
#[test]
fn the_key_test_screen_lists_keys_and_buttons_and_b_leaves_it() {
    let (mut a, ctx) = app(true);
    trusted(&mut a);
    a.settings.insert("overlay.chord".into(), json!("ctrl+shift+f13"));
    for _ in 0..3 {
        frame(&mut a, &ctx, &[]);
    }
    frame(&mut a, &ctx, &[Button::Dir(Dir::Right)]);
    assert_eq!(a.focus.current(), Some(&FocusKey::new("tester:tap")));
    frame(&mut a, &ctx, &[Button::Dir(Dir::Right)]);
    assert_eq!(a.focus.current(), Some(&FocusKey::new("tester:keytest")));
    frame(&mut a, &ctx, &[Button::A]);
    for _ in 0..3 {
        frame(&mut a, &ctx, &[]);
    }
    assert_eq!(a.screen(), &Screen::KeyTest);
    let text = frame_text(&mut a, &ctx);
    for cap in ["Ctrl", "Shift", "F13", "This is the overlay chord from Settings."] {
        assert!(text.contains(cap), "{cap}: {text}");
    }
    let tx = a.key_test_sender().expect("the tester mode has a key test channel");
    tx.send(crate::keytest::KeyEvent::button("Guide", true)).unwrap();
    tx.send(crate::keytest::KeyEvent::button("Guide", false)).unwrap();
    let key = |key: egui::Key, pressed: bool| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame_events(
        &mut a,
        &ctx,
        egui::vec2(1280.0, 800.0),
        vec![key(egui::Key::F13, true), key(egui::Key::F13, false), key(egui::Key::F14, true)],
    );
    let k = &a.key_test;
    assert_eq!(
        (k.key_presses, k.key_releases, k.button_presses, k.button_releases, k.chord_presses),
        (2, 1, 1, 1, 1),
        "{:?}",
        k.log
    );
    let text = frame_text(&mut a, &ctx);
    for line in ["Key press", "Key release", "Button press", "Guide", "F14"] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert_eq!(a.screen(), &Screen::KeyTest, "unbound keys do not leave the screen");
    frame(&mut a, &ctx, &[Button::B]);
    frame(&mut a, &ctx, &[]);
    assert_eq!(a.screen(), &Screen::Section(crate::app::Section::Tester), "B leaves it");
    assert_eq!(a.focus.current(), Some(&FocusKey::new("tester:keytest")), "focus back on the button");
    // Nothing is listed while the screen is closed.
    tx.send(crate::keytest::KeyEvent::button("A", true)).unwrap();
    frame(&mut a, &ctx, &[]);
    assert_eq!(a.key_test.button_presses, 1);
}

/// Turning on a `when` toggle lets hostd serve the images it refused (§3.2, §6.4): once a
/// setting change of a plugin is applied, its failed remote images are asked for again.
#[test]
fn a_setting_change_retries_the_plugins_refused_images() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    frame(&mut a, &ctx, &[]);
    let src = bathys_proto::ui::ImageSrc::Remote("https://hasheous.org/cover.png".into());
    let path = crate::media::hostd_path(&demo(), &src).unwrap();
    a.media.on_image(&ctx, path.clone(), Err("404".into()));
    a.on_response(
        Pending::SettingChange(demo(), "Saving the setting".into()),
        Err(bathys_proto::rpc::RpcError::new(bathys_proto::rpc::ErrorCode::Einval, "no")),
    );
    assert!(a.media.failed(&path), "a refused change retries nothing");
    assert!(a.toasts.iter().any(|t| t.title == "Saving the setting failed"));
    a.on_response(Pending::SettingChange(demo(), "Saving the setting".into()), Ok(json!({})));
    assert!(!a.media.failed(&path));
}

/// §8.3: `route.open` shows a hidden overlay, also when the page is already on top.
#[test]
fn route_open_shows_a_hidden_overlay() {
    let cfg = Config {
        args: Args { mode: crate::args::Mode::Overlay, ..Args::default() },
        paths: bathys_proto::Paths::under(&std::env::temp_dir()),
        home_dir: None,
        home_appid: None,
    };
    let mut a = App::new(cfg, None, None, None);
    let mut list = plugins_json();
    list[0]["contributes"]["routes"] = json!([{"id": "board", "title": "Board", "path": "/board"}]);
    a.on_response(Pending::PluginsList, Ok(list));
    let open =
        bathys_proto::api::Push { ev: "route.open".into(), p: json!({"plugin": "io.example.demo", "id": "board"}) };
    for _ in 0..2 {
        (a.shown, a.sent) = (false, Vec::new());
        a.on_push(open.clone());
        assert!(matches!(a.screen(), Screen::Route(..)));
        assert!(a.sent.iter().any(|(op, _)| op == "overlay.show"), "{:?}", a.sent);
    }
}

/// `route.open` (§5.6, §8.3): Home draws the route page full screen under the host bar (the
/// plugin's name and "Bathysphere plugin", no rail), opens its `route` surface, and B returns to
/// where the user was; a route the plugin does not declare opens nothing; the plugin page's
/// Pages tab opens it too.
#[test]
fn route_open_draws_the_page_under_the_bar_and_b_returns() {
    let (mut a, ctx) = app(false);
    trusted(&mut a);
    let mut list = plugins_json();
    list[0]["contributes"]["routes"] = json!([{"id": "board", "title": "Board", "path": "/board"}]);
    a.on_response(Pending::PluginsList, Ok(list));
    for _ in 0..3 {
        frame(&mut a, &ctx, &[]);
    }
    let before = a.focus.current().cloned();
    let open = |a: &mut App, id: &str| {
        a.on_push(bathys_proto::api::Push {
            ev: "route.open".into(),
            p: json!({"plugin": "io.example.demo", "id": id}),
        })
    };
    open(&mut a, "nope");
    assert!(matches!(a.screen(), Screen::Section(_)));
    open(&mut a, "board");
    frame(&mut a, &ctx, &[]);
    assert!(matches!(a.screen(), Screen::Route(_, id) if id == "board"));
    assert!(
        a.sent.iter().any(|(op, p)| op == "surface.open"
            && p["surface"] == "route"
            && p["id"] == "board"
            && p["ctx"] == json!({})),
        "{:?}",
        a.sent
    );
    let text = frame_text(&mut a, &ctx);
    assert!(text.contains("Demo\n") && text.contains("Bathysphere plugin"), "{text}");
    assert!(!text.contains("Updates"), "no rail on the page: {text}");
    frame(&mut a, &ctx, &[Button::B]);
    frame(&mut a, &ctx, &[]);
    assert!(matches!(a.screen(), Screen::Section(_)));
    assert_eq!(a.focus.current(), before.as_ref());
    // From the plugin page: Pages, then the route.
    a.open_plugin(&demo());
    a.plugin_tab.insert(demo(), crate::app::PluginTab::Pages);
    frame(&mut a, &ctx, &[]);
    press(&mut a, &ctx, "route:io.example.demo:board");
    assert!(matches!(a.screen(), Screen::Route(_, id) if id == "board"));
    // `route.close` (the plugin's `Navigation.NavigateBack`) closes it as B does; another route's does nothing.
    let close = |a: &mut App, id: &str| {
        a.on_push(bathys_proto::api::Push {
            ev: "route.close".into(),
            p: json!({"plugin": "io.example.demo", "id": id}),
        })
    };
    close(&mut a, "other");
    assert!(matches!(a.screen(), Screen::Route(..)));
    close(&mut a, "board");
    assert!(matches!(a.screen(), Screen::Plugin(_)));
}
