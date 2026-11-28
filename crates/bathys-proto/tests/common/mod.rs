// SPDX-License-Identifier: MIT
//! Helpers shared by the fixture and schema tests.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use jsonschema::{Draft, Registry, Validator};
use serde_json::{json, Map, Value};

/// `schemas/` at the repository root.
pub fn schemas_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas")
}

/// One fixture file.
pub struct Fixture {
    pub name: String,
    pub text: String,
    pub value: Value,
}

/// All `*.json` files of `schemas/fixtures/<kind>/<verdict>/`, sorted by name.
pub fn fixtures(kind: &str, verdict: &str) -> Vec<Fixture> {
    fixtures_in(&format!("{kind}/{verdict}"))
}

/// `schemas/fixtures/<kind>/expectations.json` → its `invalid` map.
pub fn expectations(kind: &str) -> Map<String, Value> {
    let p = schemas_dir().join("fixtures").join(kind).join("expectations.json");
    let v: Value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
    v["invalid"].as_object().expect("invalid map").clone()
}

/// The expectation for one invalid fixture.
pub struct Expect {
    pub pointer: String,
    /// Manifest `kind` or UI `code`.
    pub what: String,
    pub schema_skip: Option<String>,
}

pub fn expect(map: &Map<String, Value>, name: &str, what_key: &str) -> Expect {
    let e = map.get(name).unwrap_or_else(|| panic!("no expectation for {name}"));
    Expect {
        pointer: e["pointer"].as_str().unwrap().to_owned(),
        what: e[what_key].as_str().unwrap().to_owned(),
        schema_skip: e.get("schemaSkip").and_then(Value::as_str).map(str::to_owned),
    }
}

/// Every invalid fixture has an expectation and every expectation a fixture.
pub fn assert_expectations_match(kind: &str, files: &[Fixture]) {
    let map = expectations(kind);
    let mut names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    names.sort();
    let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(names, keys, "{kind}: invalid fixtures and expectations.json must list the same files");
}

// ---------------------------------------------------------------------------------------------
// JSON Schemas (offline: all registered under their `$id`)
// ---------------------------------------------------------------------------------------------

pub const BASE: &str = "https://raw.githubusercontent.com/Featherwolf/bathysphere/main/schemas/";
/// The schemas schemas/gen/gen_schemas.py writes (probe-report.schema.json is the probe kit's).
pub const SCHEMAS: [&str; 12] = [
    "manifest.schema.json",
    "ui-tree.schema.json",
    "richtext-doc.schema.json",
    "runtime-protocol.schema.json",
    "hostd-api.schema.json",
    "catalog.schema.json",
    "shim-protocol.schema.json",
    "plugin-callable.schema.json",
    "launch-vars.schema.json",
    "media-groups.schema.json",
    "doctor-report.schema.json",
    "tester-checklist.schema.json",
];

/// `schemas/<name>` parsed.
pub fn schema(name: &str) -> Value {
    let p = schemas_dir().join(name);
    serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// A registry holding every schema.
pub fn registry() -> Registry<'static> {
    let mut b = Registry::new();
    for name in SCHEMAS {
        b = b.add(format!("{BASE}{name}"), schema(name)).unwrap();
    }
    b.prepare().unwrap()
}

/// A validator for `reference` (schema file name with optional fragment), offline.
pub fn validator(reg: &Registry<'static>, reference: &str) -> Validator {
    jsonschema::options()
        .with_draft(Draft::Draft202012)
        .with_registry(reg)
        .offline()
        .build(&json!({"$ref": format!("{BASE}{reference}")}))
        .unwrap_or_else(|e| panic!("{reference}: {e}"))
}

/// All schema errors for `instance`, one string.
pub fn schema_errors(v: &Validator, instance: &Value) -> String {
    v.iter_errors(instance).map(|e| format!("{} at `{}`", e, e.instance_path())).collect::<Vec<_>>().join("; ")
}

/// All `*.json` files directly in `schemas/fixtures/<rel>/`, sorted by name.
pub fn fixtures_in(rel: &str) -> Vec<Fixture> {
    let dir = schemas_dir().join("fixtures").join(rel);
    let mut out: Vec<Fixture> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let text = fs::read_to_string(&p).unwrap();
            let value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            Fixture { name: p.file_name().unwrap().to_string_lossy().into_owned(), text, value }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}
