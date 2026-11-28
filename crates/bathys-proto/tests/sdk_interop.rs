// SPDX-License-Identifier: MIT
//! The TypeScript SDK against bathys-proto, through fixtures the SDK generates
//! (`packages/sdk/scripts/gen-fixtures.mjs`, run from the built SDK):
//!
//! * `schemas/fixtures/ui-trees/sdk-generated/*.json`: trees the SDK's builders, components and
//!   JSX runtime produced for a sample plugin, through the real `render` / `ui.event` path. The
//!   host must accept every one (validator, typed tree, schema).
//! * `schemas/fixtures/broker/sdk-calls.json`: every broker call the SDK's `host.*` wrappers made.
//!   Each must name a §5.3 method and carry params the host's types accept unchanged.
//! * `schemas/fixtures/broker/results.json`: one host result per method (hand-written), which the
//!   generator fed to the SDK. Each must be a canonical result of the host's type.
//!
//! The SDK's test suite fails if the generated files are stale (`gen-fixtures.mjs --check`).

mod common;

use std::collections::BTreeSet;

use bathys_proto::caps;
use bathys_proto::rpc::broker;
use bathys_proto::ui::{validate_tree, Node, MAX_DEPTH, MAX_HANDLERS, MAX_STRING_BYTES};
use common::*;
use serde_json::{json, Value};

fn json_file(rel: &str) -> Value {
    let p = schemas_dir().join("fixtures").join(rel);
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn sdk_generated_trees_are_valid_for_the_host() {
    let reg = registry();
    let schema = validator(&reg, "ui-tree.schema.json");
    let trees = fixtures_in("ui-trees/sdk-generated");
    assert!(trees.len() >= 10, "expected the SDK-generated trees, found {}", trees.len());
    let mut max_depth = 0;
    let mut max_handlers = 0;
    let mut types = BTreeSet::new();
    for f in &trees {
        let stats = validate_tree(&f.value).unwrap_or_else(|e| panic!("sdk-generated/{}: {e}", f.name));
        max_depth = max_depth.max(stats.depth);
        max_handlers = max_handlers.max(stats.handlers);
        let node = Node::from_value(&f.value).unwrap();
        node.walk(&mut |_, n| {
            types.insert(n.node_type().as_str());
        });
        // The typed tree's JSON form converts back to the same typed tree.
        assert_eq!(Node::from_value(&node.to_value()).unwrap(), node, "{}", f.name);
        assert!(schema.is_valid(&f.value), "sdk-generated/{}: schema rejects it: {}", f.name, schema_errors(&schema, &f.value));
        // Handler ids in one tree are unique per function; the host only needs them well-formed,
        // which validate_tree checked.
    }
    // The fixtures cover every node type and reach the limits.
    assert_eq!(types.len(), bathys_proto::ui::NodeType::ALL.len(), "node types covered: {types:?}");
    assert_eq!(max_depth, MAX_DEPTH, "a tree at the depth limit");
    assert_eq!(max_handlers, MAX_HANDLERS, "a tree at the handler limit");
    let strings = trees.iter().find(|f| f.name == "limit-strings-4096-bytes.json").expect("limit-strings fixture");
    assert_eq!(strings.value["key"].as_str().unwrap().len(), MAX_STRING_BYTES);
}

#[test]
fn sdk_sample_manifest_is_valid_and_its_trees_reference_it_correctly() {
    // The manifest the SDK's sample plugin declares passes the host's own manifest validator, and
    // every generated tree passes validate_tree_with its tree context: the `instructions` ids and
    // step indexes and the `setting` keys the SDK's builders emitted exist in the manifest.
    let text = std::fs::read_to_string(schemas_dir().join("fixtures/sdk-sample-manifest.json")).expect("sdk-sample-manifest.json");
    let m = bathys_proto::manifest::Manifest::parse(&text).unwrap_or_else(|e| panic!("sdk-sample-manifest.json: {e}"));
    let ctx = m.tree_context();
    assert!(!ctx.instructions.is_empty() && !ctx.settings.is_empty(), "the sample declares instructions and settings: {ctx:?}");
    let mut refs = 0;
    for f in fixtures_in("ui-trees/sdk-generated") {
        bathys_proto::ui::validate_tree_with(&f.value, &ctx).unwrap_or_else(|e| panic!("sdk-generated/{}: {e}", f.name));
        refs += f.text.matches("\"type\": \"instructions\"").count() + f.text.matches("\"type\": \"setting\"").count();
    }
    assert!(refs >= 2, "the generated trees should hold instructions and setting nodes ({refs} found)");
    // A reference the manifest does not have is refused, so the check above is not vacuous.
    let bad = json!({"type": "panel", "children": [{"type": "setting", "key": "noSuchSetting"}]});
    assert_eq!(bathys_proto::ui::validate_tree_with(&bad, &ctx).unwrap_err().kind.code(), "unknown-reference");
}

#[test]
fn sdk_sanitizes_lone_surrogates_because_the_host_parser_rejects_them() {
    // JSON.stringify writes a lone surrogate as an escape; serde_json refuses the whole document.
    assert!(serde_json::from_str::<Value>(r#"{"text":"\ud83d"}"#).is_err());
    assert!(serde_json::from_str::<Value>(r#"{"text":"\ude00x"}"#).is_err());
    assert!(serde_json::from_str::<Value>(r#"{"text":"😀"}"#).is_ok());
    // The SDK sends U+FFFD instead (scripts/fixtures/sdk-sample.tsx cuts an emoji in half).
    let edge = fixtures_in("ui-trees/sdk-generated").into_iter().find(|f| f.name == "edge-cases.json").unwrap();
    assert!(edge.text.contains('\u{FFFD}'), "edge-cases.json should carry the replacement character");
}

#[test]
fn sdk_broker_calls_are_accepted_unchanged() {
    let doc = json_file("broker/sdk-calls.json");
    let calls = doc["calls"].as_array().expect("calls");
    let mut seen = BTreeSet::new();
    for c in calls {
        let m = c["m"].as_str().expect("m");
        let p = &c["p"];
        assert!(caps::method_spec(m).is_ok(), "the SDK calls `{m}`, which is not a §5.3 method");
        let canonical = broker::normalize_params(m, p).unwrap_or_else(|e| panic!("{m} {p}: the host refuses the SDK's params: {e}"));
        assert_eq!(&canonical, p, "{m}: the SDK's params are not in canonical form (nulls or defaults sent?)");
        seen.insert(m);
    }
    let all: BTreeSet<&str> = caps::METHODS.iter().map(|s| s.name).collect();
    let missing: Vec<_> = all.difference(&seen).collect();
    assert!(missing.is_empty(), "no SDK call fixture for {missing:?}");
}

#[test]
fn broker_result_samples_are_canonical_host_results() {
    let doc = json_file("broker/results.json");
    let results = doc["results"].as_object().expect("results");
    let names: BTreeSet<&str> = results.keys().map(String::as_str).collect();
    let all: BTreeSet<&str> = caps::METHODS.iter().map(|s| s.name).collect();
    assert_eq!(names, all, "results.json must have exactly one sample per broker method");
    let mut wrong = Vec::new();
    for (m, v) in results {
        match broker::normalize_result(m, v) {
            Ok(canonical) if &canonical == v => {}
            Ok(canonical) => wrong.push(format!("{m}: not in canonical form: {canonical}")),
            Err(e) => wrong.push(format!("{m}: {e}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // Results that do not match the type are host bugs (EINTERNAL); unknown methods EINVAL.
    let e = broker::normalize_result("fs.stat", &json!({"type": "file", "size": 1})).unwrap_err();
    assert_eq!(e.code, bathys_proto::ErrorCode::Einternal);
    assert_eq!(broker::normalize_result("nope", &json!({})).unwrap_err().code, bathys_proto::ErrorCode::Einval);
}

#[test]
fn sdk_name_tables_and_limits_match_bathys_proto() {
    use bathys_proto::manifest::{Permission, SurfaceKind};
    use bathys_proto::rpc::{event_names, ErrorCode};
    use bathys_proto::ui::{self, NodeType};
    let c = json_file("sdk-constants.json");
    let strings = |k: &str| -> Vec<String> {
        c[k].as_array().unwrap_or_else(|| panic!("{k}")).iter().map(|v| v.as_str().unwrap().to_owned()).collect()
    };
    let owned = |v: Vec<&str>| v.into_iter().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(c["hostApiVersion"], bathys_proto::HOST_API_VERSION_STR);
    assert_eq!(strings("errorCodes"), owned(ErrorCode::ALL.iter().map(|e| e.as_str()).collect()));
    assert_eq!(strings("events"), owned(event_names::ALL.to_vec()));
    assert_eq!(strings("surfaces"), owned(SurfaceKind::ALL.iter().map(|s| s.as_str()).collect()));
    assert_eq!(strings("permissions"), owned(Permission::ALL.iter().map(|p| p.as_str()).collect()));
    assert_eq!(strings("nodeTypes"), owned(NodeType::ALL.iter().map(|t| t.as_str()).collect()));
    // Every limit the SDK exports, each against the host's constant (a new SDK limit must be
    // mapped here, so none goes unchecked).
    let host: Vec<(&str, u64)> = vec![
        ("maxNodes", ui::MAX_NODES as u64),
        ("maxDepth", ui::MAX_DEPTH as u64),
        ("maxStringBytes", ui::MAX_STRING_BYTES as u64),
        ("maxTreeBytes", ui::MAX_TREE_BYTES as u64),
        ("maxRichTextTreeBytes", ui::MAX_TREE_BYTES_RICHTEXT as u64),
        ("maxHandlers", ui::MAX_HANDLERS as u64),
        ("maxImageDataBytes", ui::MAX_IMAGE_DATA_BYTES as u64),
        ("maxRichTextBytes", ui::MAX_RICHTEXT_HTML_BYTES as u64),
        ("maxUrlBytes", bathys_proto::rules::MAX_WEB_URL_BYTES as u64),
        ("maxRemoteImages", ui::MAX_REMOTE_IMAGE_URLS as u64),
        ("maxGalleryItems", ui::MAX_GALLERY_ITEMS as u64),
        ("maxHandlerNumber", ui::MAX_HANDLER_NUMBER),
        ("maxDate", ui::MAX_DATE as u64),
    ];
    let l = c["limits"].as_object().expect("limits");
    for (k, v) in &host {
        assert_eq!(l.get(*k).and_then(Value::as_u64), Some(*v), "SDK LIMITS.{k}");
    }
    // Package paths (asset: sources): the host's limit is checked through its rule.
    let max_path = l["maxAssetPathLength"].as_u64().unwrap() as usize;
    assert!(bathys_proto::rules::is_package_path(&"a".repeat(max_path)));
    assert!(!bathys_proto::rules::is_package_path(&"a".repeat(max_path + 1)));
    let known: BTreeSet<&str> = host.iter().map(|(k, _)| *k).chain(["maxAssetPathLength"]).collect();
    let unchecked: Vec<&String> = l.keys().filter(|k| !known.contains(k.as_str())).collect();
    assert!(unchecked.is_empty(), "SDK limits without a host counterpart here: {unchecked:?}");
}

#[test]
fn sdk_declared_layers_and_robustness_match_the_host() {
    use bathys_proto::layers::{robustness, LayerFlags};
    use bathys_proto::manifest::Manifest;
    let doc = json_file("sdk-layers.json");
    let entries = doc["manifests"].as_object().expect("manifests");
    let valid = fixtures("manifests", "valid");
    assert_eq!(entries.len(), valid.len() + 1, "one entry per valid manifest fixture plus the sample (regenerate the SDK fixtures)");
    let sample = std::fs::read_to_string(schemas_dir().join("fixtures/sdk-sample-manifest.json")).unwrap();
    let mut wrong = Vec::new();
    for (name, text) in valid.iter().map(|f| (f.name.clone(), f.text.clone())).chain([("(sdk-sample-manifest.json)".to_owned(), sample)]) {
        let m = Manifest::parse(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let host = json!({"layers": LayerFlags::from(m.declared_layers()), "robustness": robustness(&m).as_str()});
        if entries.get(&name) != Some(&host) {
            wrong.push(format!("{name}: host {host}, SDK {}", entries.get(&name).unwrap_or(&Value::Null)));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
