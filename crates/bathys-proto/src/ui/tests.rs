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
    for (s, n) in [
        ("h:0", 0),
        ("h:7", 7),
        ("h:123456789", 123_456_789),
        ("h:1000000000", 1_000_000_000),
        ("h:9007199254740991", MAX_HANDLER_NUMBER),
    ] {
        let h: HandlerId = s.parse().unwrap();
        assert_eq!(h, HandlerId(n));
        assert_eq!(h.to_string(), s);
        assert_eq!(serde_json::to_value(h).unwrap(), json!(s));
        assert_eq!(serde_json::from_value::<HandlerId>(json!(s)).unwrap(), h);
    }
    for bad in [
        "", "h:", "h:01", "h:-1", "h:1a", "H:1", "x:1", " h:1", "h:1 ", "h:+1", "h:1.0",
        // 2^53 (one above Number.MAX_SAFE_INTEGER), 17 digits, and beyond u64.
        "h:9007199254740992", "h:10000000000000000", "h:99999999999999999999",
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
    for ok in ["asset:assets/cover.png", "asset:a.webp", "asset:x/y.jpeg", "data:image/png;base64,iVBORw0KGgo=", "data:image/webp;base64,AAAA", "data:image/jpeg;base64,AA==", "https://example.com/a.png"] {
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
        "notches": [{"value": 0, "label": "lo"}]})).is_ok());
    assert!(one(json!({"type": "slider", "label": "s", "min": 10, "max": 10, "step": 1, "value": 3, "onChange": "h:1"})).is_err());
    assert!(one(json!({"type": "slider", "label": "s", "min": 0, "max": 10, "step": 0, "value": 3, "onChange": "h:1"})).is_err());
    assert!(one(json!({"type": "slider", "label": "s", "min": 0, "max": 10, "step": 1, "value": 3, "onChange": "h:1",
        "notches": [{"value": "0", "label": "lo"}]})).is_err());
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
    assert_eq!(
        types,
        vec![NodeType::Toggle, NodeType::Slider, NodeType::Select, NodeType::TextField, NodeType::ListItem, NodeType::Tabs]
    );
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
    let leaked = json!({"type": "panel", "children": [{"type": "textField", "label": "Token", "secret": true, "value": "abc", "onChange": "h:1"}]});
    assert!(validate_delivered(&leaked, true).is_err(), "shim-l3 never gets a secret value");
    assert!(validate_delivered(&leaked, false).is_ok());
    let data = "data:image/png;base64,iVBORw0KGgo=";
    let r = data_ref(data);
    assert!(is_data_ref(&r) && r.len() == "data-sha256:".len() + 64);
    let card = error_card("Notes", &validate_tree(&json!({"type": "nope"})).unwrap_err());
    assert!(validate_tree(&card).is_ok());
}
