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
use crate::tree::{render_tree, Env, LocalState, SettingsView, TreeAction};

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
        }
    }

    fn frame(&mut self, tree: &Node, actions: &[Action]) -> Vec<TreeAction> {
        let mut out = Vec::new();
        let settings = SettingsView {
            defs: bathys_proto::Manifest::from_value(&demo_manifest()).unwrap().settings,
            values: serde_json::Map::new(),
        };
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
        let Harness { ctx, focus, media, local, editing, size, plugin } = self;
        let _ = ctx.clone().run(raw(*size / ctx.pixels_per_point()), |ctx| {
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
                        settings: Some(&settings),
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
        });
        out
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
    let t = tree(json!({"type": "panel", "children": [
        {"type": "listItem", "key": "li", "label": "Row", "onClick": "h:1", "actions": {"secondary": {"label": "Pin", "handler": "h:2"}, "options": {"label": "More", "handler": "h:3"}}},
        {"type": "button", "key": "b", "label": "B", "onClick": "h:4", "details": {"title": "About", "body": "Text"}},
        {"type": "select", "key": "s", "label": "Sort", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}], "value": "a", "onChange": "h:5"},
        {"type": "instructions", "id": "battery-report"},
        {"type": "setting", "key": "showPlaytime"}
    ]}));
    let mut h = Harness::new(egui::vec2(1280.0, 800.0), 1.0);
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
        "default true, A turns it off"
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
        "homeRead": [], "envRead": [], "userUnits": [], "systemRead": [], "hardware": [], "instructions": [], "replacesSource": false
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
        "homeRead": [], "envRead": [], "userUnits": [], "systemRead": [], "hardware": [], "instructions": [], "replacesSource": false
    }))
    .unwrap()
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
