// SPDX-License-Identifier: MIT
//! The shared fixtures in `schemas/fixtures/` against the Rust validators.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use bathys_proto::launch_options;
use bathys_proto::manifest::{IssueKind, LaunchVarAllowlist, Manifest};
use bathys_proto::rpc::broker::ArgsChange;
use bathys_proto::ui::{richtext, validate_tree, Node, UiErrorKind};
use common::*;
use serde_json::{json, Value};

fn kind_name(k: IssueKind) -> String {
    serde_json::to_value(k).unwrap().as_str().unwrap().to_owned()
}

#[test]
fn manifest_fixture_counts() {
    assert!(fixtures("manifests", "valid").len() >= 12);
    assert!(fixtures("manifests", "invalid").len() >= 40);
    assert_expectations_match("manifests", &fixtures("manifests", "invalid"));
}

#[test]
fn valid_manifests_are_accepted() {
    for f in fixtures("manifests", "valid") {
        let m = Manifest::parse(&f.text).unwrap_or_else(|e| panic!("{}: {e}", f.name));
        // Canonical re-serialization parses back to the same manifest.
        let again = Manifest::parse(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(again, m, "{}", f.name);
    }
}

#[test]
fn invalid_manifests_fail_with_exactly_the_expected_issue() {
    let map = expectations("manifests");
    let mut wrong = Vec::new();
    for f in fixtures("manifests", "invalid") {
        let e = expect(&map, &f.name, "kind");
        match Manifest::parse(&f.text) {
            Ok(_) => wrong.push(format!("{}: accepted", f.name)),
            Err(err) => {
                let got: Vec<(String, String)> = err.issues.iter().map(|i| (i.path.pointer(), kind_name(i.kind))).collect();
                if got != [(e.pointer.clone(), e.what.clone())] {
                    wrong.push(format!("{}: expected ({}, {}), got {got:?}", f.name, e.pointer, e.what));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn invalid_manifest_fixtures_cover_every_rule_kind() {
    let map = expectations("manifests");
    let covered: BTreeSet<String> = map.values().map(|e| e["kind"].as_str().unwrap().to_owned()).collect();
    for k in [
        IssueKind::Type,
        IssueKind::Required,
        IssueKind::UnknownField,
        IssueKind::Length,
        IssueKind::TooMany,
        IssueKind::Pattern,
        IssueKind::Semver,
        IssueKind::Range,
        IssueKind::Enum,
        IssueKind::Duplicate,
        IssueKind::Incompatible,
        IssueKind::Dependency,
        IssueKind::Forbidden,
    ] {
        assert!(covered.contains(&kind_name(k)), "no invalid fixture for {k:?}");
    }
    let pointers: BTreeSet<String> =
        map.values().map(|e| e["pointer"].as_str().unwrap().split('/').nth(1).unwrap_or("").to_owned()).collect();
    for field in [
        "",
        "manifestVersion",
        "id",
        "name",
        "version",
        "api",
        "main",
        "icon",
        "contributes",
        "permissions",
        "network",
        "media",
        "events",
        "launchOptions",
        "homeRead",
        "envRead",
        "userUnits",
        "systemRead",
        "settings",
        "tier",
    ] {
        assert!(pointers.contains(field), "no invalid fixture for `{field}`");
    }
}

#[test]
fn ui_fixture_counts() {
    assert!(fixtures("ui-trees", "valid").len() >= 6);
    assert!(fixtures("ui-trees", "invalid").len() >= 12);
    assert_expectations_match("ui-trees", &fixtures("ui-trees", "invalid"));
}

#[test]
fn valid_ui_trees_are_accepted_and_convert() {
    for f in fixtures("ui-trees", "valid").into_iter().chain(fixtures_in("ui-trees/sdk-generated")) {
        let stats = validate_tree(&f.value).unwrap_or_else(|e| panic!("{}: {e}", f.name));
        assert!(stats.nodes >= 1);
        let node = Node::from_value(&f.value).unwrap_or_else(|e| panic!("{}: {e}", f.name));
        // The typed tree's JSON form is valid and converts back to the same typed tree.
        let again = Node::from_value(&node.to_value()).unwrap_or_else(|e| panic!("{}: {e}", f.name));
        assert_eq!(again, node, "{}", f.name);
    }
}

#[test]
fn invalid_ui_trees_fail_with_the_expected_error() {
    let map = expectations("ui-trees");
    let mut wrong = Vec::new();
    for f in fixtures("ui-trees", "invalid") {
        let e = expect(&map, &f.name, "code");
        match validate_tree(&f.value) {
            Ok(_) => wrong.push(format!("{}: accepted", f.name)),
            Err(err) if err.pointer != e.pointer || err.kind.code() != e.what => {
                wrong.push(format!("{}: expected ({}, {}), got ({}, {})", f.name, e.pointer, e.what, err.pointer, err.kind.code()))
            }
            Err(_) => assert!(Node::from_value(&f.value).is_err(), "{}", f.name),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn invalid_ui_fixtures_cover_the_structural_error_kinds() {
    let map = expectations("ui-trees");
    let covered: BTreeSet<&str> = map.values().map(|e| e["code"].as_str().unwrap()).collect();
    let all = [
        UiErrorKind::TooDeep,
        UiErrorKind::NotAnObject,
        UiErrorKind::MissingType,
        UiErrorKind::UnknownType(String::new()),
        UiErrorKind::RootNotPanel,
        UiErrorKind::PanelNotRoot,
        UiErrorKind::ChildrenNotAllowed(bathys_proto::ui::NodeType::Text),
        UiErrorKind::UnknownProp(String::new()),
        UiErrorKind::MissingProp("x"),
        UiErrorKind::InvalidProp { prop: String::new(), reason: String::new() },
        UiErrorKind::StringTooLong { bytes: 0, max: 0 },
        UiErrorKind::InvalidHandler(String::new()),
    ];
    for k in all {
        assert!(covered.contains(k.code()), "no invalid UI fixture for {}", k.code());
    }
    // Node-count, handler-count and size limits are covered by ui::tests and by the SDK's
    // limit-* fixtures in ui-trees/sdk-generated (fixtures over the limits would be huge).
}

#[test]
fn richtext_docs() {
    for f in fixtures("richtext", "valid") {
        richtext::validate_doc(&f.value).unwrap_or_else(|e| panic!("{}: {e:?}", f.name));
    }
    let map = expectations("richtext");
    assert_expectations_match("richtext", &fixtures("richtext", "invalid"));
    for f in fixtures("richtext", "invalid") {
        let err = richtext::validate_doc(&f.value).expect_err(&f.name);
        assert_eq!(err.pointer, map[&f.name]["pointer"].as_str().unwrap(), "{}: {err:?}", f.name);
    }
}

/// `schemas/fixtures/launch-options/cases.json`: hostd's parser and rewriter (§5.3).
#[test]
fn launch_option_cases() {
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(schemas_dir().join("fixtures/launch-options/cases.json")).unwrap()).unwrap();
    let manifest = json!({"manifestVersion": 1, "id": "io.github.alice.xess", "name": "XeSS", "version": "1.0.0", "description": "x", "api": "^1.1",
                          "permissions": ["steam.apps.launchOptions"], "launchOptions": doc["decl"]});
    let m = Manifest::from_value(&manifest).unwrap_or_else(|e| panic!("{e}"));
    let decl = m.launch_options.unwrap();
    let allow = LaunchVarAllowlist::builtin();
    let mut wrong = Vec::new();
    let cases = doc["cases"].as_array().unwrap();
    assert!(cases.len() >= 50);
    for c in cases {
        let name = c["name"].as_str().unwrap();
        let text = c["text"].as_str().unwrap();
        match c["op"].as_str().unwrap() {
            "get" => {
                let info = launch_options::get(text, &decl, false);
                let got = json!({"managed": info.managed, "warnings": info.warnings});
                if got != c["expect"] {
                    wrong.push(format!("{name}: expected {}, got {got}", c["expect"]));
                }
            }
            _ => {
                let vars: BTreeMap<String, Option<String>> = serde_json::from_value(c.get("vars").cloned().unwrap_or(json!({}))).unwrap();
                let args: ArgsChange = serde_json::from_value(c.get("args").cloned().unwrap_or(json!({}))).unwrap();
                let got = match launch_options::apply(text, &decl, &allow, &vars, &args) {
                    Ok(t) => json!({"text": t}),
                    Err(e) => json!({"error": e.code.as_str()}),
                };
                if got != c["expect"] {
                    wrong.push(format!("{name}: {text:?} expected {}, got {got}", c["expect"]));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {} cases differ:\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}

#[test]
fn instruction_command_cases() {
    use bathys_proto::manifest::{admin_reason, runs_code};
    let p = schemas_dir().join("fixtures/instructions/cases.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let cases = doc["cases"].as_array().expect("cases");
    assert!(cases.len() >= 40, "{} cases", cases.len());
    let mut wrong = Vec::new();
    for c in cases {
        let cmd = c["command"].as_str().unwrap();
        let admin = match admin_reason(cmd) {
            Ok(r) => json!(r.is_some()),
            Err(_) => json!("unparseable"),
        };
        let want_admin = if c.get("unparseable") == Some(&json!(true)) { json!("unparseable") } else { c["admin"].clone() };
        if admin != want_admin || json!(runs_code(cmd)) != c["runsCode"] {
            wrong.push(format!("{cmd:?}: admin {admin} (want {want_admin}), runsCode {} (want {})", runs_code(cmd), c["runsCode"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
