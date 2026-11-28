// SPDX-License-Identifier: MIT
use super::*;
use serde_json::json;

fn panel(children: Vec<Value>) -> Value {
    json!({"type": "panel", "children": children})
}

fn kind(v: &Value) -> UiErrorKind {
    validate_tree(v).unwrap_err().kind
}

#[test]
fn handler_ids() {
    for (s, n) in
        [("h:0", 0), ("h:7", 7), ("h:123456789", 123_456_789), ("h:1000000000", 1_000_000_000), ("h:9007199254740991", MAX_HANDLER_NUMBER)]
    {
        let h: HandlerId = s.parse().unwrap();
        assert_eq!(h, HandlerId(n));
        assert_eq!(h.to_string(), s);
        assert_eq!(serde_json::to_value(h).unwrap(), json!(s));
        assert_eq!(serde_json::from_value::<HandlerId>(json!(s)).unwrap(), h);
    }
    for bad in [
        "",
        "h:",
        "h:01",
        "h:-1",
        "h:1a",
        "H:1",
        "x:1",
        " h:1",
        "h:1 ",
        "h:+1",
        "h:1.0",
        // 2^53 (one above Number.MAX_SAFE_INTEGER), 17 digits, and beyond u64.
        "h:9007199254740992",
        "h:10000000000000000",
        "h:99999999999999999999",
    ] {
        assert!(bad.parse::<HandlerId>().is_err(), "{bad}");
    }
    assert!(serde_json::from_value::<HandlerId>(json!(1)).is_err());
}

#[test]
fn spec_table_types_and_props() {
    let spec = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/spec/SPEC.md")).unwrap();
    let section = &spec[spec.find("## 6. UI trees").unwrap()..spec.find("## 7. L2 contract").unwrap()];
    let mut types = Vec::new();
    for line in section.lines().filter(|l| l.starts_with("| `")) {
        // Columns: | types | props | focusable |; props may contain `|` inside code spans, so cut
        // the first and the last column off and keep everything in between.
        let (rest, _focusable) = line.trim_end().trim_end_matches('|').rsplit_once('|').unwrap();
        let (types_col, props_col) = rest.trim_start_matches('|').split_once('|').unwrap();
        let names: Vec<&str> = types_col.split('`').skip(1).step_by(2).collect();
        // Prop names are the leading identifiers of the code spans in the props column, except
        // spans that describe values (`asset:<path>`, `data:image/…`) or child types.
        let props: Vec<String> = props_col
            .split('`')
            .skip(1)
            .step_by(2)
            .map(|c| c.split([':', '?', ' ']).next().unwrap().to_owned())
            .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphabetic()))
            .filter(|p| !["asset", "data", "listItem"].contains(&p.as_str()))
            .collect();
        for name in names {
            let t = NodeType::from_name(name).unwrap_or_else(|| panic!("unknown type {name}"));
            types.push(t);
            let ours: Vec<&str> = t.props().iter().map(|p| p.name).collect();
            for p in &props {
                assert!(ours.contains(&p.as_str()), "{name}: spec prop `{p}` missing in {ours:?}");
            }
            assert_eq!(ours.len(), props.len(), "{name}: {ours:?} vs spec {props:?}");
        }
    }
    assert_eq!(types, NodeType::ALL);
}

#[test]
fn limits_nodes_depth_handlers() {
    let ok = panel((0..MAX_NODES - 1).map(|_| json!({"type": "divider"})).collect());
    assert_eq!(validate_tree(&ok).unwrap().nodes, MAX_NODES);
    let too_many = panel((0..MAX_NODES).map(|_| json!({"type": "divider"})).collect());
    assert_eq!(kind(&too_many), UiErrorKind::TooManyNodes);

    let mut deep = json!({"type": "text", "text": "leaf"});
    for _ in 0..(MAX_DEPTH - 2) {
        deep = json!({"type": "column", "children": [deep]});
    }
    let ok = panel(vec![deep.clone()]);
    assert_eq!(validate_tree(&ok).unwrap().depth, MAX_DEPTH);
    let too_deep = panel(vec![json!({"type": "column", "children": [deep]})]);
    let e = validate_tree(&too_deep).unwrap_err();
    assert_eq!(e.kind, UiErrorKind::TooDeep);
    assert_eq!(e.pointer.matches("/children/0").count(), MAX_DEPTH);

    let buttons = |n: usize| panel((0..n).map(|i| json!({"type": "button", "label": "b", "onClick": format!("h:{i}")})).collect());
    assert_eq!(validate_tree(&buttons(MAX_HANDLERS)).unwrap().handlers, MAX_HANDLERS);
    assert_eq!(kind(&buttons(MAX_HANDLERS + 1)), UiErrorKind::TooManyHandlers);
}

#[test]
fn limits_strings_and_size() {
    let s = |n: usize| panel(vec![json!({"type": "text", "text": "a".repeat(n)})]);
    assert!(validate_tree(&s(MAX_STRING_BYTES)).is_ok());
    assert_eq!(kind(&s(MAX_STRING_BYTES + 1)), UiErrorKind::StringTooLong { bytes: MAX_STRING_BYTES + 1, max: MAX_STRING_BYTES });
    // Bytes, not characters: 1366 × "é" (2 bytes) = 2732 bytes OK; 2049 × "é" = 4098 bytes too long.
    let e = |n: usize| panel(vec![json!({"type": "text", "text": "é".repeat(n)})]);
    assert!(validate_tree(&e(2048)).is_ok());
    assert!(matches!(kind(&e(2049)), UiErrorKind::StringTooLong { .. }));
    // Keys and nested item strings count too.
    let k = panel(vec![json!({"type": "divider", "key": "k".repeat(MAX_STRING_BYTES + 1)})]);
    assert!(matches!(kind(&k), UiErrorKind::StringTooLong { .. }));
    let opt = panel(vec![json!({"type": "select", "label": "s", "value": "a", "onChange": "h:1",
        "options": [{"value": "a", "label": "x".repeat(MAX_STRING_BYTES + 1)}]})]);
    assert!(matches!(kind(&opt), UiErrorKind::StringTooLong { .. }));

    // Serialized size: 130 texts of 4 KB each exceed 512 KB although every string fits.
    let big = panel((0..130).map(|_| json!({"type": "text", "text": "a".repeat(MAX_STRING_BYTES)})).collect());
    assert!(matches!(kind(&big), UiErrorKind::TreeTooLarge { .. }));
    let fits = panel((0..120).map(|_| json!({"type": "text", "text": "a".repeat(MAX_STRING_BYTES)})).collect());
    assert!(validate_tree(&fits).unwrap().bytes <= MAX_TREE_BYTES);
}

#[test]
fn image_sources() {
    let img = |src: &str| panel(vec![json!({"type": "image", "src": src, "alt": "a"})]);
    // Remote https sources are syntax-checked here; whether the host is one of the plugin's
    // media hosts is checked with the plugin's context (§6.4).
    for ok in [
        "asset:assets/cover.png",
        "asset:a.webp",
        "asset:x/y.jpeg",
        "data:image/png;base64,iVBORw0KGgo=",
        "data:image/webp;base64,AAAA",
        "data:image/jpeg;base64,AA==",
        "https://example.com/a.png",
    ] {
        assert!(validate_tree(&img(ok)).is_ok(), "{ok}");
    }
    for bad in [
        "http://example.com/a.png",
        "https://user@example.com/a.png",
        "https://127.0.0.1/a.png",
        "asset:/etc/passwd.png",
        "asset:../a.png",
        "asset:a.gif",
        "asset:",
        "data:image/gif;base64,AAAA",
        "data:image/png,AAAA",
        "data:image/png;base64,",
        "data:image/png;base64,AAA",
        "data:image/png;base64,A===",
        "data:image/png;base64,AA=A",
        "data:image/svg+xml;base64,AAAA",
        "file:///a.png",
    ] {
        assert!(matches!(kind(&img(bad)), UiErrorKind::InvalidProp { .. }), "{bad}");
    }
    // Data URLs may exceed the 4 KB string limit up to 256 KB.
    let data = |n: usize| format!("data:image/png;base64,{}", "A".repeat(n));
    let prefix = "data:image/png;base64,".len();
    let max_payload = (MAX_IMAGE_DATA_BYTES - prefix) / 4 * 4;
    assert!(validate_tree(&img(&data(max_payload))).is_ok());
    assert!(matches!(kind(&img(&data(max_payload + 4))), UiErrorKind::StringTooLong { max: MAX_IMAGE_DATA_BYTES, .. }));
    assert!(matches!(kind(&img(&format!("asset:{}.png", "a".repeat(5000)))), UiErrorKind::StringTooLong { max: MAX_STRING_BYTES, .. }));
}

#[test]
fn structure_rules() {
    assert_eq!(kind(&json!({"type": "section"})), UiErrorKind::RootNotPanel);
    assert_eq!(kind(&panel(vec![json!({"type": "panel"})])), UiErrorKind::PanelNotRoot);
    assert_eq!(kind(&json!([])), UiErrorKind::NotAnObject);
    assert_eq!(kind(&json!({"title": "x"})), UiErrorKind::MissingType);
    assert_eq!(kind(&json!({"type": 3})), UiErrorKind::MissingType);
    assert_eq!(kind(&panel(vec![json!({"type": "marquee"})])), UiErrorKind::UnknownType("marquee".into()));
    assert_eq!(
        kind(&panel(vec![json!({"type": "list", "children": [{"type": "text", "text": "x"}]})])),
        UiErrorKind::InvalidChild { parent: NodeType::List, child: NodeType::Text }
    );
    assert_eq!(
        kind(&panel(vec![json!({"type": "text", "text": "x", "children": [{"type": "divider"}]})])),
        UiErrorKind::ChildrenNotAllowed(NodeType::Text)
    );
    assert!(validate_tree(&panel(vec![json!({"type": "text", "text": "x", "children": []})])).is_ok());
    assert!(matches!(kind(&json!({"type": "panel", "children": {}})), UiErrorKind::InvalidProp { .. }));
    assert_eq!(kind(&panel(vec![json!({"type": "button", "label": "b", "onclick": "h:1"})])), UiErrorKind::UnknownProp("onclick".into()));
    assert_eq!(kind(&panel(vec![json!({"type": "button", "label": "b"})])), UiErrorKind::MissingProp("onClick"));
    assert_eq!(kind(&panel(vec![json!({"type": "button", "label": "b", "onClick": "h:01"})])), UiErrorKind::InvalidHandler("h:01".into()));
    assert!(matches!(kind(&json!({"type": "panel", "title": null})), UiErrorKind::InvalidProp { .. }));
    assert!(matches!(kind(&json!({"type": "panel", "key": 1})), UiErrorKind::InvalidProp { .. }));
}

#[test]
fn prop_values() {
    let one = |n: Value| validate_tree(&panel(vec![n]));
    assert!(one(json!({"type": "row", "gap": 4, "align": "center"})).is_ok());
    assert!(one(json!({"type": "row", "gap": 2.0})).is_ok(), "integral float is an integer");
    assert!(one(json!({"type": "row", "gap": 5})).is_err());
    assert!(one(json!({"type": "row", "gap": 1.5})).is_err());
    assert!(one(json!({"type": "column", "align": "stretch"})).is_err());
    assert!(one(json!({"type": "progress", "value": null})).is_ok());
    assert!(one(json!({"type": "progress", "value": 0})).is_ok());
    assert!(one(json!({"type": "progress", "value": 1})).is_ok());
    assert!(one(json!({"type": "progress", "value": 1.01})).is_err());
    assert!(one(json!({"type": "progress"})).is_err());
    assert!(one(json!({"type": "slider", "label": "s", "min": 0, "max": 10, "step": 1, "value": 3, "onChange": "h:1",
        "notches": [{"value": 0, "label": "lo"}]}))
    .is_ok());
    assert!(one(json!({"type": "slider", "label": "s", "min": 10, "max": 10, "step": 1, "value": 3, "onChange": "h:1"})).is_err());
    assert!(one(json!({"type": "slider", "label": "s", "min": 0, "max": 10, "step": 0, "value": 3, "onChange": "h:1"})).is_err());
    assert!(one(json!({"type": "slider", "label": "s", "min": 0, "max": 10, "step": 1, "value": 3, "onChange": "h:1",
        "notches": [{"value": "0", "label": "lo"}]}))
    .is_err());
    assert!(one(json!({"type": "tabs", "tabs": [{"id": "a", "label": "A"}], "value": "a", "onChange": "h:2"})).is_ok());
    assert!(one(json!({"type": "tabs", "tabs": [{"id": "a", "label": "A", "icon": "x"}], "value": "a", "onChange": "h:2"})).is_err());
    assert!(one(json!({"type": "button", "label": "Go", "icon": "rocket", "onClick": "h:1"})).is_err(), "icons come from §6.7");
    assert!(one(json!({"type": "image", "src": "asset:a.png", "alt": "", "width": 0})).is_err());
    assert!(one(json!({"type": "text", "text": "x", "variant": "loud"})).is_err());
    assert!(one(json!({"type": "badge", "text": "x", "tone": "good"})).is_ok());
    assert!(one(json!({"type": "textField", "label": "l", "value": "", "secret": true})).is_ok());
    assert!(one(json!({"type": "listItem", "label": "l"})).is_ok());
}

fn everything() -> Value {
    json!({
        "type": "panel", "title": "All", "key": "root",
        "children": [
            {"type": "section", "title": "S", "children": [
                {"type": "row", "gap": 2, "align": "end", "children": [
                    {"type": "text", "text": "hello", "variant": "heading", "wrap": false},
                    {"type": "badge", "text": "new", "tone": "good"}
                ]},
                {"type": "column", "children": [{"type": "spacer"}, {"type": "divider"}]}
            ]},
            {"type": "image", "src": "data:image/png;base64,AAAA", "alt": "dot", "width": 16, "height": 16.5},
            {"type": "progress", "value": null, "label": "busy"},
            {"type": "progress", "value": 0.25},
            {"type": "button", "label": "Go", "icon": "play", "variant": "danger", "disabled": true, "onClick": "h:1", "key": "go"},
            {"type": "toggle", "label": "T", "description": "d", "value": true, "onChange": "h:2"},
            {"type": "slider", "label": "S", "min": 0, "max": 1, "step": 0.1, "value": 0.5, "valueLabel": "50%",
             "notches": [{"value": 0, "label": "0"}, {"value": 1, "label": "1"}], "onChange": "h:3"},
            {"type": "select", "label": "Sel", "options": [{"value": "a", "label": "A"}], "value": "a", "onChange": "h:4"},
            {"type": "textField", "label": "Name", "value": "x", "placeholder": "p", "onChange": "h:5", "onSubmit": "h:6", "secret": true},
            {"type": "list", "children": [
                {"type": "listItem", "label": "one", "description": "d", "icon": "info", "trailing": "t", "onClick": "h:7"},
                {"type": "listItem", "label": "two"}
            ]},
            {"type": "tabs", "tabs": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}], "value": "b", "onChange": "h:8",
             "children": [{"type": "text", "text": "tab b"}]}
        ]
    })
}

#[test]
fn typed_tree_round_trips() {
    let v = everything();
    let (node, stats) = Node::from_value_with_stats(&v).unwrap();
    assert_eq!(stats.handlers, 8);
    assert_eq!(node.to_value(), v);
    assert_eq!(node.key.as_deref(), Some("root"));
    let go = node.find_key("go").unwrap();
    assert!(matches!(go.kind, NodeKind::Button { disabled: true, variant: Some(ButtonVariant::Danger), .. }));
    assert!(!go.is_focusable(), "§6.1: a button focuses unless disabled");
    assert_eq!(go.handlers(), vec![HandlerId(1)]);

    let mut focusable = Vec::new();
    let mut all_handlers = Vec::new();
    node.walk(&mut |path, n| {
        if n.is_focusable() {
            focusable.push((path.to_vec(), n.node_type()));
        }
        all_handlers.extend(n.handlers());
    });
    assert_eq!(all_handlers, (1..=8).map(HandlerId).collect::<Vec<_>>());
    assert_eq!(super::handler_ids(&v), all_handlers);
    let types: Vec<NodeType> = focusable.iter().map(|(_, t)| *t).collect();
    assert_eq!(types, vec![NodeType::Toggle, NodeType::Slider, NodeType::Select, NodeType::TextField, NodeType::ListItem, NodeType::Tabs]);
    assert_eq!(focusable[4].0, vec![9, 0], "only the listItem with onClick is focusable");

    match &node.children[1].kind {
        NodeKind::Image { src: ImageSrc::Data { mime: ImageMime::Png, base64 }, height: Some(h), .. } => {
            assert_eq!(base64, "AAAA");
            assert_eq!(*h, 16.5);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(node.children[2].kind, NodeKind::Progress { value: None, .. }));
    assert!(Node::from_value(&json!({"type": "text", "text": "x"})).is_err());
}

#[test]
fn error_card_is_a_valid_tree() {
    let e = validate_tree(&json!({"type": "nope"})).unwrap_err();
    let card = error_card("Battery Notes", &e);
    assert!(validate_tree(&card).is_ok(), "{card}");
    let huge = UiError { pointer: "/x".repeat(5000), kind: UiErrorKind::NotAnObject };
    assert!(validate_tree(&error_card(&"t".repeat(10_000), &huge)).is_ok());
    assert_eq!(e.to_string(), "invalid UI tree at ``: unknown node type `nope`");
    assert_eq!(e.kind.code(), "unknown-type");
}

#[test]
fn icon_names_match_spec() {
    let spec = include_str!("../../../../docs/spec/SPEC.md");
    let s = &spec[spec.find("### 6.7 Icons").unwrap()..spec.find("## 7. L2 contract").unwrap()];
    let names: Vec<&str> = s.split('`').skip(1).step_by(2).filter(|n| *n != "icon").collect();
    for n in &names {
        let tree = json!({"type": "panel", "children": [{"type": "button", "label": "x", "icon": n, "onClick": "h:1"}]});
        assert!(validate_tree(&tree).is_ok(), "{n}");
    }
    assert!(names.len() > 50, "{}", names.len());
}

#[test]
fn delivered_trees() {
    let t = json!({"type": "panel", "children": [{"type": "textField", "label": "Token", "secret": true, "value": "", "onChange": "h:1"}]});
    assert!(validate_delivered(&t, true).is_ok());
    let leaked =
        json!({"type": "panel", "children": [{"type": "textField", "label": "Token", "secret": true, "value": "abc", "onChange": "h:1"}]});
    assert!(validate_delivered(&leaked, true).is_err(), "shim-l3 never gets a secret value");
    assert!(validate_delivered(&leaked, false).is_ok());
    let data = "data:image/png;base64,iVBORw0KGgo=";
    let r = data_ref(data);
    assert!(is_data_ref(&r) && r.len() == "data-sha256:".len() + 64);
    let card = error_card("Notes", &validate_tree(&json!({"type": "nope"})).unwrap_err());
    assert!(validate_tree(&card).is_ok());
}

fn delivered_kind(v: &Value) -> (String, UiErrorKind) {
    let e = validate_delivered(v, false).unwrap_err();
    (e.pointer, e.kind)
}

#[test]
fn delivered_settings_are_expanded_controls() {
    let toggle = json!({"type": "setting", "key": "sync", "label": "Sync", "control": "toggle", "value": true, "homeOnly": true});
    let slider =
        json!({"type": "setting", "key": "size", "label": "Size", "control": "slider", "value": 14, "min": 10, "max": 24, "step": 1});
    let select = json!({"type": "setting", "key": "mode", "label": "Mode", "control": "select", "value": "b",
        "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]});
    let text = json!({"type": "setting", "key": "name", "label": "Name", "control": "text", "value": "Deck"});
    let bare = json!({"type": "setting", "key": "old"});
    let t = panel(vec![toggle.clone(), slider.clone(), select.clone(), text.clone(), bare.clone()]);
    for shim in [false, true] {
        validate_delivered(&t, shim).unwrap();
    }
    // A plugin cannot write the expanded form: it is hostd's.
    assert!(matches!(kind(&panel(vec![text.clone()])), UiErrorKind::UnknownProp(p) if p == "control"));

    let with = |base: &Value, k: &str, v: Value| {
        let mut n = base.clone();
        n[k] = v;
        panel(vec![n])
    };
    let without = |base: &Value, k: &str| {
        let mut n = base.clone();
        n.as_object_mut().unwrap().remove(k);
        panel(vec![n])
    };
    let invalid_prop = |t: &Value, ptr: &str, prop: &str| {
        let (p, k) = delivered_kind(t);
        assert_eq!(p, ptr, "{t}");
        assert!(matches!(&k, UiErrorKind::InvalidProp { prop: x, .. } if x == prop), "{k:?} for {t}");
    };
    // The value has the control's type, within range or among the options.
    invalid_prop(&with(&toggle, "value", json!("yes")), "/children/0/value", "value");
    invalid_prop(&with(&slider, "value", json!(30)), "/children/0/value", "value");
    invalid_prop(&with(&slider, "value", json!("14")), "/children/0/value", "value");
    invalid_prop(&with(&slider, "max", json!(10)), "/children/0/max", "max");
    invalid_prop(&with(&select, "value", json!("c")), "/children/0/value", "value");
    invalid_prop(&with(&text, "value", json!(1)), "/children/0/value", "value");
    invalid_prop(&with(&text, "control", json!("color")), "/children/0/control", "control");
    invalid_prop(&with(&text, "label", json!("")), "/children/0/label", "label");
    // Props of another control, and homeOnly on anything but a toggle.
    invalid_prop(&with(&toggle, "min", json!(0)), "/children/0/min", "min");
    invalid_prop(&with(&select, "step", json!(1)), "/children/0/step", "step");
    invalid_prop(&with(&slider, "options", select["options"].clone()), "/children/0/options", "options");
    invalid_prop(&with(&slider, "homeOnly", json!(true)), "/children/0/homeOnly", "homeOnly");
    // Expanded props need `control`; `control` needs label, value and the control's props.
    invalid_prop(&without(&toggle, "control"), "/children/0/homeOnly", "homeOnly");
    invalid_prop(&with(&bare, "label", json!("Old")), "/children/0/label", "label");
    assert_eq!(delivered_kind(&without(&text, "label")), ("/children/0".into(), UiErrorKind::MissingProp("label")));
    assert_eq!(delivered_kind(&without(&text, "value")), ("/children/0".into(), UiErrorKind::MissingProp("value")));
    assert_eq!(delivered_kind(&without(&slider, "step")), ("/children/0".into(), UiErrorKind::MissingProp("step")));
    assert_eq!(delivered_kind(&without(&select, "options")), ("/children/0".into(), UiErrorKind::MissingProp("options")));
    assert!(matches!(delivered_kind(&with(&text, "secret", json!(true))).1, UiErrorKind::UnknownProp(_)));

    // The typed reader and writer agree with the wire form.
    let read = delivered_settings(&t);
    assert_eq!(read.len(), 4, "the bare node has no control to read");
    assert_eq!(
        read[0],
        DeliveredSetting { key: "sync".into(), label: "Sync".into(), control: SettingControl::Toggle { value: true }, home_only: true }
    );
    assert_eq!(read[1].control, SettingControl::Slider { min: 10.0, max: 24.0, step: 1.0, value: 14.0 });
    for (s, v) in read.iter().zip([&toggle, &slider, &select, &text]) {
        assert_eq!(&s.to_value(), v);
    }
    // A typed delivered tree keeps the setting key.
    let node = Node::from_delivered(&t).unwrap();
    assert!(matches!(&node.children[1].kind, NodeKind::Setting { key } if key == "size"));
}

#[test]
fn delivered_setting_from_the_manifest() {
    use crate::manifest::{SelectOption, SettingDef};
    let toggle = SettingDef::Toggle { key: "sync".into(), label: "Sync".into(), default: false };
    let slider = SettingDef::Slider { key: "size".into(), label: "Size".into(), min: 0.0, max: 1.0, step: 0.25, default: 0.5 };
    let select = SettingDef::Select {
        key: "mode".into(),
        label: "Mode".into(),
        options: vec![SelectOption { value: "a".into(), label: "A".into() }, SelectOption { value: "b".into(), label: "B".into() }],
        default: "a".into(),
    };
    let text = SettingDef::Text { key: "name".into(), label: "Name".into(), default: "x".into() };
    let s = DeliveredSetting::from_def(&toggle, Some(&json!(true)), true);
    assert_eq!(
        s.to_value(),
        json!({"type": "setting", "key": "sync", "label": "Sync", "control": "toggle", "value": true, "homeOnly": true})
    );
    // A stored value the definition no longer accepts reads as the default; homeOnly is for toggles.
    let s = DeliveredSetting::from_def(&slider, Some(&json!(7)), true);
    assert_eq!(
        s.to_value(),
        json!({"type": "setting", "key": "size", "label": "Size", "control": "slider", "value": 0.5, "min": 0, "max": 1, "step": 0.25})
    );
    let s = DeliveredSetting::from_def(&select, Some(&json!("b")), false);
    assert_eq!(
        s.control,
        SettingControl::Select {
            options: vec![SelectOption { value: "a".into(), label: "A".into() }, SelectOption { value: "b".into(), label: "B".into() }],
            value: "b".into()
        }
    );
    let s = DeliveredSetting::from_def(&text, None, false);
    assert_eq!(s.to_value()["value"], json!("x"));
    for def in [&toggle, &slider, &select, &text] {
        let t = panel(vec![DeliveredSetting::from_def(def, None, false).to_value()]);
        validate_delivered(&t, true).unwrap_or_else(|e| panic!("{def:?}: {e}"));
    }
}

#[test]
fn delivered_strings_grow_only_where_hostd_formats() {
    let band = "a".repeat(MAX_STRING_BYTES + MAX_FORMATTED_EXTRA_BYTES);
    let over = "a".repeat(MAX_STRING_BYTES + 1);
    for n in [
        json!({"type": "text", "text": band}),
        json!({"type": "listItem", "label": "l", "description": band}),
        json!({"type": "field", "label": "l", "value": band}),
    ] {
        validate_delivered(&panel(vec![n.clone()]), false).unwrap_or_else(|e| panic!("{n}: {e}"));
    }
    let too_long = format!("{band}a");
    assert!(matches!(delivered_kind(&panel(vec![json!({"type": "text", "text": too_long})])).1, UiErrorKind::StringTooLong { .. }));
    // Every other string keeps the plugin tree's 4 KiB: labels, titles, option labels, keys.
    for (n, ptr) in [
        (json!({"type": "button", "label": over, "onClick": "h:1"}), "/children/0/label"),
        (json!({"type": "text", "text": "x", "key": over}), "/children/0/key"),
        (json!({"type": "section", "title": over}), "/children/0/title"),
        (json!({"type": "listItem", "label": over}), "/children/0/label"),
        (
            json!({"type": "select", "label": "s", "value": "a", "onChange": "h:1", "options": [{"value": "a", "label": over}]}),
            "/children/0/options/0/label",
        ),
        (json!({"type": "setting", "key": "t", "label": "T", "control": "text", "value": over}), "/children/0/value"),
    ] {
        let (p, k) = delivered_kind(&panel(vec![n.clone()]));
        assert_eq!(p, ptr, "{n}");
        assert!(matches!(k, UiErrorKind::StringTooLong { max: MAX_STRING_BYTES, .. }), "{n}: {k:?}");
    }
}

#[test]
fn delivered_doc_images_count_toward_remote_images() {
    let img = |i: usize| json!({"type": "image", "src": format!("https://img.example.com/{i}.png"), "alt": ""});
    let doc = |srcs: &[&str]| {
        let mut blocks: Vec<Value> = srcs.iter().map(|s| json!({"t": "img", "src": s, "alt": ""})).collect();
        blocks.push(json!({"t": "p", "inl": [{"t": "img", "src": "https://img.example.com/inline.png", "alt": ""}]}));
        blocks.push(
            json!({"t": "clip", "sources": [{"url": "https://video.example.com/c.webm"}], "poster": "https://img.example.com/poster.png"}),
        );
        json!({"type": "richText", "chunk": 1100, "doc": {"v": 1, "blocks": blocks}})
    };
    // 197 node images + 3 distinct doc images (block, inline, clip poster) = 200.
    let mut kids: Vec<Value> = (0..197).map(img).collect();
    kids.push(doc(&["https://img.example.com/block.png", "https://img.example.com/0.png"]));
    assert_eq!(validate_delivered(&panel(kids.clone()), false).unwrap().remote_images, 200, "a URL also in a node counts once");
    // One more distinct doc image: the clip poster after it is the 201st, and the pointer names it.
    kids[197] = doc(&["https://img.example.com/block.png", "https://img.example.com/new.png"]);
    let (p, k) = delivered_kind(&panel(kids.clone()));
    assert_eq!(k, UiErrorKind::TooManyRemoteImages);
    assert_eq!(p, "/children/197/doc/blocks/3/poster");
    // The poster counts too.
    kids[197] = doc(&["https://img.example.com/block.png"]);
    kids.push(img(500));
    let (p, k) = delivered_kind(&panel(kids));
    assert_eq!((p.as_str(), k), ("/children/198/src", UiErrorKind::TooManyRemoteImages));
    let refs = richtext::validate_doc_refs(&doc(&["https://img.example.com/b.png"])["doc"]).unwrap().1;
    assert_eq!(
        refs.images,
        [
            ("/blocks/0/src".to_owned(), "https://img.example.com/b.png".to_owned()),
            ("/blocks/1/inl/0/src".to_owned(), "https://img.example.com/inline.png".to_owned()),
            ("/blocks/2/poster".to_owned(), "https://img.example.com/poster.png".to_owned()),
        ]
    );
}

fn fixture_dir(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fixtures/ui-trees").join(rel)
}

fn json_files(dir: &std::path::Path) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json") && p.file_name().is_some_and(|n| n != "expectations.json"))
        .map(|p| {
            let v = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            (p.file_name().unwrap().to_string_lossy().into_owned(), v)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The shared delivered fixtures (schemas/fixtures/ui-trees/delivered, written by
/// packages/renderer `npm run fixtures:delivered`) are delivered trees for every renderer.
#[test]
fn shared_delivered_fixtures_are_valid_delivered_trees() {
    let files = json_files(&fixture_dir("delivered"));
    assert!(files.len() >= 26, "found {}", files.len());
    let mut settings = 0;
    for (name, tree) in &files {
        validate_delivered(tree, false).unwrap_or_else(|e| panic!("{name}: {e}"));
        Node::from_delivered(tree).unwrap_or_else(|e| panic!("{name}: {e}"));
        // Every expanded setting reads back to the same node.
        for s in delivered_settings(tree) {
            let mut found = false;
            fn walk(v: &Value, s: &DeliveredSetting, found: &mut bool) {
                if v.get("type") == Some(&json!("setting")) && v.get("key") == Some(&json!(s.key)) && v.get("control").is_some() {
                    assert_eq!(&s.to_value(), v, "the typed setting writes the fixture's node");
                    *found = true;
                }
                for c in v.get("children").and_then(Value::as_array).into_iter().flatten() {
                    walk(c, s, found);
                }
            }
            walk(tree, &s, &mut found);
            assert!(found);
            settings += 1;
        }
    }
    assert!(settings >= 8, "expanded settings in the fixtures: {settings}");
    let all = files.iter().find(|(n, _)| n == "settings--all-controls.json").expect("settings fixture");
    let controls: Vec<&str> = delivered_settings(&all.1).iter().map(|s| s.control.name()).collect();
    assert_eq!(controls, ["toggle", "toggle", "slider", "slider", "select", "text"]);
    assert!(delivered_settings(&all.1)[0].home_only, "the `when` toggle");
    let bare = files.iter().find(|(n, _)| n == "settings--legacy-bare.json").expect("legacy fixture");
    assert!(delivered_settings(&bare.1).is_empty(), "an older hostd's bare setting nodes stay valid");
}

/// schemas/fixtures/ui-trees/delivered-invalid: each fails with the expected pointer and code
/// (the renderer's gate is tested against the same file).
#[test]
fn shared_invalid_delivered_fixtures_fail_where_expected() {
    let dir = fixture_dir("delivered-invalid");
    let exp: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("expectations.json")).unwrap()).unwrap();
    let files = json_files(&dir);
    assert_eq!(files.len(), exp["invalid"].as_object().unwrap().len());
    for (name, tree) in files {
        let want = &exp["invalid"][&name];
        let e = validate_delivered(&tree, false).err().unwrap_or_else(|| panic!("{name} is valid"));
        assert_eq!((e.pointer.as_str(), e.kind.code()), (want["pointer"].as_str().unwrap(), want["code"].as_str().unwrap()), "{name}: {e}");
    }
}
